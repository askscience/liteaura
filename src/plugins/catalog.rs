//! The LiteAura plugin catalogue: process plugins published as archives.
//!
//! A plugin is published on its own, when its version in `plugin.toml` goes
//! up on `main`: one `.tar.gz` per version, listed in a catalogue,
//! `index.json`, signed with the LiteAura archive key (`index.json.sig`, the
//! key APT already trusts). The Plugin manager lists what the catalogue offers,
//! installs and updates from it, and removes with the ordinary uninstall.
//!
//! A plugin's window is built from the server's own UI modules, so a version
//! may need a newer server than the one reading the catalogue: an entry says
//! so with `min_host`, and the catalogue keeps the older versions a server
//! that has not been updated can still run. Each server takes, per plugin,
//! the newest version it can run ([`Index::offers`]).
//!
//! Trust runs through the signature: the index is checked with `gpgv` against
//! the archive keyring before anything in it is used, and each archive must
//! match the SHA-256 the signed index gives for it. Only plugins whose
//! protocol range overlaps the server's and whose architecture matches are
//! offered, so a server is never handed a plugin it cannot talk to.
//!
//! In the background the catalogue also keeps the user's plugins in step:
//! plugins the system lists as defaults (`/usr/share/shiny/default-plugins`)
//! are installed once, and installed catalogue plugins are updated when the
//! catalogue has a newer version. A default the user removed is not brought
//! back.
//!
//! A plugin can take over from another one (`replaces = ["radio"]` in its
//! `plugin.toml`, listed in the index entry): where the replacement is
//! offered, the plugin it replaces is no longer offered; a server that has
//! the old plugin installs the new one, carries every user's activation over
//! ([`carry_activation`]) and uninstalls the old one ([`Catalog::install`]).
//! Servers that predate the field ignore it and keep the old plugin.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::Digest;
use shiny_plugin_protocol as proto;
use shiny_plugin_sdk::errors::AppError;

use crate::api::AppState;
use crate::models::Traveler;
use crate::plugins::installer::log_event;

/// Where the catalogue is published: the assets of the rolling `plugins`
/// release, which the plugin workflow replaces whenever a plugin's version
/// goes up. (Servers up to 0.2.9 read `plugins/index.json` on Pages, which
/// stays as their last release left it: they know nothing of `min_host`.)
pub const DEFAULT_INDEX_URL: &str =
    "https://github.com/askscience/liteaura/releases/download/plugins/index.json";
/// The archive key, as installed by `liteaura-archive-keyring`.
pub const DEFAULT_KEYRING: &str = "/usr/share/keyrings/liteaura-archive.gpg";
/// Plugins a new account gets, one name per line.
pub const DEFAULT_PLUGINS_FILE: &str = "/usr/share/shiny/default-plugins";

const ALLOWED_HOSTS: [&str; 4] = [
    "askscience.github.io",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];
const INDEX_TTL: Duration = Duration::from_secs(6 * 3600);
const RETRY_TTL: Duration = Duration::from_secs(120);
const MAX_INDEX_BYTES: usize = 1024 * 1024;
const MAX_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_STORE_BYTES: u64 = 1024 * 1024;
const MAX_SCREENSHOT_BYTES: u64 = 4 * 1024 * 1024;
/// Store bundles and screenshots, by SHA-256 (in the plugins directory).
const STORE_CACHE_DIR: &str = ".catalog-store";
/// Remembers which defaults were installed once (in the plugins directory).
const SEEDED_FILE: &str = ".catalog-seeded.json";

/// Where the catalogue comes from and how it is checked.
#[derive(Debug, Clone)]
pub struct Settings {
    pub index_url: String,
    /// The keyring `gpgv` checks the index signature against.
    pub keyring: PathBuf,
    /// Development and tests only: accept an unsigned index.
    pub allow_unsigned: bool,
    /// Development and tests only: accept `file://` URLs and any host.
    pub allow_any_host: bool,
    pub defaults_file: PathBuf,
    /// Install defaults and updates in the background
    /// (`SHINY_PLUGIN_AUTO_UPDATE=0` turns it off, e.g. on a developer's
    /// machine running its own builds).
    pub auto_maintain: bool,
}

impl Settings {
    /// Production defaults, with `SHINY_PLUGIN_INDEX_URL`,
    /// `SHINY_PLUGIN_KEYRING` and `SHINY_DEFAULT_PLUGINS_FILE` overrides. A
    /// local index (`file://`) is a developer's own build and needs no key.
    pub fn from_env() -> Self {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        let index_url = var("SHINY_PLUGIN_INDEX_URL").unwrap_or_else(|| DEFAULT_INDEX_URL.into());
        let local = index_url.starts_with("file://");
        Self {
            keyring: var("SHINY_PLUGIN_KEYRING")
                .map(PathBuf::from)
                .unwrap_or_else(|| DEFAULT_KEYRING.into()),
            allow_unsigned: local,
            allow_any_host: local,
            defaults_file: var("SHINY_DEFAULT_PLUGINS_FILE")
                .map(PathBuf::from)
                .unwrap_or_else(|| DEFAULT_PLUGINS_FILE.into()),
            auto_maintain: !matches!(
                var("SHINY_PLUGIN_AUTO_UPDATE").as_deref(),
                Some("0" | "false" | "off")
            ),
            index_url,
        }
    }
}

/// `index.json` as `scripts/build-plugin-archives.sh` writes it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Index {
    #[serde(default)]
    pub format: u32,
    #[serde(default)]
    pub release: String,
    #[serde(default)]
    pub plugins: Vec<Entry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub kind: String,
    pub arch: String,
    pub protocol: proto::VersionRange,
    pub url: String,
    pub size: u64,
    pub sha256: String,
    /// The oldest server this version works with (`min_host` in the plugin's
    /// `plugin.toml`); absent when any server speaking its protocol will do.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_host: Option<String>,
    /// Plugins this one takes over from (`replaces` in its `plugin.toml`):
    /// installing it carries their activation over and uninstalls them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replaces: Vec<String>,
    /// The plugin's store page ([`StoreBundle`]): localized texts, the
    /// changes of this version and screenshots. Absent in older indexes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store: Option<StoreRef>,
}

/// Where a plugin's store bundle is, and how to check it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreRef {
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

