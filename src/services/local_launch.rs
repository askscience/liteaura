//! Local model servers that are off until a chat needs them.
//!
//! An endpoint on this machine (`127.0.0.1`, `localhost`) can be started on
//! the first request and stopped after it sits unused: the packaged engine
//! (`services::local_ai`) always can; any other saved setup can when it has
//! a start command (`ai_profiles.start_command`, e.g. a script that runs the
//! server as a user service) and, to stop it, a stop command. A stopped
//! server holds no RAM or VRAM, which a 35B model on a laptop needs.
//!
//! One server can offer several models when its engine loads one at a time
//! (Strata): the start command names them in a placeholder,
//! `{model:qwen4-q4,qwen4-q3,qwen4-q2}`, replaced by the one a request asks
//! for. The chat's selector lists them whether the server runs or not, and
//! a request for one that is not loaded waits for the requests in flight,
//! stops the server and starts it again with that model ([`before_request`]).
//! A name outside the list never restarts a running server.
//!
//! Two setups may share one server, for instance two models of one engine
//! on two ports run as the same user service: the start command of one
//! stops the other. An idle stop therefore runs only while its endpoint
//! still answers, so it never stops the model now in use.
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
    /// The endpoint, to see whether it runs.
    base: String,
}

/// The models a start command offers (`{model:a,b,c}`), in order.
pub fn placeholder_models(start: &str) -> Vec<String> {
    let Some(i) = start.find("{model:") else { return Vec::new() };
    let rest = &start[i + "{model:".len()..];
    let Some(end) = rest.find('}') else { return Vec::new() };
    rest[..end].split(',').map(|m| m.trim().to_string()).filter(|m| !m.is_empty()).collect()
}

/// The start command with its `{model:…}` (or `{model}`) placeholder
/// replaced by `model`.
pub fn with_model(start: &str, model: &str) -> String {
    if let Some(i) = start.find("{model") {
        if let Some(end) = start[i..].find('}') {
            return format!("{}{}{}", &start[..i], model, &start[i + end + 1..]);
        }
    }
    start.to_string()
}

/// The models a local server can be started with, for the chat's selector;
/// empty when its start command names none.
pub fn models(base_url: &str) -> Vec<String> {
    let Some(key) = local_key(base_url) else { return Vec::new() };
    LAUNCH.lock().get(&key).map(|l| placeholder_models(&l.start)).unwrap_or_default()
}

