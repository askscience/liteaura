//! The anonymous weekly count ("countme", the way Fedora counts its
//! systems): off unless the person turns it on in Settings › System.
//!
//! When on, the server asks `https://liteaura.eu/countme` at most once a
//! calendar week (ISO weeks), with three values and nothing else:
//! - `v`: the LiteAura version;
//! - `age`: how long the system has been there, in four wide buckets
//!   (1 = this week, 2 = up to a month, 3 = up to six months, 4 = longer);
//! - `kind`: `live` on the live ISO, `installed` otherwise.
//!
//! No identifier, no cookie, no hardware. The site counts the requests per
//! week from its log. The state (on or off, the first day seen, the last
//! week counted) is a small JSON file in `$LITEAURA_DATA_DIR`, so it belongs
//! to the account whose session runs this server.
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use chrono::{Datelike, NaiveDate, Utc};
use serde::{Deserialize, Serialize};

const FILE: &str = "countme.json";
const DEFAULT_BASE: &str = "https://liteaura.eu";
/// How often the worker looks whether this week was counted.
const CHECK_EVERY: Duration = Duration::from_secs(6 * 3600);
/// After a failed request (offline, site down).
const RETRY_EVERY: Duration = Duration::from_secs(3600);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct State {
    #[serde(default)]
    pub enabled: bool,
    /// The day this system was first seen, `YYYY-MM-DD`.
    pub first_seen: String,
    /// The last week counted, `YYYY-Www`.
    #[serde(default)]
    pub last_week: Option<String>,
}

static LOCK: Mutex<()> = Mutex::new(());

fn data_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("LITEAURA_DATA_DIR") {
        return Some(PathBuf::from(dir));
    }
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(base.join("shiny/liteaura"))
}

fn file() -> Option<PathBuf> {
    data_dir().map(|d| d.join(FILE))
}

/// The ISO week of a day, `2026-W51`.
pub fn week_key(day: NaiveDate) -> String {
    let w = day.iso_week();
    format!("{}-W{:02}", w.year(), w.week())
}

/// The age bucket of a system first seen on `first` (Fedora's countme).
pub fn age_bucket(first: NaiveDate, today: NaiveDate) -> u8 {
    match (today - first).num_days() {
        d if d < 7 => 1,
        d if d < 31 => 2,
        d if d < 183 => 3,
        _ => 4,
    }
}

/// The day the system was installed, as near as can be told without
/// asking anyone: `/etc/hostname`, which the installer writes, when it is
/// older than today.
fn install_day(today: NaiveDate) -> NaiveDate {
    std::fs::metadata("/etc/hostname")
        .and_then(|m| m.modified())
        .ok()
        .map(|t| chrono::DateTime::<Utc>::from(t).date_naive())
        .filter(|d| *d <= today)
        .unwrap_or(today)
}

fn is_live() -> bool {
    Path::new("/run/live/medium").exists()
}

fn read_at(path: &Path, today: NaiveDate) -> State {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<State>(&text).ok())
        .unwrap_or_else(|| State {
            enabled: false,
            first_seen: install_day(today).to_string(),
            last_week: None,
        })
}

fn write_at(path: &Path, state: &State) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(state).unwrap_or_default())?;
    std::fs::rename(tmp, path)
}

/// The current state (off and never counted when there is no file yet).
pub fn state() -> State {
    let today = Utc::now().date_naive();
    match file() {
        Some(path) => read_at(&path, today),
        None => State {
            enabled: false,
            first_seen: today.to_string(),
            last_week: None,
        },
    }
}

/// Turn the count on or off. Turning it on does not count at once: the
/// worker does on its next look.
pub fn set_enabled(enabled: bool) -> std::io::Result<State> {
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let path = file().ok_or_else(|| std::io::Error::other("no data folder"))?;
    let mut state = read_at(&path, Utc::now().date_naive());
    state.enabled = enabled;
    write_at(&path, &state)?;
    Ok(state)
}

/// The request for this week, when one is due: `None` when the count is
/// off or this week was counted already.
pub fn due_url(
    state: &State,
    today: NaiveDate,
    version: &str,
    live: bool,
    base: &str,
) -> Option<String> {
    if !state.enabled || state.last_week.as_deref() == Some(week_key(today).as_str()) {
        return None;
    }
    let first = NaiveDate::parse_from_str(&state.first_seen, "%Y-%m-%d").unwrap_or(today);
    let kind = if live { "live" } else { "installed" };
    Some(format!(
        "{}/countme?v={}&age={}&kind={kind}",
        base.trim_end_matches('/'),
        version
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
            .collect::<String>(),
        age_bucket(first, today),
    ))
}