/// A plugin's store page, as `scripts/plugin-store.py` writes it: kept apart
/// from the index so the index stays small, checked by the SHA-256 the
/// signed index gives for it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StoreBundle {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub version: String,
    /// Language code -> `{"description": .., "summary": ..}`.
    #[serde(default)]
    pub i18n: HashMap<String, HashMap<String, String>>,
    /// Language code -> what changed in `version`, one short line each.
    #[serde(default)]
    pub changes: HashMap<String, Vec<String>>,
    #[serde(default)]
    pub screenshots: Vec<Screenshot>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Screenshot {
    pub url: String,
    pub sha256: String,
    pub size: u64,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
}

impl StoreBundle {
    /// The value for `locale`, its base language, then English.
    fn pick<'a, T>(map: &'a HashMap<String, T>, locale: &str) -> Option<&'a T> {
        let base = locale.split(['-', '_']).next().unwrap_or(locale);
        [locale, base, "en"].into_iter().find_map(|code| map.get(code))
    }

    fn text(&self, locale: &str, field: &str) -> Option<String> {
        let base = locale.split(['-', '_']).next().unwrap_or(locale);
        [locale, base, "en"]
            .into_iter()
            .filter_map(|code| self.i18n.get(code))
            .find_map(|t| t.get(field).filter(|v| !v.trim().is_empty()).cloned())
    }

    fn changes_for(&self, locale: &str) -> Vec<String> {
        Self::pick(&self.changes, locale).cloned().unwrap_or_default()
    }
}

impl Entry {
    /// Whether this server can run it.
    #[cfg(test)]
    fn compatible(&self) -> bool {
        self.compatible_with(env!("CARGO_PKG_VERSION"))
    }

    fn compatible_with(&self, host_version: &str) -> bool {
        self.arch == host_arch()
            && proto::negotiate(self.protocol, proto::VersionRange::current()).is_some()
            && host_satisfies(self.min_host.as_deref(), host_version)
    }
}

/// Is a server at `host_version` new enough for `min_host`? A requirement
/// that does not parse is not met: better no update than a broken window.
pub fn host_satisfies(min_host: Option<&str>, host_version: &str) -> bool {
    let Some(min) = min_host.map(str::trim).filter(|m| !m.is_empty()) else {
        return true;
    };
    match (
        semver::Version::parse(min),
        semver::Version::parse(host_version),
    ) {
        (Ok(min), Ok(host)) => host >= min,
        _ => false,
    }
}

impl Index {
    /// What the catalogue offers this server: for each plugin, the newest
    /// version it can run, in the catalogue's order.
    pub fn offers(&self) -> Vec<&Entry> {
        self.offers_for(env!("CARGO_PKG_VERSION"))
    }

    fn offers_for(&self, host_version: &str) -> Vec<&Entry> {
        let best = self.newest_for(host_version);
        // A plugin another offered plugin replaces is not offered any more.
        let replaced: BTreeSet<&str> = best
            .iter()
            .flat_map(|e| e.replaces.iter().map(String::as_str).filter(move |r| *r != e.name))
            .collect();
        best.into_iter().filter(|e| !replaced.contains(e.name.as_str())).collect()
    }

    fn newest_for(&self, host_version: &str) -> Vec<&Entry> {
        let mut best: Vec<&Entry> = Vec::new();
        for entry in self
            .plugins
            .iter()
            .filter(|e| e.compatible_with(host_version))
        {
            match best.iter_mut().find(|b| b.name == entry.name) {
                Some(slot) => {
                    if newer(&entry.version, &slot.version) {
                        *slot = entry;
                    }
                }
                None => best.push(entry),
            }
        }
        best
    }
}

/// The architecture names the archives use (Debian's).
pub fn host_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        other => other,
    }
}

fn newer(candidate: &str, installed: &str) -> bool {
    match (
        semver::Version::parse(candidate),
        semver::Version::parse(installed),
    ) {
        (Ok(c), Ok(i)) => c > i,
        _ => false,
    }
}

/// What the background maintenance does with one offered entry.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Decision {
    Skip,
    /// Install or update it.
    Install,
    /// It is installed and current, but plugins it replaces are still
    /// installed: finish the takeover.
    Retire,
}

/// The plugins `entry` replaces that are installed here.
fn replaced_installed<'a>(entry: &'a Entry, installed: &HashMap<String, String>) -> Vec<&'a str> {
    entry
        .replaces
        .iter()
        .map(String::as_str)
        .filter(|r| *r != entry.name && installed.contains_key(*r))
        .collect()
}

/// Decide what maintenance does with `entry`, given what is installed, the
/// system's default list and the defaults this account already had once.
fn decide(
    entry: &Entry,
    installed: &HashMap<String, String>,
    defaults: &BTreeSet<String>,
    seeded: &BTreeSet<String>,
) -> Decision {
    let replaced = replaced_installed(entry, installed);
    match installed.get(&entry.name) {
        // Installed: keep it current (a system copy is the package's
        // business, but a newer catalogue build may override it).
        Some(version) if newer(&entry.version, version) => Decision::Install,
        Some(_) if !replaced.is_empty() => Decision::Retire,
        Some(_) => Decision::Skip,
        // Takes over from a plugin this server has.
        None if !replaced.is_empty() => Decision::Install,
        None => {
            // A predecessor the user removed: its successor stays away too.
            let removed_predecessor = entry
                .replaces
                .iter()
                .any(|r| seeded.contains(r) && !installed.contains_key(r));
            if removed_predecessor || seeded.contains(&entry.name) {
                return Decision::Skip;
            }
            // A default this account never had, or the successor of one (an
            // older default list may still name the plugin it replaces).
            let default = defaults.contains(&entry.name)
                || entry.replaces.iter().any(|r| defaults.contains(r));
            if default {
                Decision::Install
            } else {
                Decision::Skip
            }
        }
    }
}

/// Give `new` the activation state every user had for `old`: a user's own
/// row for `new` (a choice made already) wins.
pub async fn carry_activation(pool: &sqlx::SqlitePool, old: &str, new: &str) -> Result<u64, sqlx::Error> {
    let done = sqlx::query(
        "INSERT OR IGNORE INTO user_plugin_states (user_id, plugin_name, enabled, updated_at) \
         SELECT user_id, ?2, enabled, datetime('now') FROM user_plugin_states WHERE plugin_name = ?1",
    )
    .bind(old)
    .bind(new)
    .execute(pool)
    .await?;
    Ok(done.rows_affected())
}

#[derive(Debug, Clone, Default, Serialize)]
struct Status {
    /// `downloading`, `installing` or `failed`.
    state: String,
    progress: u8,
    error: Option<String>,
}

struct Cached {
    result: Result<Index, String>,
    fetched: Instant,
}

