//! Local model servers that are off until a chat needs them.
//!
//! An endpoint on this machine (`127.0.0.1`, `localhost`) can be started on
//! the first request and stopped after it sits unused: the packaged engine
//! (`services::local_ai`) always can; any other saved setup can when it has
//! a start command (`ai_profiles.start_command`, e.g. a script that runs the
//! server as a user service) and, to stop it, a stop command. A stopped
//! server holds no RAM or VRAM, which a 35B model on a laptop needs.
//!
//! The idle time is the one in Settings › Assistant › local model
//! (`local_ai::Settings::idle_minutes`, 0 = never stop). A request in flight
//! holds the server up however long it takes.
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use sqlx::SqlitePool;

#[derive(Clone, Default)]
struct Launch {
    start: String,
    stop: String,
}

#[derive(Default)]
struct Activity {
    last: Option<Instant>,
    busy: Arc<AtomicUsize>,
    /// Used through us since it last stopped (so the reaper stops it).
    started: bool,
}

static LAUNCH: LazyLock<Mutex<HashMap<String, Launch>>> = LazyLock::new(Default::default);
static ACTIVITY: LazyLock<Mutex<HashMap<String, Activity>>> = LazyLock::new(Default::default);
static STARTING: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));

/// `scheme://host:port` of a loopback endpoint, the key everything here
/// uses; `None` for an endpoint on another machine.
pub fn local_key(base_url: &str) -> Option<String> {
    let url = reqwest::Url::parse(base_url.trim()).ok()?;
    let host = url.host_str()?;
    if !matches!(host, "127.0.0.1" | "localhost" | "[::1]" | "::1") {
        return None;
    }
    Some(format!("{}:{}", host, url.port_or_known_default()?))
}

/// Load every saved setup's start and stop commands. Called at startup and
/// whenever a setup is saved or deleted.
pub async fn reload(pool: &SqlitePool) {
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT base_url, start_command, stop_command FROM ai_profiles
         WHERE provider = 'openai' AND trim(start_command) != ''",
    )
    .fetch_all(pool)
    .await
    .unwrap_or_default();
    let mut map = HashMap::new();
    for (base, start, stop) in rows {
        if let Some(key) = local_key(&base) {
            map.insert(key, Launch { start: start.trim().into(), stop: stop.trim().into() });
        }
    }
    *LAUNCH.lock() = map;
}

fn packaged(base_url: &str) -> bool {
    crate::services::local_ai::is_local_endpoint(base_url)
}

/// True when this endpoint is one we know how to start.
pub fn can_start(base_url: &str) -> bool {
    packaged(base_url) || local_key(base_url).is_some_and(|k| LAUNCH.lock().contains_key(&k))
}

/// Anything listens there (a server that wants a key still answers 401).
async fn reachable(base_url: &str) -> bool {
    let Ok(client) = reqwest::Client::builder().timeout(Duration::from_secs(2)).build() else {
        return true;
    };
    client.get(format!("{}/models", base_url.trim_end_matches('/'))).send().await.is_ok()
}

async fn answers(base_url: &str) -> bool {
    if packaged(base_url) {
        return crate::services::local_ai::health().await.is_some();
    }
    let Ok(client) = reqwest::Client::builder().timeout(Duration::from_secs(2)).build() else {
        return false;
    };
    client
        .get(format!("{}/models", base_url.trim_end_matches('/')))
        .send()
        .await
        .is_ok_and(|r| r.status().is_success())
}

/// True when the endpoint is a local server we start ourselves and it is
/// not running now (so a probe should not wait for it, or wake it).
pub async fn is_down(base_url: &str) -> bool {
    can_start(base_url) && !answers(base_url).await
}

/// Held for the length of one request: the server is not stopped under it.
pub struct Busy(Arc<AtomicUsize>, String);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
        if let Some(a) = ACTIVITY.lock().get_mut(&self.1) {
            a.last = Some(Instant::now());
        }
    }
}