/// Count this week if the count is on and the week is not counted yet.
/// `Ok(true)` when a request went out and was taken.
async fn tick(client: &reqwest::Client) -> Result<bool, String> {
    let today = Utc::now().date_naive();
    let path = file().ok_or("no data folder")?;
    let state = {
        let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let state = read_at(&path, today);
        // Keep the first day seen from the first start on, so the age is
        // right when the count is turned on later.
        if !path.exists() {
            let _ = write_at(&path, &state);
        }
        state
    };
    let base = std::env::var("LITEAURA_COUNTME_URL").unwrap_or_else(|_| DEFAULT_BASE.to_string());
    let Some(url) = due_url(&state, today, env!("CARGO_PKG_VERSION"), is_live(), &base) else {
        return Ok(false);
    };
    let res = client.get(&url).send().await.map_err(|e| e.to_string())?;
    if !res.status().is_success() {
        return Err(format!("status {}", res.status()));
    }
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut now = read_at(&path, today);
    if now.enabled {
        now.last_week = Some(week_key(today));
        write_at(&path, &now).map_err(|e| e.to_string())?;
    }
    Ok(true)
}

/// The worker: looks every few hours, counts at most once a week.
pub fn start() -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let Ok(client) = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .user_agent("LiteAura")
            .build()
        else {
            return;
        };
        // Not while the desktop is still starting.
        tokio::time::sleep(Duration::from_secs(120)).await;
        loop {
            let wait = match tick(&client).await {
                Ok(true) => {
                    tracing::info!("countme: this week counted");
                    CHECK_EVERY
                }
                Ok(false) => CHECK_EVERY,
                Err(e) => {
                    tracing::debug!("countme: not counted ({e}), trying again later");
                    RETRY_EVERY
                }
            };
            tokio::time::sleep(wait).await;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap()
    }

    #[test]
    fn buckets_follow_fedora() {
        let first = d("2026-12-01");
        assert_eq!(age_bucket(first, d("2026-12-01")), 1);
        assert_eq!(age_bucket(first, d("2026-12-07")), 1);
        assert_eq!(age_bucket(first, d("2026-12-08")), 2);
        assert_eq!(age_bucket(first, d("2027-01-01")), 3);
        assert_eq!(age_bucket(first, d("2027-06-02")), 4);
    }

    #[test]
    fn off_means_no_request() {
        let s = State {
            enabled: false,
            first_seen: "2026-12-01".into(),
            last_week: None,
        };
        assert_eq!(
            due_url(&s, d("2026-12-15"), "0.5.5", false, DEFAULT_BASE),
            None
        );
    }

    #[test]
    fn once_a_week_with_three_values_only() {
        let mut s = State {
            enabled: true,
            first_seen: "2026-12-01".into(),
            last_week: None,
        };
        let url = due_url(&s, d("2026-12-15"), "0.5.5", false, DEFAULT_BASE).unwrap();
        assert_eq!(
            url,
            "https://liteaura.eu/countme?v=0.5.5&age=2&kind=installed"
        );
        s.last_week = Some(week_key(d("2026-12-15")));
        // Same week (Monday to Sunday): nothing more.
        assert_eq!(
            due_url(&s, d("2026-12-20"), "0.5.5", false, DEFAULT_BASE),
            None
        );
        // The next Monday: counted again.
        assert!(due_url(&s, d("2026-12-21"), "0.5.5", true, DEFAULT_BASE)
            .unwrap()
            .ends_with("kind=live"));
    }

    #[test]
    fn a_missing_or_broken_file_reads_as_off() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        assert!(!read_at(&path, d("2026-12-15")).enabled);
        std::fs::write(&path, "{not json").unwrap();
        assert!(!read_at(&path, d("2026-12-15")).enabled);
        let on = State {
            enabled: true,
            first_seen: "2026-11-01".into(),
            last_week: Some("2026-W50".into()),
        };
        write_at(&path, &on).unwrap();
        assert_eq!(read_at(&path, d("2026-12-15")), on);
    }
}