impl Cached {
    fn fresh(&self) -> bool {
        let ttl = if self.result.is_ok() {
            INDEX_TTL
        } else {
            RETRY_TTL
        };
        self.fetched.elapsed() < ttl
    }
}

/// The catalogue, shared through `AppState`.
#[derive(Clone)]
pub struct Catalog {
    inner: Arc<Inner>,
}

struct Inner {
    settings: Settings,
    client: reqwest::Client,
    cached: parking_lot::Mutex<Option<Cached>>,
    refreshing: AtomicBool,
    status: parking_lot::Mutex<HashMap<String, Status>>,
    /// Store bundles by SHA-256.
    store: parking_lot::Mutex<HashMap<String, Arc<StoreBundle>>>,
    store_loading: AtomicBool,
}

impl Catalog {
    pub fn new(settings: Settings) -> Self {
        let client = reqwest::Client::builder()
            .user_agent(concat!(
                "Shiny/",
                env!("CARGO_PKG_VERSION"),
                " (plugin catalogue)"
            ))
            .timeout(Duration::from_secs(600))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            inner: Arc::new(Inner {
                settings,
                client,
                cached: parking_lot::Mutex::new(None),
                refreshing: AtomicBool::new(false),
                status: parking_lot::Mutex::new(HashMap::new()),
                store: parking_lot::Mutex::new(HashMap::new()),
                store_loading: AtomicBool::new(false),
            }),
        }
    }

    pub fn settings(&self) -> &Settings {
        &self.inner.settings
    }

    fn host_allowed(&self, url: &str) -> bool {
        if self.inner.settings.allow_any_host {
            return true;
        }
        let Some(rest) = url.strip_prefix("https://") else {
            return false;
        };
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        let host = authority.rsplit('@').next().unwrap_or(authority);
        let host = host.split(':').next().unwrap_or(host).to_ascii_lowercase();
        ALLOWED_HOSTS.contains(&host.as_str())
    }

    /// Bytes behind a URL: `https://` from an allowed host, or a local
    /// `file://` in development.
    async fn fetch(&self, url: &str, max: u64, progress: Option<&str>) -> Result<Vec<u8>, String> {
        if !self.host_allowed(url) {
            return Err(format!(
                "refusing to download {url}: not a LiteAura release host"
            ));
        }
        if let Some(path) = url.strip_prefix("file://") {
            let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
            if bytes.len() as u64 > max {
                return Err(format!("{path} is larger than {max} bytes"));
            }
            return Ok(bytes);
        }
        let response = self
            .inner
            .client
            .get(url)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if !response.status().is_success() {
            return Err(format!("{url} answered {}", response.status()));
        }
        let total = response.content_length().unwrap_or(0);
        if total > max {
            return Err(format!("{url} is larger than {max} bytes"));
        }
        let mut bytes = Vec::with_capacity(total as usize);
        let mut stream = response.bytes_stream();
        while let Some(chunk) = futures::StreamExt::next(&mut stream).await {
            let chunk = chunk.map_err(|e| e.to_string())?;
            bytes.extend_from_slice(&chunk);
            if bytes.len() as u64 > max {
                return Err(format!("{url} grew past {max} bytes"));
            }
            if let (Some(name), true) = (progress, total > 0) {
                let pct = ((bytes.len() as u64 * 100) / total).min(99) as u8;
                self.set_status(name, "downloading", pct, None);
            }
        }
        Ok(bytes)
    }

    /// Fetch the index and check its signature.
    async fn load_index(&self) -> Result<Index, String> {
        let settings = &self.inner.settings;
        let body = self
            .fetch(&settings.index_url, MAX_INDEX_BYTES as u64, None)
            .await?;
        match self
            .fetch(&format!("{}.sig", settings.index_url), 64 * 1024, None)
            .await
        {
            Ok(signature) => verify_signature(&settings.keyring, &body, &signature).await?,
            Err(error) if !settings.allow_unsigned => {
                return Err(format!("the catalogue signature is missing: {error}"))
            }
            Err(_) => {}
        }
        serde_json::from_slice(&body).map_err(|e| format!("unreadable catalogue: {e}"))
    }

    /// The cached index, refreshed now when stale (or forced).
    pub async fn index(&self, force: bool) -> Result<Index, String> {
        if !force {
            if let Some(cached) = self.inner.cached.lock().as_ref().filter(|c| c.fresh()) {
                return cached.result.clone();
            }
        }
        let result = self.load_index().await;
        if let Err(error) = &result {
            tracing::warn!("plugin catalogue: {error}");
        }
        *self.inner.cached.lock() = Some(Cached {
            result: result.clone(),
            fetched: Instant::now(),
        });
        result
    }

    fn spawn_refresh(&self, force: bool) {
        if self.inner.refreshing.swap(true, Ordering::SeqCst) {
            return;
        }
        let catalog = self.clone();
        tokio::spawn(async move {
            let _ = catalog.index(force).await;
            catalog.inner.refreshing.store(false, Ordering::SeqCst);
        });
    }

    fn set_status(&self, name: &str, state: &str, progress: u8, error: Option<String>) {
        self.inner.status.lock().insert(
            name.to_string(),
            Status {
                state: state.into(),
                progress,
                error,
            },
        );
    }

    /// Fetch, check and cache the store bundles `offers` point at that are
    /// not in memory yet, in the background. Bundles live on disk by hash, so
    /// a restart does not download them again.
    fn spawn_store_load(&self, cache_dir: PathBuf, refs: Vec<StoreRef>) {
        if self.missing_store(&refs).is_empty() || self.inner.store_loading.swap(true, Ordering::SeqCst) {
            return;
        }
        let catalog = self.clone();
        tokio::spawn(async move {
            catalog.load_store(&cache_dir, refs).await;
            catalog.inner.store_loading.store(false, Ordering::SeqCst);
        });
    }

    fn missing_store(&self, refs: &[StoreRef]) -> Vec<StoreRef> {
        let store = self.inner.store.lock();
        refs.iter()
            .filter(|r| !store.contains_key(&r.sha256.to_ascii_lowercase()))
            .cloned()
            .collect()
    }

    async fn load_store(&self, cache_dir: &Path, refs: Vec<StoreRef>) {
        for r in self.missing_store(&refs) {
            match self.cached_blob(cache_dir, &r.url, &r.sha256, MAX_STORE_BYTES.min(r.size.max(1))).await {
                Ok(bytes) => match serde_json::from_slice::<StoreBundle>(&bytes) {
                    Ok(bundle) => {
                        self.inner.store.lock().insert(r.sha256.to_ascii_lowercase(), Arc::new(bundle));
                    }
                    Err(error) => tracing::warn!("plugin store page {}: {error}", r.url),
                },
                Err(error) => tracing::info!("plugin store page {}: {error}", r.url),
            }
        }
    }

    /// Bytes with a known SHA-256: from the cache directory when present,
    /// else downloaded, checked and written there.
    async fn cached_blob(&self, cache_dir: &Path, url: &str, sha256: &str, max: u64) -> Result<Vec<u8>, String> {
        let sha = sha256.to_ascii_lowercase();
        if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("bad checksum '{sha256}'"));
        }
        let path = cache_dir.join(&sha);
        if let Ok(bytes) = std::fs::read(&path) {
            if hex::encode(sha2::Sha256::digest(&bytes)) == sha {
                return Ok(bytes);
            }
            let _ = std::fs::remove_file(&path);
        }
        let bytes = self.fetch(url, max, None).await?;
        let actual = hex::encode(sha2::Sha256::digest(&bytes));
        if actual != sha {
            return Err(format!("checksum mismatch for {url}: expected {sha}, got {actual}"));
        }
        if std::fs::create_dir_all(cache_dir).is_ok() {
            let tmp = cache_dir.join(format!(".{sha}.part"));
            if std::fs::write(&tmp, &bytes).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
        Ok(bytes)
    }

    /// The bundle an entry points at, when it has been loaded.
    fn store_of(&self, entry: &Entry) -> Option<Arc<StoreBundle>> {
        let r = entry.store.as_ref()?;
        self.inner.store.lock().get(&r.sha256.to_ascii_lowercase()).cloned()
    }

    /// A screenshot of an offered plugin, by its SHA-256.
    pub async fn screenshot(&self, state: &AppState, sha256: &str) -> Option<Vec<u8>> {
        let sha = sha256.to_ascii_lowercase();
        let cache_dir = PathBuf::from(&state.config.plugins_dir).join(STORE_CACHE_DIR);
        let find = || {
            let store = self.inner.store.lock();
            store
                .values()
                .flat_map(|b| b.screenshots.iter())
                .find(|s| s.sha256.eq_ignore_ascii_case(&sha))
                .cloned()
        };
        let shot = match find() {
            Some(shot) => shot,
            // Asked before the store pages were loaded (a fresh start).
            None => {
                let index = self.index(false).await.ok()?;
                let refs: Vec<StoreRef> = index.offers().iter().filter_map(|e| e.store.clone()).collect();
                self.load_store(&cache_dir, refs).await;
                find()?
            }
        };
        match self
            .cached_blob(&cache_dir, &shot.url, &shot.sha256, MAX_SCREENSHOT_BYTES.min(shot.size.max(1)))
            .await
        {
            Ok(bytes) => Some(bytes),
            Err(error) => {
                tracing::info!("plugin screenshot: {error}");
                None
            }
        }
    }

    fn busy(&self, name: &str) -> bool {
        self.inner
            .status
            .lock()
            .get(name)
            .is_some_and(|s| s.state == "downloading" || s.state == "installing")
    }

    /// What the Plugin manager shows. Never waits on the network: a stale or
    /// missing index is refreshed in the background (the window polls).
    pub fn snapshot(&self, state: &AppState) -> serde_json::Value {
        let cached = self
            .inner
            .cached
            .lock()
            .as_ref()
            .map(|c| (c.result.clone(), c.fresh()));
        if !matches!(cached, Some((_, true))) {
            self.spawn_refresh(false);
        }
        let installed: HashMap<String, String> = state
            .plugins
            .list()
            .into_iter()
            .map(|m| (m.name, m.version.to_string()))
            .collect();
        let status = self.inner.status.lock().clone();
        let (index, error) = match cached.map(|(r, _)| r) {
            Some(Ok(index)) => (Some(index), None),
            Some(Err(error)) => (None, Some(error)),
            None => (None, None),
        };
        let offers: Vec<&Entry> = index
            .as_ref()
            .map(|index| index.offers())
            .unwrap_or_default();
        let refs: Vec<StoreRef> = offers.iter().filter_map(|e| e.store.clone()).collect();
        self.spawn_store_load(
            PathBuf::from(&state.config.plugins_dir).join(STORE_CACHE_DIR),
            refs,
        );
        let locale = crate::i18n::current_locale();
        let plugins: Vec<serde_json::Value> = offers
            .into_iter()
            .map(|entry| {
                let store = self.store_of(entry);
                let text = |field: &str, fallback: &str| {
                    store
                        .as_ref()
                        .and_then(|b| b.text(&locale, field))
                        .unwrap_or_else(|| fallback.to_string())
                };
                // Changes are shown for the version they describe only.
                let changes = store
                    .as_ref()
                    .filter(|b| b.version == entry.version)
                    .map(|b| b.changes_for(&locale))
                    .unwrap_or_default();
                let screenshots: Vec<serde_json::Value> = store
                    .as_ref()
                    .map(|b| {
                        b.screenshots
                            .iter()
                            .map(|s| json!({ "sha256": s.sha256, "width": s.width, "height": s.height }))
                            .collect()
                    })
                    .unwrap_or_default();
                let installed_version = installed.get(&entry.name).cloned();
                let update_available = installed_version
                    .as_deref()
                    .is_some_and(|v| newer(&entry.version, v));
                let system = state.plugins.is_system_only(&entry.name);
                let s = status.get(&entry.name).cloned().unwrap_or_default();
                json!({
                    "name": entry.name,
                    "version": entry.version,
                    "description": text("description", &entry.description),
                    "summary": text("summary", &entry.summary),
                    "changes": changes,
                    "screenshots": screenshots,
                    "category": entry.category,
                    "size": entry.size,
                    "installed_version": installed_version,
                    "update_available": update_available,
                    "system": system,
                    "replaces": entry.replaces,
                    "state": if s.state.is_empty() { "idle".to_string() } else { s.state },
                    "progress": s.progress,
                    "error": s.error,
                })
            })
            .collect();
        json!({
            "refreshing": self.inner.refreshing.load(Ordering::SeqCst)
                || self.inner.store_loading.load(Ordering::SeqCst),
            "release": index.as_ref().map(|i| i.release.clone()),
            // No network is a wait; anything else (not published yet, a bad
            // signature) is the catalogue being unavailable.
            "offline": error.as_deref().is_some_and(network_error),
            "error": error,
            "plugins": plugins,
        })
    }

    /// Start installing (or updating) one plugin; the snapshot follows it.
    pub async fn start_install(&self, state: &AppState, name: &str) -> Result<(), AppError> {
        if self.busy(name) {
            return Err(AppError::BadRequest(format!(
                "{name} is already being installed"
            )));
        }
        let index = self.index(false).await.map_err(AppError::Internal)?;
        let entry = index
            .offers()
            .into_iter()
            .find(|e| e.name == name)
            .cloned()
            .ok_or_else(|| {
                AppError::NotFound(format!("the catalogue offers no '{name}' for this system"))
            })?;
        self.set_status(name, "downloading", 0, None);
        let catalog = self.clone();
        let state = state.clone();
        tokio::spawn(async move {
            if let Err(error) = catalog.install(&state, &entry).await {
                let plugins_dir = PathBuf::from(&state.config.plugins_dir);
                log_event(
                    &plugins_dir,
                    &format!(
                        "catalog-install-failed name={} version={} {error}",
                        entry.name, entry.version
                    ),
                );
                catalog.set_status(&entry.name, "failed", 0, Some(error.to_string()));
            }
        });
        Ok(())
    }

    /// Download, verify and install one entry. Returns the installed name.
    pub async fn install(&self, state: &AppState, entry: &Entry) -> Result<String, AppError> {
        let plugins_dir = PathBuf::from(&state.config.plugins_dir);
        log_event(
            &plugins_dir,
            &format!(
                "catalog-download-begin name={} version={} bytes={}",
                entry.name, entry.version, entry.size
            ),
        );
        self.set_status(&entry.name, "downloading", 0, None);
        let bytes = self
            .fetch(&entry.url, MAX_ARCHIVE_BYTES, Some(&entry.name))
            .await
            .map_err(|e| AppError::Internal(format!("download failed: {e}")))?;
        let actual = hex::encode(sha2::Sha256::digest(&bytes));
        if !actual.eq_ignore_ascii_case(&entry.sha256) {
            return Err(AppError::BadRequest(format!(
                "checksum mismatch for {}: the catalogue says {}, the download is {actual}",
                entry.name, entry.sha256
            )));
        }
        log_event(
            &plugins_dir,
            &format!("catalog-verify-ok name={} sha256={actual}", entry.name),
        );
        self.set_status(&entry.name, "installing", 100, None);
        let installed = crate::plugins::installer::install_archive(
            bytes,
            &plugins_dir,
            &state.plugins,
            state.plugin_ctx(),
        )
        .await?;
        if installed != entry.name {
            log_event(
                &plugins_dir,
                &format!(
                    "catalog-name-mismatch expected={} installed={installed}",
                    entry.name
                ),
            );
        }
        if let Some(rebuild) = &state.router_rebuild {
            rebuild();
        }
        log_event(
            &plugins_dir,
            &format!(
                "catalog-install-ok name={installed} version={}",
                entry.version
            ),
        );
        self.retire_replaced(state, entry).await;
        self.inner.status.lock().remove(&entry.name);
        Ok(installed)
    }

    /// Finish a takeover: for each installed plugin `entry` replaces, carry
    /// every user's activation over to `entry`, then uninstall it. Its
    /// database tables stay (an uninstall never drops them), so the new
    /// plugin's migrations can read them. A system copy cannot be removed
    /// and is left alone.
    async fn retire_replaced(&self, state: &AppState, entry: &Entry) {
        let plugins_dir = PathBuf::from(&state.config.plugins_dir);
        if !state.plugins.is_installed(&entry.name) {
            return;
        }
        let mut seeded = read_seeded(&plugins_dir);
        // The index entry's list, and the installed manifest's own.
        let mut olds: Vec<String> = entry.replaces.clone();
        for r in state.plugins.replaces_for(&entry.name) {
            if !olds.contains(&r) {
                olds.push(r);
            }
        }
        for old in olds.iter().filter(|r| **r != entry.name) {
            if crate::plugins::loader::validate_plugin_name(old).is_err() || !state.plugins.is_installed(old) {
                continue;
            }
            match carry_activation(state.plugins.pool(), old, &entry.name).await {
                Ok(n) => log_event(
                    &plugins_dir,
                    &format!("catalog-replace-activation old={old} new={} users={n}", entry.name),
                ),
                Err(error) => {
                    log_event(
                        &plugins_dir,
                        &format!("catalog-replace-failed old={old} new={} {error}", entry.name),
                    );
                    continue;
                }
            }
            if state.plugins.is_system_only(old) {
                log_event(&plugins_dir, &format!("catalog-replace-kept-system old={old} new={}", entry.name));
                continue;
            }
            match crate::plugins::admin_api::uninstall_plugin(state, old).await {
                Ok(_) => {
                    // Counted as had: an older default list naming it must
                    // not bring it back.
                    seeded.insert(old.clone());
                    log_event(&plugins_dir, &format!("catalog-replace-ok old={old} new={}", entry.name));
                }
                Err(error) => log_event(
                    &plugins_dir,
                    &format!("catalog-replace-failed old={old} new={} {error}", entry.name),
                ),
            }
        }
        seeded.insert(entry.name.clone());
        write_seeded(&plugins_dir, &seeded);
    }

    /// Install missing defaults once and update what is behind. Returns what
    /// it installed or updated.
    pub async fn maintain(&self, state: &AppState) -> Result<Vec<String>, String> {
        let index = self.index(false).await?;
        let plugins_dir = PathBuf::from(&state.config.plugins_dir);
        let mut seeded = read_seeded(&plugins_dir);
        let defaults = read_defaults(&self.inner.settings.defaults_file);
        let installed: HashMap<String, String> = state
            .plugins
            .list()
            .into_iter()
            .map(|m| (m.name, m.version.to_string()))
            .collect();
        let mut done = Vec::new();
        for entry in index.offers() {
            if self.busy(&entry.name) {
                continue;
            }
            match decide(entry, &installed, &defaults, &seeded) {
                Decision::Skip => continue,
                Decision::Retire => {
                    self.retire_replaced(state, entry).await;
                    seeded = read_seeded(&plugins_dir);
                    done.push(entry.name.clone());
                    continue;
                }
                Decision::Install => {}
            }
            match self.install(state, entry).await {
                Ok(name) => {
                    // `install` may have retired replaced plugins and
                    // recorded them; keep its record.
                    seeded.extend(read_seeded(&plugins_dir));
                    seeded.insert(name.clone());
                    seeded.extend(entry.replaces.iter().cloned());
                    done.push(name);
                }
                Err(error) => {
                    log_event(
                        &plugins_dir,
                        &format!("catalog-maintain-failed name={} {error}", entry.name),
                    );
                    self.set_status(&entry.name, "failed", 0, Some(error.to_string()));
                }
            }
        }
        // Defaults already present (a live system, an upgrade) count as had.
        for name in &defaults {
            if installed.contains_key(name) {
                seeded.insert(name.clone());
            }
        }
        write_seeded(&plugins_dir, &seeded);
        Ok(done)
    }

    /// Run [`Catalog::maintain`] shortly after start-up and then periodically.
    pub fn spawn_maintenance(&self, state: AppState) {
        if !self.inner.settings.auto_maintain {
            return;
        }
        let catalog = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(20)).await;
            loop {
                let wait = match catalog.maintain(&state).await {
                    Ok(done) => {
                        if !done.is_empty() {
                            tracing::info!(
                                "plugin catalogue installed or updated: {}",
                                done.join(", ")
                            );
                        }
                        INDEX_TTL
                    }
                    Err(error) => {
                        tracing::info!("plugin catalogue not reachable yet: {error}");
                        RETRY_TTL
                    }
                };
                tokio::time::sleep(wait).await;
            }
        });
    }
}