/// Before a request to `base_url`: start the server when it is ours and
/// down, and mark it busy until the returned guard drops.
pub async fn before_request(base_url: &str) -> Result<Option<Busy>, String> {
    let Some(key) = local_key(base_url) else { return Ok(None) };
    if !can_start(base_url) {
        if !reachable(base_url).await {
            return Err(format!(
                "the local server {key} does not answer and has no start command: \
                 start it, or add its start and stop commands in Settings › Assistant"
            ));
        }
        return Ok(None);
    }
    if !answers(base_url).await {
        start(base_url, &key).await?;
    }
    let mut acts = ACTIVITY.lock();
    let a = acts.entry(key.clone()).or_default();
    a.last = Some(Instant::now());
    // Ours to stop once idle, whoever started it: we know how.
    a.started = true;
    a.busy.fetch_add(1, Ordering::SeqCst);
    Ok(Some(Busy(a.busy.clone(), key)))
}

async fn start(base_url: &str, key: &str) -> Result<(), String> {
    let _g = STARTING.lock().await;
    if answers(base_url).await {
        return Ok(());
    }
    if packaged(base_url) {
        crate::services::local_ai::start(&crate::services::local_ai::Ctx::from_env()).await?;
    } else {
        let launch = LAUNCH.lock().get(key).cloned().unwrap_or_default();
        tracing::info!("local model {key}: starting ({})", launch.start);
        // No pipes: a command that leaves the server running in the
        // background (`… &`) would hold them open and never "finish".
        let status = tokio::process::Command::new("sh")
            .args(["-c", &launch.start])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .await
            .map_err(|e| format!("could not start the local model: {e}"))?;
        if !status.success() {
            return Err(format!("could not start the local model: the start command failed ({status})"));
        }
        // A large model reads its weights before the API answers.
        let mut up = false;
        for _ in 0..600 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if answers(base_url).await {
                up = true;
                break;
            }
        }
        if !up {
            return Err("the local model's server did not come up in 5 minutes".into());
        }
    }
    tracing::info!("local model {key}: up");
    Ok(())
}

async fn stop(key: &str) {
    let packaged_key = local_key(&crate::services::local_ai::base_url());
    if packaged_key.as_deref() == Some(key) {
        crate::services::local_ai::stop().await;
    } else {
        let cmd = LAUNCH.lock().get(key).map(|l| l.stop.clone()).unwrap_or_default();
        if cmd.is_empty() {
            return;
        }
        let _ = tokio::process::Command::new("sh")
            .args(["-c", &cmd])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .await;
    }
    tracing::info!("local model {key}: stopped after being idle");
}

/// Stop local servers we started once they sit idle longer than the
/// local-model setting. Runs for the life of the server.
pub fn spawn_idle_reaper() {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let learn = crate::services::local_ai::Ctx::from_env().learn_dir();
            match tokio::task::spawn_blocking(move || crate::services::expert_learning::harvest(&learn)).await {
                Ok(Ok(true)) => tracing::info!("local model: the expert profile learned from recent chats was updated"),
                Ok(Err(e)) => tracing::debug!("local model: expert learning: {e}"),
                _ => {}
            }
            let minutes = crate::services::local_ai::load_settings(
                &crate::services::local_ai::Ctx::from_env(),
            )
            .idle_minutes;
            if minutes == 0 {
                continue;
            }
            let idle = Duration::from_secs(minutes as u64 * 60);
            let due: Vec<String> = ACTIVITY
                .lock()
                .iter()
                .filter(|(_, a)| {
                    a.started
                        && a.busy.load(Ordering::SeqCst) == 0
                        && a.last.is_some_and(|t| t.elapsed() >= idle)
                })
                .map(|(k, _)| k.clone())
                .collect();
            for key in due {
                stop(&key).await;
                if let Some(a) = ACTIVITY.lock().get_mut(&key) {
                    a.started = false;
                    a.last = None;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::local_key;

    #[test]
    fn only_loopback_endpoints_are_local() {
        assert_eq!(local_key("http://127.0.0.1:8090/v1").as_deref(), Some("127.0.0.1:8090"));
        assert_eq!(local_key("http://localhost:11434/v1").as_deref(), Some("localhost:11434"));
        assert_eq!(local_key("https://api.deepseek.com/v1"), None);
        assert_eq!(local_key("http://192.168.1.5:8000/v1"), None);
    }

    #[tokio::test]
    async fn a_silent_server_without_a_start_command_says_what_to_do() {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let err = super::before_request(&format!("http://127.0.0.1:{port}/v1")).await.err().unwrap();
        assert!(err.contains("start command"), "{err}");
        // A remote endpoint is none of this module's business.
        assert!(super::before_request("https://api.deepseek.com/v1").await.unwrap().is_none());
    }
}