#[derive(Default)]
struct Activity {
    last: Option<Instant>,
    busy: Arc<AtomicUsize>,
    /// Used through us since it last stopped (so the reaper stops it).
    started: bool,
    /// The endpoint, to see that it still runs before stopping it.
    base: String,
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
            map.insert(
                key,
                Launch { start: start.trim().into(), stop: stop.trim().into(), base: base.trim().into() },
            );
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

/// The models a running server says it serves (names and aliases).
async fn served(base_url: &str) -> Vec<String> {
    let Ok(client) = reqwest::Client::builder().timeout(Duration::from_secs(3)).build() else {
        return Vec::new();
    };
    let Ok(resp) = client.get(format!("{}/models", base_url.trim_end_matches('/'))).send().await else {
        return Vec::new();
    };
    let v: serde_json::Value = resp.json().await.unwrap_or_default();
    v["data"]
        .as_array()
        .map(|a| a.iter().filter_map(|m| m["id"].as_str().map(str::to_string)).collect())
        .unwrap_or_default()
}

/// Before a request to `base_url` for `model`: start the server when it is
/// ours and down, or start it again with `model` when it offers several and
/// another is loaded, and mark it busy until the returned guard drops.
pub async fn before_request(base_url: &str, model: &str) -> Result<Option<Busy>, String> {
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
    let choices = models(base_url);
    let wanted = match choices.iter().find(|m| m.as_str() == model.trim()) {
        Some(m) => Some(m.clone()),
        None => choices.first().cloned(),
    };
    if !answers(base_url).await {
        start(base_url, &key, wanted.as_deref()).await?;
    } else if choices.iter().any(|m| m.as_str() == model.trim()) && !served(base_url).await.iter().any(|m| m == model.trim()) {
        switch(base_url, &key, model.trim()).await?;
    }
    let mut acts = ACTIVITY.lock();
    let a = acts.entry(key.clone()).or_default();
    a.last = Some(Instant::now());
    // Ours to stop once idle, whoever started it: we know how.
    a.started = true;
    a.base = base_url.to_string();
    a.busy.fetch_add(1, Ordering::SeqCst);
    Ok(Some(Busy(a.busy.clone(), key)))
}

/// Stop the server once the requests in flight are done, then start it
/// with `model`.
async fn switch(base_url: &str, key: &str, model: &str) -> Result<(), String> {
    let _g = STARTING.lock().await;
    if served(base_url).await.iter().any(|m| m == model) {
        return Ok(());
    }
    let busy = ACTIVITY.lock().get(key).map(|a| a.busy.clone());
    if let Some(busy) = busy {
        for _ in 0..1800 {
            if busy.load(Ordering::SeqCst) == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }
    tracing::info!("local model {key}: switching to {model}");
    let stop = LAUNCH.lock().get(key).map(|l| l.stop.clone()).unwrap_or_default();
    if !stop.is_empty() {
        let _ = tokio::process::Command::new("sh")
            .args(["-c", &stop])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .await;
    }
    for _ in 0..120 {
        if !answers(base_url).await {
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    launch(base_url, key, Some(model)).await
}

async fn start(base_url: &str, key: &str, model: Option<&str>) -> Result<(), String> {
    let _g = STARTING.lock().await;
    if answers(base_url).await {
        return Ok(());
    }
    launch(base_url, key, model).await
}

/// Run the start command (with `model` in its placeholder) and wait for the
/// server to answer.
async fn launch(base_url: &str, key: &str, model: Option<&str>) -> Result<(), String> {
    if packaged(base_url) {
        crate::services::local_ai::start(&crate::services::local_ai::Ctx::from_env()).await?;
    } else {
        let launch = LAUNCH.lock().get(key).cloned().unwrap_or_default();
        let command = match model {
            Some(m) => with_model(&launch.start, m),
            None => launch.start.clone(),
        };
        tracing::info!("local model {key}: starting ({command})");
        // No pipes: a command that leaves the server running in the
        // background (`… &`) would hold them open and never "finish".
        let status = tokio::process::Command::new("sh")
            .args(["-c", &command])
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

async fn stop(key: &str, why: &str) {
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
    tracing::info!("local model {key}: stopped {why}");
}

/// Stop every local model server we know how to stop that runs now, once
/// its requests in flight are done (two minutes at most), so a local image
/// or song render has the memory. Each starts again with the next request
/// for it. Returns the servers stopped.
pub async fn stop_all_running() -> Vec<String> {
    let mut targets: Vec<(String, String)> =
        LAUNCH.lock().iter().map(|(k, l)| (k.clone(), l.base.clone())).collect();
    let packaged_base = crate::services::local_ai::base_url();
    if let Some(key) = local_key(&packaged_base) {
        if !targets.iter().any(|(k, _)| *k == key) {
            targets.push((key, packaged_base));
        }
    }
    stop_targets(targets).await
}

async fn stop_targets(targets: Vec<(String, String)>) -> Vec<String> {
    let _g = STARTING.lock().await;
    let mut stopped = Vec::new();
    for (key, base) in targets {
        if base.is_empty() || !answers(&base).await {
            continue;
        }
        let busy = ACTIVITY.lock().get(&key).map(|a| a.busy.clone());
        if let Some(busy) = busy {
            for _ in 0..240 {
                if busy.load(Ordering::SeqCst) == 0 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
        stop(&key, "to free memory for a local render").await;
        if let Some(a) = ACTIVITY.lock().get_mut(&key) {
            a.started = false;
            a.last = None;
        }
        stopped.push(key);
    }
    stopped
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
            let due: Vec<(String, String)> = ACTIVITY
                .lock()
                .iter()
                .filter(|(_, a)| {
                    a.started
                        && a.busy.load(Ordering::SeqCst) == 0
                        && a.last.is_some_and(|t| t.elapsed() >= idle)
                })
                .map(|(k, a)| (k.clone(), a.base.clone()))
                .collect();
            for (key, base) in due {
                // Already off: two setups can share one server (two models
                // of one engine on two ports, one service), and starting one
                // stops the other. Its stop command would stop the one in use.
                if base.is_empty() || answers(&base).await {
                    stop(&key, "after being idle").await;
                }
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

    #[test]
    fn a_start_command_names_the_models_it_can_load() {
        let cmd = "~/strata/terminal/start-5500m.sh strata-{model:qwen4-q4, qwen4-q3,qwen4-q2}-5500m.json";
        assert_eq!(super::placeholder_models(cmd), ["qwen4-q4", "qwen4-q3", "qwen4-q2"]);
        assert_eq!(super::with_model(cmd, "qwen4-q3"), "~/strata/terminal/start-5500m.sh strata-qwen4-q3-5500m.json");
        assert_eq!(super::with_model("run {model} now", "m"), "run m now");
        assert!(super::placeholder_models("~/strata/terminal/start-5500m.sh").is_empty());
        assert_eq!(super::with_model("plain", "m"), "plain");
    }

    /// A server started through its start command is stopped to make room,
    /// and starts again with the next request.
    #[tokio::test]
    async fn making_room_stops_a_running_server_and_the_next_request_restarts_it() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("v1")).unwrap();
        std::fs::write(dir.path().join("v1/models"), r#"{"data":[]}"#).unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let base = format!("http://127.0.0.1:{port}/v1");
        let d = dir.path().display();
        let start = format!(
            "cd {d} && (python3 -m http.server {port} --bind 127.0.0.1 >/dev/null 2>&1 & echo $! > {d}/pid)"
        );
        let stop = format!("kill $(cat {d}/pid)");
        let key = super::local_key(&base).unwrap();
        super::LAUNCH.lock().insert(key.clone(), super::Launch { start, stop, base: base.clone() });

        drop(super::before_request(&base, "").await.unwrap());
        assert!(super::answers(&base).await);
        let stopped = super::stop_targets(vec![(key.clone(), base.clone())]).await;
        assert_eq!(stopped, vec![key.clone()]);
        let mut down = false;
        for _ in 0..20 {
            if !super::answers(&base).await {
                down = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        assert!(down, "the server still answers");
        // Not running: nothing to stop.
        assert!(super::stop_targets(vec![(key.clone(), base.clone())]).await.is_empty());
        // The next request brings it back.
        drop(super::before_request(&base, "").await.unwrap());
        assert!(super::answers(&base).await);
        super::stop_targets(vec![(key.clone(), base)]).await;
        super::LAUNCH.lock().remove(&key);
    }

    #[tokio::test]
    async fn a_silent_server_without_a_start_command_says_what_to_do() {
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let err = super::before_request(&format!("http://127.0.0.1:{port}/v1"), "").await.err().unwrap();
        assert!(err.contains("start command"), "{err}");
        // A remote endpoint is none of this module's business.
        assert!(super::before_request("https://api.deepseek.com/v1", "").await.unwrap().is_none());
    }
}