/// Whether a fetch failed for want of a network rather than because of the
/// answer (a 404, a bad signature).
fn network_error(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    [
        "error sending request",
        "dns error",
        "failed to lookup address",
        "connection refused",
        "connection reset",
        "network is unreachable",
        "no route to host",
        "temporary failure",
        "timed out",
    ]
    .iter()
    .any(|needle| error.contains(needle))
}

/// Check a detached OpenPGP signature with `gpgv` (part of every Debian
/// system: APT uses it for the same job).
async fn verify_signature(keyring: &Path, data: &[u8], signature: &[u8]) -> Result<(), String> {
    if !keyring.is_file() {
        return Err(format!("no archive keyring at {}", keyring.display()));
    }
    let dir = std::env::temp_dir().join(format!("shiny-catalog-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir(&dir).map_err(|e| e.to_string())?;
    let data_path = dir.join("index.json");
    let sig_path = dir.join("index.json.sig");
    let written =
        std::fs::write(&data_path, data).and_then(|_| std::fs::write(&sig_path, signature));
    let output = match written {
        Ok(()) => tokio::process::Command::new("gpgv")
            .arg("--keyring")
            .arg(keyring)
            .arg(&sig_path)
            .arg(&data_path)
            .output()
            .await
            .map_err(|e| format!("gpgv: {e}")),
        Err(e) => Err(e.to_string()),
    };
    let _ = std::fs::remove_dir_all(&dir);
    let output = output?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "the catalogue signature does not verify: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

fn read_defaults(path: &Path) -> BTreeSet<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(|l| l.split('#').next().unwrap_or("").trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

fn read_seeded(plugins_dir: &Path) -> BTreeSet<String> {
    std::fs::read(plugins_dir.join(SEEDED_FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

fn write_seeded(plugins_dir: &Path, seeded: &BTreeSet<String>) {
    if let Ok(json) = serde_json::to_vec_pretty(seeded) {
        let tmp = plugins_dir.join(format!("{SEEDED_FILE}.new"));
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(tmp, plugins_dir.join(SEEDED_FILE));
        }
    }
}

// ── HTTP ────────────────────────────────────────────────────────────────────

/// GET /api/plugins/catalog — the catalogue with each plugin's state here.
pub async fn catalog_list(
    State(state): State<AppState>,
    Extension(_traveler): Extension<Traveler>,
) -> Result<Json<serde_json::Value>, AppError> {
    Ok(Json(
        json!({ "success": true, "data": state.catalog.snapshot(&state) }),
    ))
}

/// POST /api/plugins/catalog/refresh — look at the catalogue again now.
pub async fn catalog_refresh(
    State(state): State<AppState>,
    Extension(_traveler): Extension<Traveler>,
) -> Result<Json<serde_json::Value>, AppError> {
    state
        .catalog
        .index(true)
        .await
        .map_err(AppError::Internal)?;
    Ok(Json(
        json!({ "success": true, "data": state.catalog.snapshot(&state) }),
    ))
}

/// GET /api/plugins/catalog/screenshot/:sha256 — a store screenshot.
pub async fn catalog_screenshot(
    State(state): State<AppState>,
    Extension(_traveler): Extension<Traveler>,
    axum::extract::Path(sha): axum::extract::Path<String>,
) -> Result<axum::response::Response, AppError> {
    use axum::response::IntoResponse;
    let bytes = state
        .catalog
        .screenshot(&state, &sha)
        .await
        .ok_or_else(|| AppError::NotFound(format!("no screenshot '{sha}'")))?;
    let mime = match bytes.get(..4) {
        Some([0x89, b'P', b'N', b'G']) => "image/png",
        Some([b'R', b'I', b'F', b'F']) => "image/webp",
        _ => "image/jpeg",
    };
    Ok((
        [
            (axum::http::header::CONTENT_TYPE, mime),
            (axum::http::header::CACHE_CONTROL, "private, max-age=31536000, immutable"),
        ],
        bytes,
    )
        .into_response())
}

/// POST /api/plugins/catalog/install  body {"name":"word"} — install or update.
pub async fn catalog_install(
    State(state): State<AppState>,
    Extension(_traveler): Extension<Traveler>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, AppError> {
    let name = body
        .get("name")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AppError::BadRequest("name required".into()))?;
    crate::plugins::loader::validate_plugin_name(name)?;
    state.catalog.start_install(&state, name).await?;
    Ok(Json(
        json!({ "success": true, "data": { "installing": name } }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> Catalog {
        Catalog::new(Settings {
            index_url: DEFAULT_INDEX_URL.into(),
            keyring: DEFAULT_KEYRING.into(),
            allow_unsigned: false,
            allow_any_host: false,
            defaults_file: DEFAULT_PLUGINS_FILE.into(),
            auto_maintain: false,
        })
    }

    #[test]
    fn only_release_hosts_over_https_are_allowed() {
        let c = catalog();
        assert!(
            c.host_allowed("https://github.com/askscience/liteaura/releases/download/v1/word.tar.gz")
        );
        assert!(c.host_allowed("https://askscience.github.io/shiny/plugins/index.json"));
        assert!(!c.host_allowed("http://github.com/x"));
        assert!(!c.host_allowed("https://github.com.evil.example/x"));
        assert!(!c.host_allowed("https://evil.example@github.com.evil.example/x"));
        assert!(!c.host_allowed("file:///etc/passwd"));
    }

    #[test]
    fn compatibility_needs_the_arch_and_a_shared_protocol() {
        let entry = |arch: &str, min, max| Entry {
            name: "x".into(),
            version: "1.0.0".into(),
            description: String::new(),
            summary: String::new(),
            category: String::new(),
            kind: String::new(),
            arch: arch.into(),
            protocol: proto::VersionRange { min, max },
            url: String::new(),
            size: 0,
            sha256: String::new(),
            min_host: None,
            replaces: Vec::new(),
            store: None,
        };
        assert!(entry(host_arch(), proto::PROTOCOL_MIN, proto::PROTOCOL_MAX).compatible());
        assert!(!entry("sparc", proto::PROTOCOL_MIN, proto::PROTOCOL_MAX).compatible());
        assert!(!entry(
            host_arch(),
            proto::PROTOCOL_MAX + 1,
            proto::PROTOCOL_MAX + 2
        )
        .compatible());
    }

    #[test]
    fn a_store_bundle_reads_in_the_language_asked_with_english_behind() {
        let bundle: StoreBundle = serde_json::from_value(json!({
            "name": "word", "version": "1.2.0",
            "i18n": {
                "en": {"description": "Write documents", "summary": "Docs"},
                "it": {"description": "Scrivi documenti", "summary": ""},
                "pt": {"description": "Escreva documentos"}
            },
            "changes": {"en": ["Faster"], "it": ["Più veloce"]},
            "screenshots": [{"url": "https://github.com/x.png", "sha256": "ab", "size": 3}]
        }))
        .unwrap();
        assert_eq!(bundle.text("it", "description").as_deref(), Some("Scrivi documenti"));
        // An empty translation falls back to English.
        assert_eq!(bundle.text("it", "summary").as_deref(), Some("Docs"));
        assert_eq!(bundle.text("pt-BR", "description").as_deref(), Some("Escreva documentos"));
        assert_eq!(bundle.text("ja", "description").as_deref(), Some("Write documents"));
        assert_eq!(bundle.changes_for("it"), vec!["Più veloce".to_string()]);
        assert_eq!(bundle.changes_for("de"), vec!["Faster".to_string()]);
        assert_eq!(bundle.screenshots[0].width, 0);
    }

    #[test]
    fn an_index_entry_reads_and_writes_its_store_page_additively() {
        let mut value = serde_json::to_value(offer("word", "1.0.0", None)).unwrap();
        assert!(value.get("store").is_none());
        value["store"] = json!({"url": "https://github.com/s.json", "sha256": "cd", "size": 9});
        let entry: Entry = serde_json::from_value(value).unwrap();
        assert_eq!(entry.store.unwrap().size, 9);
    }

    #[tokio::test]
    async fn a_cached_blob_is_checked_against_its_hash() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("shot.png");
        std::fs::write(&src, b"pixels").unwrap();
        let sha = hex::encode(sha2::Sha256::digest(b"pixels"));
        let mut settings = catalog().inner.settings.clone();
        settings.allow_any_host = true;
        let c = Catalog::new(settings);
        let cache = dir.path().join("cache");
        let url = format!("file://{}", src.display());
        assert_eq!(c.cached_blob(&cache, &url, &sha, 100).await.unwrap(), b"pixels");
        // Served from the cache once the source is gone.
        std::fs::remove_file(&src).unwrap();
        assert_eq!(c.cached_blob(&cache, &url, &sha, 100).await.unwrap(), b"pixels");
        // A wrong hash is refused.
        std::fs::write(&src, b"other").unwrap();
        let wrong = hex::encode(sha2::Sha256::digest(b"nope"));
        assert!(c.cached_blob(&cache, &url, &wrong, 100).await.is_err());
        assert!(c.cached_blob(&cache, &url, "../etc", 100).await.is_err());
    }

    #[test]
    fn a_missing_catalogue_is_not_a_missing_network() {
        assert!(network_error("error sending request for url (https://x): dns error"));
        assert!(network_error("operation timed out"));
        assert!(!network_error("https://askscience.github.io/shiny/plugins/index.json answered 404 Not Found"));
        assert!(!network_error("the catalogue signature does not verify: BAD signature"));
    }

    fn offer(name: &str, version: &str, min_host: Option<&str>) -> Entry {
        Entry {
            name: name.into(),
            version: version.into(),
            description: String::new(),
            summary: String::new(),
            category: String::new(),
            kind: String::new(),
            arch: host_arch().into(),
            protocol: proto::VersionRange::current(),
            url: String::new(),
            size: 0,
            sha256: String::new(),
            min_host: min_host.map(str::to_string),
            replaces: Vec::new(),
            store: None,
        }
    }

    fn replacing(name: &str, version: &str, min_host: Option<&str>, old: &[&str]) -> Entry {
        let mut e = offer(name, version, min_host);
        e.replaces = old.iter().map(|s| s.to_string()).collect();
        e
    }

    fn names(list: &[&str]) -> BTreeSet<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn installed(list: &[(&str, &str)]) -> HashMap<String, String> {
        list.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect()
    }

    #[test]
    fn a_replaced_plugin_is_not_offered_where_its_successor_is() {
        let index = Index {
            format: 2,
            release: String::new(),
            plugins: vec![
                offer("radio", "0.1.3", None),
                replacing("music", "0.2.0", Some("0.4.0"), &["radio"]),
                offer("word", "0.1.0", None),
            ],
        };
        let offered = |host: &str| -> Vec<String> {
            index.offers_for(host).into_iter().map(|e| e.name.clone()).collect()
        };
        // A server too old for the successor keeps the old plugin.
        assert_eq!(offered("0.3.9"), vec!["radio", "word"]);
        assert_eq!(offered("0.4.0"), vec!["music", "word"]);
        // A plugin naming itself replaces nothing.
        let selfish = Index { format: 2, release: String::new(), plugins: vec![replacing("x", "1.0.0", None, &["x"])] };
        assert_eq!(selfish.offers_for("0.4.0").len(), 1);
    }

    #[test]
    fn an_index_entry_reads_and_writes_replaces_additively() {
        let index: Index = serde_json::from_str(
            r#"{"format":2,"release":"0.4.0","plugins":[{"name":"music","version":"0.2.0",
                "arch":"amd64","protocol":{"min":1,"max":1},"url":"u","size":1,"sha256":"s",
                "replaces":["radio"]}]}"#,
        )
        .unwrap();
        assert_eq!(index.plugins[0].replaces, vec!["radio".to_string()]);
        // An entry without it serializes as before (older readers see no new key).
        let plain = serde_json::to_value(offer("word", "0.1.0", None)).unwrap();
        assert!(plain.get("replaces").is_none());
    }

    #[test]
    fn maintenance_takes_over_from_a_replaced_plugin() {
        let music = replacing("music", "0.2.0", None, &["radio"]);
        let none = BTreeSet::new();
        // Radio installed: install music (which retires radio).
        assert_eq!(decide(&music, &installed(&[("radio", "0.1.3")]), &none, &none), Decision::Install);
        // Both installed (a takeover cut short): finish it.
        assert_eq!(
            decide(&music, &installed(&[("radio", "0.1.3"), ("music", "0.2.0")]), &none, &none),
            Decision::Retire
        );
        // Both installed and music behind: update it (the update retires radio).
        assert_eq!(
            decide(&music, &installed(&[("radio", "0.1.3"), ("music", "0.1.0")]), &none, &none),
            Decision::Install
        );
        // Takeover done: nothing to do.
        assert_eq!(decide(&music, &installed(&[("music", "0.2.0")]), &none, &none), Decision::Skip);
        // A new account whose default list still names radio gets music.
        assert_eq!(decide(&music, &installed(&[]), &names(&["radio"]), &none), Decision::Install);
        assert_eq!(decide(&music, &installed(&[]), &names(&["music"]), &none), Decision::Install);
        // The user removed radio once: music does not arrive on its own.
        assert_eq!(decide(&music, &installed(&[]), &names(&["radio"]), &names(&["radio"])), Decision::Skip);
        assert_eq!(decide(&music, &installed(&[]), &names(&["music"]), &names(&["radio"])), Decision::Skip);
        // Not a default and nothing to replace: left to the user.
        assert_eq!(decide(&music, &installed(&[("word", "1.0.0")]), &none, &none), Decision::Skip);
        // A plain plugin behaves as before.
        let word = offer("word", "0.2.0", None);
        assert_eq!(decide(&word, &installed(&[("word", "0.1.0")]), &none, &none), Decision::Install);
        assert_eq!(decide(&word, &installed(&[]), &names(&["word"]), &none), Decision::Install);
        assert_eq!(decide(&word, &installed(&[]), &names(&["word"]), &names(&["word"])), Decision::Skip);
    }

    #[tokio::test]
    async fn activation_is_carried_to_the_successor() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::query(
            "CREATE TABLE user_plugin_states (user_id TEXT NOT NULL, plugin_name TEXT NOT NULL, \
             enabled INTEGER NOT NULL DEFAULT 1, updated_at TEXT NOT NULL DEFAULT (datetime('now')), \
             PRIMARY KEY (user_id, plugin_name))",
        )
        .execute(&pool)
        .await
        .unwrap();
        for (user, plugin, enabled) in [("ann", "radio", 1), ("bob", "radio", 0), ("cy", "radio", 1), ("cy", "music", 0)] {
            sqlx::query("INSERT INTO user_plugin_states (user_id, plugin_name, enabled) VALUES (?1, ?2, ?3)")
                .bind(user)
                .bind(plugin)
                .bind(enabled)
                .execute(&pool)
                .await
                .unwrap();
        }
        assert_eq!(carry_activation(&pool, "radio", "music").await.unwrap(), 2);
        let state = |user: &'static str| {
            let pool = pool.clone();
            async move {
                sqlx::query_scalar::<_, i64>(
                    "SELECT enabled FROM user_plugin_states WHERE user_id = ?1 AND plugin_name = 'music'",
                )
                .bind(user)
                .fetch_one(&pool)
                .await
                .unwrap()
            }
        };
        assert_eq!(state("ann").await, 1);
        assert_eq!(state("bob").await, 0, "an explicit off stays off");
        assert_eq!(state("cy").await, 0, "a choice already made for the successor wins");
    }

    #[test]
    fn a_version_that_needs_a_newer_server_is_not_offered_to_an_older_one() {
        assert!(host_satisfies(None, "0.3.0"));
        assert!(host_satisfies(Some(""), "0.3.0"));
        assert!(host_satisfies(Some("0.3.0"), "0.3.0"));
        assert!(host_satisfies(Some("0.3.0"), "0.3.1"));
        assert!(!host_satisfies(Some("0.3.1"), "0.3.0"));
        assert!(!host_satisfies(Some("0.10.0"), "0.9.0"));
        // An unreadable requirement is not met.
        assert!(!host_satisfies(Some("soon"), "0.3.0"));

        assert!(offer("x", "1.0.0", Some("0.3.0")).compatible_with("0.3.0"));
        assert!(!offer("x", "1.0.0", Some("0.4.0")).compatible_with("0.3.0"));
    }

    #[test]
    fn each_server_is_offered_the_newest_version_it_can_run() {
        let index = Index {
            format: 2,
            release: String::new(),
            plugins: vec![
                offer("image", "0.1.2", None),
                offer("word", "0.1.3", Some("0.3.0")),
                offer("image", "0.1.4", Some("0.4.0")),
                offer("image", "0.1.3", Some("0.3.0")),
                {
                    let mut other = offer("pdf", "9.0.0", None);
                    other.arch = "sparc".into();
                    other
                },
            ],
        };
        let offered = |host: &str| -> Vec<(String, String)> {
            index
                .offers_for(host)
                .into_iter()
                .map(|e| (e.name.clone(), e.version.clone()))
                .collect()
        };
        let pair = |n: &str, v: &str| (n.to_string(), v.to_string());
        // An old server keeps the last version made for it.
        assert_eq!(offered("0.2.9"), vec![pair("image", "0.1.2")]);
        assert_eq!(
            offered("0.3.0"),
            vec![pair("image", "0.1.3"), pair("word", "0.1.3")]
        );
        assert_eq!(
            offered("0.4.1"),
            vec![pair("image", "0.1.4"), pair("word", "0.1.3")]
        );
    }

    #[test]
    fn an_index_without_min_host_reads_as_before() {
        let index: Index = serde_json::from_str(
            r#"{"format":1,"release":"0.2.9","plugins":[{"name":"radio","version":"0.1.1",
                "arch":"amd64","protocol":{"min":1,"max":1},"url":"u","size":1,"sha256":"s"}]}"#,
        )
        .unwrap();
        assert_eq!(index.plugins[0].min_host, None);
    }

    #[test]
    fn versions_compare_as_semver() {
        assert!(newer("0.1.10", "0.1.9"));
        assert!(!newer("0.1.2", "0.1.2"));
        assert!(!newer("garbage", "0.1.0"));
    }
}
