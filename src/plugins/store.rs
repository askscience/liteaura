//! The Craft store — installs and updates the Craft App Suite's **web builds**
//! as `kind = "web"` plugins.
//!
//! Every app in the suite publishes a static web build as an asset of its
//! GitHub release (`<app>-web-<version>.zip`, next to the platform packages).
//! The store resolves each app's latest release, picks that asset, downloads
//! it, verifies it against the SHA-256 the release publishes, and installs it
//! through [`installer::install_web_app`]. The core then serves it at
//! `/plugins/<id>/` and the shell mounts it in a plugin window (see
//! `web/js/webAppSurface.js`).
//!
//! The catalog and the release/verification rules mirror ArtCraft Launcher
//! (<https://github.com/storytold/craft-launcher>, MIT OR Apache-2.0): its
//! `crates/core/src/catalog.rs` for the suite table and its `release.rs` for
//! picking an asset out of a release. We install the *web* asset and keep the
//! whole pipeline inside our own plugin system.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::Extension;
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use sha2::Digest;

use crate::api::AppState;
use crate::errors::AppError;
use crate::models::Traveler;
use crate::plugins::craft_discovery as discovery;
use crate::plugins::installer::log_event;

/// How long one app's release lookup stays fresh. GitHub's unauthenticated
/// API allows 60 requests per hour per address; thirteen apps at one hour are
/// far inside that, and a cached entry is served when a refresh fails.
const RELEASE_TTL: Duration = Duration::from_secs(3600);
/// A lookup that failed before it could reach GitHub (DNS, connect, timeout)
/// is retried soon: the live image may still be bringing its network up when
/// the shell first opens. Permanent answers (404, a release without a web
/// build) keep the full TTL.
const RELEASE_RETRY_TTL: Duration = Duration::from_secs(15);
/// A larger download is not a Craft web build (they are 10–16 MB today).
const MAX_DOWNLOAD_BYTES: u64 = 256 * 1024 * 1024;
/// The Linux package that carries an app's CLI. It holds the whole desktop
/// build too, so it is much larger than a web build (Vector Craft 0.26 is
/// about 270 MB).
const MAX_CLI_ARCHIVE_BYTES: u64 = 768 * 1024 * 1024;
/// The CLI inside the Linux package; a bound on what one archive entry may
/// unpack to.
const MAX_CLI_BYTES: u64 = 512 * 1024 * 1024;
/// The app icons are small PNGs; anything else is not one.
const MAX_ICON_BYTES: usize = 512 * 1024;
/// Release assets are only ever fetched from GitHub itself, whatever a
/// (compromised or malformed) API response claims.
const ALLOWED_DOWNLOAD_HOSTS: [&str; 3] = [
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];
/// Icons come from the app's own repository, unmodified.
const ICON_HOST: &str = "raw.githubusercontent.com";
/// The GitHub account every Craft app lives under.
const GITHUB_OWNER: &str = "storytold";

// ── The catalog ─────────────────────────────────────────────────────────────

/// One app in the Craft App Suite.
#[derive(Debug, Clone, Copy)]
pub struct CraftApp {
    /// Machine name: repository, release-asset stem and the plugin name the
    /// app is installed as.
    pub id: &'static str,
    /// Display name (product names stay as published, untranslated).
    pub name: &'static str,
    /// What it is for, in a few words.
    pub tagline: &'static str,
    /// Older release-asset stems (PdfCraft shipped as PrintCraft until 0.2.1).
    pub former_ids: &'static [&'static str],
    /// GitHub `owner/repo`, when it is not `storytold/<id>` (a community app).
    pub repo: Option<&'static str>,
    /// Who publishes it, as the store's byline shows it.
    pub publisher: &'static str,
    /// Maintained outside ArtCraft; the store labels it as such.
    pub community: bool,
    /// Brand colour (sRGB), for the store's icon tiles and banners — the
    /// colour getartcraft.com and the ArtCraft launcher give the app.
    pub color: [u8; 3],
    /// Its website, when it is not a page on getartcraft.com.
    pub site: Option<&'static str>,
    /// Found by the store at run time (`discovery`), not part of [`SUITE`].
    pub discovered: bool,
}

impl CraftApp {
    /// Asset stems this app's releases may use, current first.
    fn stems(&self) -> impl Iterator<Item = &'static str> + '_ {
        std::iter::once(self.id).chain(self.former_ids.iter().copied())
    }

    /// GitHub `owner/repo`.
    pub fn repo(&self) -> String {
        self.repo.map_or_else(|| format!("{GITHUB_OWNER}/{}", self.id), str::to_string)
    }

    /// The app's page: getartcraft.com for the suite, its own site (or its
    /// repository) otherwise.
    pub fn website(&self) -> String {
        match self.site {
            Some(site) => site.to_string(),
            None if self.discovered => format!("https://github.com/{}", self.repo()),
            None => format!("https://getartcraft.com/apps/{}", self.id),
        }
    }

    /// A built-in or a discovered app.
    pub fn by_id(id: &str) -> Option<&'static CraftApp> {
        SUITE
            .iter()
            .find(|app| app.id == id)
            .or_else(|| discovery::find(id))
    }

    /// Every app the store knows: the suite, then what it discovered.
    pub fn all() -> Vec<&'static CraftApp> {
        SUITE.iter().chain(discovery::all()).collect()
    }
}

const fn app(id: &'static str, name: &'static str, tagline: &'static str, color: [u8; 3]) -> CraftApp {
    CraftApp {
        id,
        name,
        tagline,
        former_ids: &[],
        repo: None,
        publisher: "ArtCraft",
        community: false,
        color,
        site: None,
        discovered: false,
    }
}

/// The suite, in display order (matches getartcraft.com and the ArtCraft
/// launcher's catalog), then the community apps. Apps published after this
/// list was written are found at run time (`discovery`).
pub const SUITE: [CraftApp; 17] = [
    app("photocraft", "PhotoCraft", "Image editing", [0x2f, 0x7b, 0xf5]),
    app("vectorcraft", "VectorCraft", "Vector illustration", [0xe8, 0x57, 0x3f]),
    app("filmcraft", "FilmCraft", "Video editing, color and sound", [0x8b, 0x5c, 0xf6]),
    app("lightcraft", "LightCraft", "Photo library and raw development", [0xf2, 0xa5, 0x16]),
    CraftApp {
        former_ids: &["printcraft"],
        ..app("pdfcraft", "PdfCraft", "Reading, organizing and protecting PDFs", [0xe8, 0x20, 0x4f])
    },
    app("effectcraft", "EffectCraft", "Motion graphics and visual effects", [0xe0, 0x36, 0x8f]),
    app("designcraft", "DesignCraft", "Page layout and publishing", [0x7b, 0xb5, 0x1c]),
    app("figcraft", "FigCraft", "Interface design and prototyping", [0x02, 0xda, 0x96]),
    app("wordcraft", "WordCraft", "Writing and document design", [0x3f, 0x5f, 0xe0]),
    app("soundcraft", "SoundCraft", "Recording, editing and mixing audio", [0x1f, 0xa5, 0xc9]),
    app("deckcraft", "DeckCraft", "Presentations and slide shows", [0xf0, 0x7a, 0x1e]),
    app("cadcraft", "CADCraft", "Computer-aided design and drafting", [0x3e, 0xa6, 0xe8]),
    app("gridcraft", "GridCraft", "Spreadsheets and data", [0x1f, 0x9d, 0x55]),
    app("texturecraft", "TextureCraft", "3D texture painting", [0xc2, 0x67, 0x2b]),
    CraftApp {
        site: Some("https://github.com/storytold/materialcraft"),
        ..app("materialcraft", "MaterialCraft", "Procedural material design", [0x17, 0x8a, 0x9c])
    },
    CraftApp {
        site: Some("https://github.com/storytold/craft-anything"),
        ..app(
            "craft-anything",
            "Craft Anything",
            "Find out how any software works, then craft your own",
            [0x4e, 0x7b, 0xfb],
        )
    },
    CraftApp {
        repo: Some("tangency-labs/solidcraft"),
        publisher: "Tangency Labs",
        community: true,
        site: Some("https://solidcraft.io"),
        ..app("solidcraft", "SolidCraft", "Parametric 3D CAD", [0x46, 0xa1, 0xfb])
    },
];

// ── Release resolution ──────────────────────────────────────────────────────

/// The subset of GitHub's release JSON the store reads.
#[derive(Debug, Deserialize)]
struct GitHubRelease {
    #[serde(default)]
    tag_name: String,
    #[serde(default)]
    assets: Vec<GitHubAsset>,
}

#[derive(Debug, Clone, Deserialize)]
struct GitHubAsset {
    name: String,
    #[serde(default)]
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    /// `sha256:<hex>`, published by GitHub for release assets.
    #[serde(default)]
    digest: Option<String>,
}

/// One resolved app release: the web build and what we know about it.
#[derive(Debug, Clone)]
pub struct Release {
    pub version: semver::Version,
    pub asset_name: String,
    pub asset_url: String,
    pub asset_size: u64,
    /// The release's own SHA-256 for this asset, when it publishes one.
    pub sha256: Option<String>,
    /// The Linux package that carries the app's command-line tool, which is
    /// also its MCP server. `None` when this release has no build for our
    /// architecture.
    pub cli: Option<CliAsset>,
}

/// One asset we may download (`<app>-cli` comes out of the Linux tarball).
#[derive(Debug, Clone, PartialEq)]
pub struct CliAsset {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: Option<String>,
}

/// What installing an app's AI control comes to. The app's install/update path
/// and the updater both go through this one rule, so "with AI control" and
/// "without" never disagree — for any app in the suite, including one installed
/// after this was written.
#[derive(Debug, PartialEq)]
enum CliPlan {
    /// The user turned AI control off for this app (`disabled` marker).
    OptedOut,
    /// The CLI on disk already comes from this release.
    Current,
    /// Install/update this asset.
    Install(CliAsset),
    /// The release publishes no CLI for this platform.
    Unavailable,
}

fn cli_plan(plugins_dir: &Path, app: &CraftApp, release: &Release) -> CliPlan {
    if !crate::plugins::craft_mcp::ai_control_allowed(plugins_dir, app.id) {
        CliPlan::OptedOut
    } else if crate::plugins::craft_mcp::ai_control_current(
        plugins_dir,
        app.id,
        &release.version.to_string(),
    ) {
        CliPlan::Current
    } else if let Some(asset) = release.cli.clone() {
        CliPlan::Install(asset)
    } else {
        CliPlan::Unavailable
    }
}

/// The architecture suffix the Craft releases use, when we can run it.
fn linux_arch() -> Option<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => Some("x86_64"),
        "aarch64" => Some("aarch64"),
        "riscv64" => Some("riscv64"),
        _ => None,
    }
}

/// The version a release tag carries (`v0.10.0` → `0.10.0`).
fn version_from_tag(tag: &str) -> Option<semver::Version> {
    semver::Version::parse(tag.trim().trim_start_matches('v')).ok()
}

/// The web build inside a release: `<stem>-web-<version>.zip`, where `stem` is
/// the app's current or former asset stem.
fn web_asset<'a>(app: &CraftApp, release: &'a GitHubRelease) -> Option<&'a GitHubAsset> {
    release.assets.iter().find(|asset| {
        asset.name.ends_with(".zip")
            && app.stems().any(|stem| {
                asset
                    .name
                    .strip_prefix(stem)
                    .is_some_and(|rest| rest.starts_with("-web-"))
            })
    })
}

/// The SHA-256 a release publishes for one asset (`sha256:<hex>`).
fn asset_sha256(asset: &GitHubAsset) -> Option<String> {
    let digest = asset.digest.as_deref()?.trim();
    let hex = digest.strip_prefix("sha256:").unwrap_or(digest).trim();
    let hex = hex.to_ascii_lowercase();
    (hex.len() == 64 && hex.chars().all(|c| c.is_ascii_hexdigit())).then_some(hex)
}

/// The Linux package that ships the app's command-line tool (its MCP server):
/// `<stem>-<version>-linux-<arch>.tar.gz`.
fn cli_asset(app: &CraftApp, release: &GitHubRelease) -> Option<CliAsset> {
    let arch = linux_arch()?;
    let suffix = format!("-linux-{arch}.tar.gz");
    release.assets.iter().find_map(|asset| {
        let rest = asset.name.strip_suffix(&suffix)?;
        app.stems()
            .find(|stem| rest.strip_prefix(stem).is_some_and(|mid| mid.starts_with('-')))
            .map(|_| CliAsset {
                name: asset.name.clone(),
                url: asset.browser_download_url.clone(),
                size: asset.size,
                sha256: asset_sha256(asset),
            })
    })
}

/// A release is only usable when it carries a web build we can name a version
/// for.
fn release_from_github(app: &CraftApp, release: &GitHubRelease) -> Result<Release, String> {
    let version = version_from_tag(&release.tag_name)
        .ok_or_else(|| format!("release tag '{}' is not a version", release.tag_name))?;
    let asset = web_asset(app, release)
        .ok_or_else(|| format!("release v{version} has no {}-web-*.zip asset", app.id))?;
    Ok(Release {
        version,
        asset_name: asset.name.clone(),
        asset_url: asset.browser_download_url.clone(),
        asset_size: asset.size,
        sha256: asset_sha256(asset),
        cli: cli_asset(app, release),
    })
}

/// Whether a URL may be downloaded from: GitHub and its asset CDN only.
fn download_host_allowed(url: &str) -> bool {
    let Some(rest) = url.split_once("://").map(|(_, rest)| rest) else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    // Strip userinfo and port: only the host itself is checked.
    let host = authority.rsplit('@').next().unwrap_or(authority);
    let host = host.split(':').next().unwrap_or(host).to_ascii_lowercase();
    ALLOWED_DOWNLOAD_HOSTS.contains(&host.as_str())
}

// ── Install status ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallState {
    Idle,
    Downloading,
    Installing,
    Failed,
}

#[derive(Debug, Clone)]
struct AppStatus {
    state: InstallState,
    /// Download progress, 0–100.
    progress: u8,
    error: Option<String>,
}

impl Default for AppStatus {
    fn default() -> Self {
        Self { state: InstallState::Idle, progress: 0, error: None }
    }
}

#[derive(Clone)]
struct CachedRelease {
    /// The latest release, or why the last lookup failed (kept so a transient
    /// failure still answers with the previous data when there is any).
    release: Result<Release, String>,
    fetched: Instant,
    etag: Option<String>,
}

impl CachedRelease {
    /// Whether this answer may still be served without another lookup. A
    /// connectivity failure is not a real answer: retry it quickly so the
    /// catalog recovers on its own when the network comes up.
    fn fresh(&self) -> bool {
        let ttl = match &self.release {
            Err(error) if transient_lookup_error(error) => RELEASE_RETRY_TTL,
            _ => RELEASE_TTL,
        };
        self.fetched.elapsed() < ttl
    }
}

/// Failures that are about reaching GitHub, not about the answer it gave.
/// These are worth retrying without waiting for the normal release TTL.
fn transient_lookup_error(error: &str) -> bool {
    let error = error.to_ascii_lowercase();
    if error.contains("error sending request")
        || error.contains("dns error")
        || error.contains("failed to lookup address")
        || error.contains("connection refused")
        || error.contains("connection reset")
        || error.contains("network is unreachable")
        || error.contains("no route to host")
        || error.contains("temporary failure")
        || error.contains("operation timed out")
        || error.contains("timed out")
    {
        return true;
    }
    // GitHub uses 403 for its unauthenticated rate limit; 429 and 5xx are
    // equally temporary for a catalog read.
    error
        .strip_prefix("github answered ")
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|status| status.parse::<u16>().ok())
        .is_some_and(|status| status == 403 || status == 429 || status >= 500)
}

// ── The store ───────────────────────────────────────────────────────────────

/// Shared Craft-store state: the release cache, per-app install status and the
/// HTTP client. Created once at startup and kept in `AppState`.
#[derive(Clone)]
pub struct Store {
    inner: Arc<StoreInner>,
}

struct StoreInner {
    client: reqwest::Client,
    /// Downloads (a web build, or the Linux package that carries the CLI) are
    /// tens of megabytes: they get their own, much longer request timeout.
    download_client: reqwest::Client,
    releases: parking_lot::Mutex<HashMap<String, CachedRelease>>,
    status: parking_lot::Mutex<HashMap<String, AppStatus>>,
    /// True while a background catalog refresh runs (deduplicates requests).
    refreshing: AtomicBool,
    /// When the last catalog pass lost its connection to GitHub. Snapshot-driven
    /// refreshes wait until then: a live image booting without a network must
    /// not ask for all thirteen apps on every UI poll.
    retry_after: parking_lot::Mutex<Option<Instant>>,
    /// Where discovery remembers what it found (`.craft-store.json` in the
    /// plugins directory); `None` keeps it in memory only (tests).
    discovery_path: Option<PathBuf>,
    discovery: parking_lot::Mutex<discovery::Saved>,
    /// App icons for the store's cards, fetched once per process (`None`:
    /// the app publishes none we could read).
    icons: parking_lot::Mutex<HashMap<String, Option<Vec<u8>>>>,
}

impl Default for Store {
    fn default() -> Self {
        Self::new()
    }
}

impl Store {
    /// The store, remembering discovered apps in `plugins_dir`. What earlier
    /// runs discovered joins the catalog right away.
    pub fn in_plugins_dir(plugins_dir: PathBuf) -> Self {
        let path = plugins_dir.join(".craft-store.json");
        let saved = discovery::Saved::load(&path);
        for found in &saved.apps {
            discovery::register(found);
        }
        let mut store = Self::new();
        if let Some(inner) = Arc::get_mut(&mut store.inner) {
            inner.discovery_path = Some(path);
            *inner.discovery.get_mut() = saved;
        }
        store
    }

    pub fn new() -> Self {
        let build = |timeout: Duration| {
            reqwest::Client::builder()
                .user_agent(concat!("Shiny/", env!("CARGO_PKG_VERSION"), " (Craft store)"))
                .timeout(timeout)
                .build()
                .unwrap_or_else(|_| reqwest::Client::new())
        };
        Self {
            inner: Arc::new(StoreInner {
                client: build(Duration::from_secs(30)),
                download_client: build(Duration::from_secs(600)),
                releases: parking_lot::Mutex::new(HashMap::new()),
                status: parking_lot::Mutex::new(HashMap::new()),
                refreshing: AtomicBool::new(false),
                retry_after: parking_lot::Mutex::new(None),
                discovery_path: None,
                discovery: parking_lot::Mutex::new(discovery::Saved::default()),
                icons: parking_lot::Mutex::new(HashMap::new()),
            }),
        }
    }

    /// The catalog with each app's installed/latest version and install state.
    /// Non-blocking: entries come from the release cache, and a background
    /// refresh is scheduled for whatever is missing or stale (the UI polls).
    pub fn snapshot(&self, state: &AppState) -> serde_json::Value {
        let installed: HashMap<String, String> = state
            .plugins
            .list()
            .into_iter()
            .map(|manifest| (manifest.name, manifest.version.to_string()))
            .collect();
        // A transient lookup error is the catalog saying "not yet": the shell
        // waits and retries instead of presenting GitHub's error. Apps that
        // never got an answer (the pass stopped at the first failure) inherit
        // the same state.
        let waiting_for_network = self
            .inner
            .releases
            .lock()
            .values()
            .any(|entry| match &entry.release {
                Err(error) => transient_lookup_error(error),
                Ok(_) => false,
            });
        let mut stale = false;
        let apps: Vec<serde_json::Value> = CraftApp::all()
            .into_iter()
            .map(|app| {
                let cached = self.inner.releases.lock().get(app.id).cloned();
                let fresh = cached.as_ref().is_some_and(CachedRelease::fresh);
                if !fresh {
                    stale = true;
                }
                let app_waiting_for_network = match cached.as_ref().map(|entry| &entry.release) {
                    Some(Err(error)) => transient_lookup_error(error),
                    Some(Ok(_)) => false,
                    None => waiting_for_network,
                };
                let status = self
                    .inner
                    .status
                    .lock()
                    .get(app.id)
                    .cloned()
                    .unwrap_or_default();
                let installed_version = installed.get(app.id).cloned();
                let (latest, latest_error) = match cached.as_ref().map(|entry| &entry.release) {
                    Some(Ok(release)) => (Some(release.version.to_string()), None),
                    Some(Err(error)) => (None, Some(error.clone())),
                    None => (None, None),
                };
                let update_available = match (&installed_version, &latest) {
                    (Some(installed), Some(latest)) => {
                        semver::Version::parse(installed)
                            .ok()
                            .zip(semver::Version::parse(latest).ok())
                            .is_some_and(|(installed, latest)| latest > installed)
                    }
                    _ => false,
                };
                let asset_size = cached
                    .as_ref()
                    .and_then(|entry| entry.release.as_ref().ok())
                    .map(|release| release.asset_size)
                    .unwrap_or(0);
                // AI control: the app's CLI (60–124 MB) is installed together
                // with the app, and its tools exist while the app's window is
                // open — focus mode narrows them to the focused apps (see
                // `craft_mcp`). `mcp_enabled` is the user's decision (on unless
                // they turned it off for this app); `mcp_pending` is an install
                // that is not complete yet, which the updater finishes.
                let plugins_dir = std::path::Path::new(&state.config.plugins_dir);
                let mcp_enabled = crate::plugins::craft_mcp::ai_control_allowed(plugins_dir, app.id);
                let mcp_installed =
                    crate::plugins::craft_mcp::cli_path(plugins_dir, app.id).is_file();
                let mcp_available = cached
                    .as_ref()
                    .and_then(|entry| entry.release.as_ref().ok())
                    .and_then(|release| release.cli.as_ref())
                    .is_some();
                let mcp_pending = match (&installed_version, &latest) {
                    // An install is complete when the app and its AI control are
                    // both at the release: a missing CLI, or one left behind by
                    // an earlier release, is work the updater finishes.
                    (Some(_), Some(latest)) => {
                        mcp_available
                            && crate::plugins::craft_mcp::ai_control_allowed(plugins_dir, app.id)
                            && !crate::plugins::craft_mcp::ai_control_current(
                                plugins_dir, app.id, latest,
                            )
                            // A CLI that already failed for this release is
                            // not retried every 30 minutes: each attempt
                            // re-installs the app and notifies.
                            && !crate::plugins::craft_mcp::ai_control_failed(
                                plugins_dir, app.id, latest,
                            )
                    }
                    _ => false,
                };
                let mcp_size = cached
                    .as_ref()
                    .and_then(|entry| entry.release.as_ref().ok())
                    .and_then(|release| release.cli.as_ref())
                    .map(|cli| cli.size)
                    .unwrap_or(0);
                let mcp_version = std::fs::read_to_string(
                    crate::plugins::craft_mcp::version_path(plugins_dir, app.id),
                )
                .ok()
                .map(|version| version.trim().to_string())
                .filter(|version| !version.is_empty());
                json!({
                    "id": app.id,
                    "name": app.name,
                    "tagline": app.tagline,
                    "website": app.website(),
                    "repo": format!("https://github.com/{}", app.repo()),
                    "publisher": app.publisher,
                    "community": app.community,
                    "discovered": app.discovered,
                    "color": format!("#{:02x}{:02x}{:02x}", app.color[0], app.color[1], app.color[2]),
                    "installed_version": installed_version,
                    "latest_version": latest,
                    "asset_size": asset_size,
                    "update_available": update_available,
                    "state": status.state,
                    "progress": status.progress,
                    "error": status.error.or(latest_error),
                    "waiting_for_network": app_waiting_for_network,
                    "mcp_available": mcp_available,
                    "mcp_installed": mcp_installed,
                    "mcp_enabled": mcp_enabled,
                    "mcp_pending": mcp_pending,
                    "mcp_version": mcp_version,
                    "mcp_size": mcp_size,
                })
            })
            .collect();
        if stale {
            self.spawn_refresh(false);
        }
        json!({
            "refreshing": self.inner.refreshing.load(Ordering::SeqCst),
            "waiting_for_network": waiting_for_network,
            "apps": apps,
        })
    }

    /// Schedule a catalog refresh. `force` ignores the cache TTL; either way a
    /// refresh already in flight wins and this call returns immediately. A
    /// recent connectivity failure also wins: wait for the retry window rather
    /// than asking GitHub again on every snapshot.
    pub fn spawn_refresh(self: &Store, force: bool) {
        if !force
            && self
                .inner
                .retry_after
                .lock()
                .is_some_and(|until| until > Instant::now())
        {
            return;
        }
        if self.inner.refreshing.swap(true, Ordering::SeqCst) {
            return;
        }
        let store = self.clone();
        tokio::spawn(async move {
            store.refresh_all(force).await;
            store.inner.refreshing.store(false, Ordering::SeqCst);
        });
    }

    /// Look each app's latest release up, keeping the previous entry when a
    /// lookup fails (GitHub rate-limits unauthenticated callers, and being
    /// offline must not empty the store). A connectivity failure ends the pass:
    /// the remaining apps are just as unreachable, and the shell shows them as
    /// waiting until the next retry.
    async fn refresh_all(&self, force: bool) {
        if !force
            && self
                .inner
                .retry_after
                .lock()
                .is_some_and(|until| until > Instant::now())
        {
            return;
        }
        self.discover(force).await;
        for app in CraftApp::all() {
            let cached = self.inner.releases.lock().get(app.id).cloned();
            if !force {
                if let Some(entry) = &cached {
                    if entry.fresh() {
                        continue;
                    }
                }
            }
            let etag = cached.as_ref().and_then(|entry| entry.etag.clone());
            let previous = cached.map(|entry| entry.release);
            let mut stop = false;
            let (release, etag) = match self.fetch_latest(app, etag.as_deref()).await {
                Ok(Latest::Fetched { release, etag }) => {
                    *self.inner.retry_after.lock() = None;
                    (release, etag)
                }
                // 304: nothing changed, so the previous answer stands. It also
                // proves the connection is back.
                Ok(Latest::Unchanged) => {
                    *self.inner.retry_after.lock() = None;
                    match previous {
                        Some(release) => (release, etag),
                        None => (Err("the release list did not change".into()), etag),
                    }
                }
                // Offline, or rate-limited: the last good answer — or the last
                // error, which the UI shows as "waiting" — beats an empty
                // store. A real answer (404, no web build) is tried normally.
                Err(error) => {
                    if transient_lookup_error(&error) {
                        *self.inner.retry_after.lock() =
                            Some(Instant::now() + RELEASE_RETRY_TTL);
                        stop = true;
                    } else {
                        *self.inner.retry_after.lock() = None;
                    }
                    match previous {
                        Some(cached) => {
                            tracing::warn!(
                                "Craft store: keeping the cached release for {}: {error}",
                                app.id
                            );
                            (cached, etag)
                        }
                        None => (Err(error), etag),
                    }
                }
            };
            self.inner.releases.lock().insert(
                app.id.to_string(),
                CachedRelease { release, fetched: Instant::now(), etag },
            );
            if stop {
                break;
            }
        }
    }

    /// Look for Craft apps the catalog does not know yet (see
    /// `craft_discovery`): once a day, or on a forced refresh. Best effort —
    /// offline, rate-limited or malformed sources simply find nothing.
    async fn discover(&self, force: bool) {
        let now = chrono::Utc::now().timestamp();
        if !force && !self.inner.discovery.lock().due(now) {
            return;
        }
        let mut reached = false;
        let mut found: Vec<discovery::Found> = Vec::new();

        // The ArtCraft release feed: apps with their latest release, in one call.
        if let Ok(response) = self.inner.client.get(discovery::FEED_URL).send().await {
            if response.status().is_success() {
                if let Ok(feed) = response.json::<serde_json::Value>().await {
                    reached = true;
                    found.extend(discovery::from_feed(&feed));
                }
            }
        }

        // The account's repositories: probe the new ones for a web build.
        let repos_url = format!(
            "https://api.github.com/users/{}/repos?per_page=100&sort=pushed",
            discovery::OWNER
        );
        let repos = match self
            .inner
            .client
            .get(&repos_url)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
        {
            Ok(response) if response.status().is_success() => {
                response.json::<serde_json::Value>().await.ok()
            }
            _ => None,
        };
        if let Some(repos) = repos {
            reached = true;
            let candidates: Vec<_> = discovery::candidates(&repos)
                .into_iter()
                .filter(|c| !found.iter().any(|f| f.id == c.id))
                .filter(|c| !self.inner.discovery.lock().recently_rejected(&c.id, now))
                .take(discovery::PROBES_PER_PASS)
                .collect();
            for candidate in candidates {
                let url = format!("https://api.github.com/repos/{}/releases/latest", candidate.repo);
                let response = self
                    .inner
                    .client
                    .get(&url)
                    .header("Accept", "application/vnd.github+json")
                    .send()
                    .await;
                let release = match response {
                    Ok(response) if response.status().is_success() => {
                        response.json::<GitHubRelease>().await.ok()
                    }
                    // No release at all: a real answer.
                    Ok(response) if response.status() == reqwest::StatusCode::NOT_FOUND => None,
                    // Rate-limited or offline: try this one on a later pass.
                    _ => break,
                };
                let web = release.as_ref().is_some_and(|release| {
                    discovery::has_web_build(&candidate.id, release.assets.iter().map(|a| a.name.as_str()))
                });
                if web {
                    let (name, tagline) = discovery::describe(&candidate.id, &candidate.description);
                    found.push(discovery::Found {
                        color: discovery::color_for(&candidate.id),
                        id: candidate.id,
                        name,
                        tagline,
                        repo: candidate.repo,
                        publisher: "ArtCraft".into(),
                        community: false,
                    });
                } else {
                    self.inner.discovery.lock().rejected.insert(candidate.id, now);
                }
            }
        }

        let mut saved = self.inner.discovery.lock();
        for app in found {
            if discovery::register(&app) {
                tracing::info!("Craft store: discovered {} ({})", app.name, app.repo);
                saved.apps.push(app);
            }
        }
        if reached {
            saved.checked_at = now;
        }
        if let Some(path) = &self.inner.discovery_path {
            saved.save(path);
        }
    }

    /// The store card's icon for `id` (PNG), fetched once per process.
    pub async fn icon(&self, id: &str) -> Option<Vec<u8>> {
        let app = CraftApp::by_id(id)?;
        if let Some(cached) = self.inner.icons.lock().get(app.id) {
            return cached.clone();
        }
        let icon = self.fetch_icon(app).await;
        self.inner.icons.lock().insert(app.id.to_string(), icon.clone());
        icon
    }

    /// The latest release of one app, fetching it when no fresh entry exists.
    async fn release_for(&self, app: &CraftApp) -> Result<Release, AppError> {
        {
            let releases = self.inner.releases.lock();
            if let Some(entry) = releases.get(app.id) {
                if entry.fresh() {
                    return entry
                        .release
                        .clone()
                        .map_err(|error| AppError::Internal(format!("{} has no usable release: {error}", app.name)));
                }
            }
        }
        let etag = self
            .inner
            .releases
            .lock()
            .get(app.id)
            .and_then(|entry| entry.etag.clone());
        match self.fetch_latest(app, etag.as_deref()).await {
            Ok(Latest::Fetched { release, etag }) => {
                *self.inner.retry_after.lock() = None;
                self.inner.releases.lock().insert(
                    app.id.to_string(),
                    CachedRelease { release: release.clone(), fetched: Instant::now(), etag },
                );
                release.map_err(|error| AppError::Internal(format!("{} has no usable release: {error}", app.name)))
            }
            Ok(Latest::Unchanged) => {
                *self.inner.retry_after.lock() = None;
                self.inner
                    .releases
                    .lock()
                    .get(app.id)
                    .and_then(|entry| entry.release.clone().ok())
                    .ok_or_else(|| AppError::Internal(format!("{}: release lookup did not return data", app.name)))
            }
            // Offline, or GitHub rate-limited: a stale entry is still a real
            // release, and installing a known version is better than refusing.
            // Without one, cache the failure too, so the catalog can show it as
            // waiting instead of looking like it was never checked.
            Err(error) => {
                if transient_lookup_error(&error) {
                    *self.inner.retry_after.lock() = Some(Instant::now() + RELEASE_RETRY_TTL);
                } else {
                    *self.inner.retry_after.lock() = None;
                }
                let cached = self
                    .inner
                    .releases
                    .lock()
                    .get(app.id)
                    .map(|entry| entry.release.clone());
                match cached {
                    Some(Ok(release)) => {
                        tracing::warn!("Craft store: using the cached release for {}: {error}", app.id);
                        Ok(release)
                    }
                    _ => {
                        self.inner.releases.lock().insert(
                            app.id.to_string(),
                            CachedRelease {
                                release: Err(error.clone()),
                                fetched: Instant::now(),
                                etag,
                            },
                        );
                        Err(AppError::Internal(format!("could not check {}: {error}", app.name)))
                    }
                }
            }
        }
    }

    async fn fetch_latest(&self, app: &CraftApp, etag: Option<&str>) -> Result<Latest, String> {
        let url = format!("https://api.github.com/repos/{}/releases/latest", app.repo());
        let mut request = self
            .inner
            .client
            .get(&url)
            .header("Accept", "application/vnd.github+json");
        if let Some(etag) = etag {
            request = request.header("If-None-Match", etag);
        }
        let response = request.send().await.map_err(|error| error.to_string())?;
        if response.status() == reqwest::StatusCode::NOT_MODIFIED {
            return Ok(Latest::Unchanged);
        }
        if !response.status().is_success() {
            return Err(format!("GitHub answered {} for {}", response.status(), url));
        }
        let etag = response
            .headers()
            .get("etag")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let body = response.json::<GitHubRelease>().await.map_err(|error| error.to_string())?;
        Ok(Latest::Fetched { release: release_from_github(app, &body), etag })
    }

    /// Start installing (or updating) one app and return immediately. The
    /// download and the install run in the background; the UI follows the
    /// store snapshot, and every step is appended to the plugin install log.
    pub async fn start_install(&self, state: &AppState, id: &str) -> Result<(), AppError> {
        let app = CraftApp::by_id(id)
            .ok_or_else(|| AppError::BadRequest(format!("unknown Craft app '{id}'")))?;
        let busy = {
            let status = self.inner.status.lock();
            matches!(
                status.get(app.id).map(|entry| entry.state),
                Some(InstallState::Downloading) | Some(InstallState::Installing)
            )
        };
        if busy {
            return Err(AppError::BadRequest(format!("{} is already being installed", app.name)));
        }
        // Resolve the release now so an unknown app fails the request instead
        // of a background task.
        let release = self.release_for(app).await?;
        self.set_status(app.id, InstallState::Downloading, 0, None);
        let store = self.clone();
        let state = state.clone();
        tokio::spawn(async move {
            if let Err(error) = store.install_release(&state, app, &release).await {
                let plugins_dir = PathBuf::from(&state.config.plugins_dir);
                crate::plugins::installer::log_event(
                    &plugins_dir,
                    &format!("craft-install-failed app={} version={} {error}", app.id, release.version),
                );
                store.set_status(app.id, InstallState::Failed, 0, Some(error.to_string()));
            }
        });
        Ok(())
    }

    async fn install_release(
        &self,
        state: &AppState,
        app: &'static CraftApp,
        release: &Release,
    ) -> Result<(), AppError> {
        let plugins_dir = PathBuf::from(&state.config.plugins_dir);
        crate::plugins::installer::log_event(
            &plugins_dir,
            &format!(
                "craft-download-begin app={} version={} asset={} bytes={}",
                app.id, release.version, release.asset_name, release.asset_size
            ),
        );
        let (bytes, verified) = self
            .download_asset(
                app.id,
                &release.asset_name,
                &release.asset_url,
                release.asset_size,
                release.sha256.as_deref(),
                MAX_DOWNLOAD_BYTES,
            )
            .await?;
        if verified {
            log_event(
                &plugins_dir,
                &format!(
                    "craft-verify-ok app={} sha256={}",
                    app.id,
                    release.sha256.as_deref().unwrap_or_default()
                ),
            );
        } else {
            // The release carries no digest for this asset: install it, but say
            // so — the log is the audit trail.
            log_event(
                &plugins_dir,
                &format!("craft-verify-skipped app={}: the release publishes no digest", app.id),
            );
        }
        self.set_status(app.id, InstallState::Installing, 100, None);
        let icon = self.fetch_icon(app).await;
        let manager = state.plugins.clone();
        let base_ctx = state.plugin_ctx();
        let installed = crate::plugins::installer::install_web_app(
            bytes,
            manifest_toml(app, release),
            icon,
            &plugins_dir,
            &manager,
            base_ctx,
        )
        .await?;
        if let Some(rebuild) = &state.router_rebuild {
            rebuild();
        }
        crate::plugins::installer::log_event(
            &plugins_dir,
            &format!("craft-install-ok app={} plugin={installed} version={}", app.id, release.version),
        );

        // AI control is part of the app, not a second download the user has to
        // remember: the same release's `<app>-cli` is installed alongside the
        // web build — on a first install, and on every update that brings a new
        // one, so the pair never drifts apart. Unless they turned it off for
        // this app. A CLI failure leaves the app installed (its card then says
        // AI control is off) and is never allowed to fail the app install.
        match cli_plan(&plugins_dir, app, release) {
            CliPlan::OptedOut => crate::plugins::installer::log_event(
                &plugins_dir,
                &format!("craft-mcp-opted-out app={}", app.id),
            ),
            // In step already: an app update that does not change the CLI buys
            // nothing by downloading it again.
            CliPlan::Current => {}
            // No Linux CLI in this release (or not for this platform): say so
            // once, in the log, rather than at every turn.
            CliPlan::Unavailable => crate::plugins::installer::log_event(
                &plugins_dir,
                &format!("craft-mcp-unavailable app={} version={}", app.id, release.version),
            ),
            CliPlan::Install(asset) => {
                if let Err(error) = self.install_cli(state, app, release, &asset).await {
                    tracing::warn!("Craft MCP for {} was not installed: {error}", app.id);
                    crate::plugins::craft_mcp::mark_ai_control_failed(
                        &plugins_dir,
                        app.id,
                        Some(&release.version.to_string()),
                    );
                    crate::plugins::installer::log_event(
                        &plugins_dir,
                        &format!("craft-mcp-failed app={} {error}", app.id),
                    );
                }
            }
        }

        self.inner.status.lock().remove(app.id);
        Ok(())
    }

    /// Start downloading an app's command-line tool (its MCP server) so the AI
    /// can drive that app while its window is focused. Returns immediately;
    /// progress and failures land in the store snapshot and the install log.
    pub async fn start_mcp_install(&self, state: &AppState, id: &str) -> Result<(), AppError> {
        let app = CraftApp::by_id(id)
            .ok_or_else(|| AppError::BadRequest(format!("unknown Craft app '{id}'")))?;
        if self.is_busy(app.id) {
            return Err(AppError::BadRequest(format!("{} is busy", app.name)));
        }
        let release = self.release_for(app).await?;
        // Already at this release (the app's install brought it): a 60–124 MB
        // download would buy nothing.
        if crate::plugins::craft_mcp::ai_control_current(
            Path::new(&state.config.plugins_dir),
            app.id,
            &release.version.to_string(),
        ) {
            return Ok(());
        }
        let asset = release.cli.clone().ok_or_else(|| {
            AppError::BadRequest(format!(
                "{} does not publish a Linux command-line tool for this machine in v{}",
                app.name, release.version
            ))
        })?;
        self.set_status(app.id, InstallState::Downloading, 0, None);
        let store = self.clone();
        let state = state.clone();
        tokio::spawn(async move {
            if let Err(error) = store.install_cli(&state, app, &release, &asset).await {
                let plugins_dir = PathBuf::from(&state.config.plugins_dir);
                crate::plugins::craft_mcp::mark_ai_control_failed(
                    &plugins_dir,
                    app.id,
                    Some(&release.version.to_string()),
                );
                crate::plugins::installer::log_event(
                    &plugins_dir,
                    &format!("craft-mcp-failed app={} {error}", app.id),
                );
                store.set_status(app.id, InstallState::Failed, 0, Some(error.to_string()));
            }
        });
        Ok(())
    }

    /// Download the Linux package, pull `<app>-cli` out of it and install it as
    /// `PLUGINS_DIR/.craft-mcp/<id>/bin/<id>-cli` (mode 0755).
    async fn install_cli(
        &self,
        state: &AppState,
        app: &'static CraftApp,
        release: &Release,
        asset: &CliAsset,
    ) -> Result<(), AppError> {
        let plugins_dir = PathBuf::from(&state.config.plugins_dir);
        crate::plugins::installer::log_event(
            &plugins_dir,
            &format!(
                "craft-mcp-begin app={} version={} asset={} bytes={}",
                app.id, release.version, asset.name, asset.size
            ),
        );
        let (bytes, verified) = self
            .download_asset(
                app.id,
                &asset.name,
                &asset.url,
                asset.size,
                asset.sha256.as_deref(),
                MAX_CLI_ARCHIVE_BYTES,
            )
            .await?;
        crate::plugins::installer::log_event(
            &plugins_dir,
            &format!(
                "craft-mcp-verify-{} app={}",
                if verified { "ok" } else { "skipped" },
                app.id
            ),
        );
        self.set_status(app.id, InstallState::Installing, 100, None);
        let binary = extract_cli(&bytes, app.id)?;
        let target = crate::plugins::craft_mcp::cli_path(&plugins_dir, app.id);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&target, &binary)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut permissions = std::fs::metadata(&target)?.permissions();
            permissions.set_mode(0o755);
            std::fs::set_permissions(&target, permissions)?;
        }
        let version_file = crate::plugins::craft_mcp::version_path(&plugins_dir, app.id);
        std::fs::write(&version_file, release.version.to_string())?;
        crate::plugins::craft_mcp::mark_ai_control_failed(&plugins_dir, app.id, None);
        // The install succeeded, so any earlier "AI control off" stands resolved:
        // updates from here on keep the CLI in step.
        let _ = std::fs::remove_file(crate::plugins::craft_mcp::opt_out_path(&plugins_dir, app.id));
        crate::plugins::installer::log_event(
            &plugins_dir,
            &format!(
                "craft-mcp-ok app={} version={} bytes={}",
                app.id,
                release.version,
                binary.len()
            ),
        );
        self.inner.status.lock().remove(app.id);
        Ok(())
    }

    /// The AI-control switch's one job: record the user's decision, and act on
    /// it now when there is something to act on. On an app that is not installed
    /// yet only the decision is stored — its own install carries the CLI, so
    /// there is nothing to download here.
    pub async fn set_ai_control(
        &self,
        state: &AppState,
        id: &str,
        enable: bool,
    ) -> Result<(), AppError> {
        let app = CraftApp::by_id(id)
            .ok_or_else(|| AppError::BadRequest(format!("unknown Craft app '{id}'")))?;
        if !enable {
            return self.remove_mcp(state, id);
        }
        // Clear the refusal first, so an install that arrives meanwhile keeps
        // the CLI.
        let marker = crate::plugins::craft_mcp::opt_out_path(
            Path::new(&state.config.plugins_dir),
            app.id,
        );
        if marker.is_file() {
            std::fs::remove_file(&marker)?;
        }
        let installed = state
            .plugins
            .list()
            .iter()
            .any(|manifest| manifest.name == app.id);
        if installed {
            self.start_mcp_install(state, id).await?;
        }
        Ok(())
    }

    /// Remove an app's AI-control bundle ("AI control" off) and remember the
    /// choice: the app keeps updating in the background, and an update must not
    /// silently put the 60–124 MB CLI back.
    pub fn remove_mcp(&self, state: &AppState, id: &str) -> Result<(), AppError> {
        let app = CraftApp::by_id(id)
            .ok_or_else(|| AppError::BadRequest(format!("unknown Craft app '{id}'")))?;
        let plugins_dir = PathBuf::from(&state.config.plugins_dir);
        let dir = plugins_dir.join(".craft-mcp").join(app.id);
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|error| {
                AppError::Internal(format!("could not remove {} AI control: {error}", app.name))
            })?;
        }
        let marker = crate::plugins::craft_mcp::opt_out_path(&plugins_dir, app.id);
        if let Some(parent) = marker.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&marker, "1").map_err(|error| {
            AppError::Internal(format!("could not record {} AI control off: {error}", app.name))
        })?;
        crate::plugins::installer::log_event(
            &plugins_dir,
            &format!("craft-mcp-removed app={}", app.id),
        );
        Ok(())
    }

    fn is_busy(&self, id: &str) -> bool {
        matches!(
            self.inner.status.lock().get(id).map(|entry| entry.state),
            Some(InstallState::Downloading) | Some(InstallState::Installing)
        )
    }

    /// Stream one asset into memory, reporting progress as it goes, and verify
    /// it against the release's digest when one is published. The boolean says
    /// whether a digest was checked.
    async fn download_asset(
        &self,
        app_id: &str,
        asset_name: &str,
        url: &str,
        size: u64,
        sha256: Option<&str>,
        limit: u64,
    ) -> Result<(Vec<u8>, bool), AppError> {
        if !download_host_allowed(url) {
            return Err(AppError::BadRequest(format!(
                "refusing to download {url} from a host that is not GitHub"
            )));
        }
        let response = self
            .inner
            .download_client
            .get(url)
            .send()
            .await
            .map_err(|error| AppError::Internal(format!("download failed: {error}")))?;
        if !response.status().is_success() {
            return Err(AppError::Internal(format!(
                "download failed: {asset_name} answered {}",
                response.status()
            )));
        }
        let total = response.content_length().unwrap_or(size);
        if total > limit {
            return Err(AppError::BadRequest(format!(
                "{asset_name} is larger than the {limit}-byte limit"
            )));
        }
        let mut bytes: Vec<u8> = Vec::with_capacity(total as usize);
        let mut stream = response.bytes_stream();
        while let Some(chunk) = futures::StreamExt::next(&mut stream).await {
            let chunk = chunk.map_err(|error| AppError::Internal(format!("download failed: {error}")))?;
            bytes.extend_from_slice(&chunk);
            if bytes.len() as u64 > limit {
                return Err(AppError::BadRequest(format!(
                    "{asset_name} grew past the {limit}-byte limit"
                )));
            }
            let progress = (bytes.len() as u64)
                .saturating_mul(100)
                .checked_div(total)
                .unwrap_or(0)
                .min(99) as u8;
            self.set_status(app_id, InstallState::Downloading, progress, None);
        }
        if let Some(expected) = sha256 {
            let actual = hex::encode(sha2::Sha256::digest(&bytes));
            if !actual.eq_ignore_ascii_case(expected) {
                return Err(AppError::BadRequest(format!(
                    "checksum mismatch for {asset_name}: expected {expected}, downloaded {actual}"
                )));
            }
            return Ok((bytes, true));
        }
        Ok((bytes, false))
    }

    /// The app's own icon, copied unmodified from its repository (best effort:
    /// no network, or no icon, must not fail an install).
    /// The app's repository first, then the copy the ArtCraft launcher ships
    /// for every app it lists (a community app keeps its icon elsewhere).
    async fn fetch_icon(&self, app: &CraftApp) -> Option<Vec<u8>> {
        let urls = [
            format!(
                "https://{ICON_HOST}/{}/main/assets/app-icon/hicolor/128x128/apps/ai.storyteller.{}.png",
                app.repo(),
                app.id
            ),
            format!("https://{ICON_HOST}/{GITHUB_OWNER}/craft-launcher/main/assets/app-icons/{}.png", app.id),
        ];
        for url in urls {
            let Ok(response) = self.inner.client.get(&url).send().await else { continue };
            if !response.status().is_success() {
                continue;
            }
            let Ok(bytes) = response.bytes().await else { continue };
            if bytes.len() > MAX_ICON_BYTES || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                continue;
            }
            return Some(bytes.to_vec());
        }
        None
    }

    fn set_status(&self, id: &str, state: InstallState, progress: u8, error: Option<String>) {
        self.inner
            .status
            .lock()
            .insert(id.to_string(), AppStatus { state, progress, error });
    }
}

enum Latest {
    Unchanged,
    Fetched { release: Result<Release, String>, etag: Option<String> },
}

/// Pull `<id>-cli` out of its Linux release tarball without extracting the
/// rest of the archive — it carries the whole app (two ~60 MB binaries). The
/// binary lives at `<package>/bin/<id>-cli`.
fn extract_cli(bytes: &[u8], id: &str) -> Result<Vec<u8>, AppError> {
    let reader = flate2::read::GzDecoder::new(bytes);
    let mut archive = tar::Archive::new(reader);
    let wanted = format!("{id}-cli");
    let entries = archive
        .entries()
        .map_err(|error| AppError::BadRequest(format!("invalid app archive: {error}")))?;
    for entry in entries {
        let mut entry =
            entry.map_err(|error| AppError::BadRequest(format!("invalid app archive: {error}")))?;
        let path = entry
            .path()
            .map_err(|error| AppError::BadRequest(format!("invalid app archive path: {error}")))?
            .into_owned();
        if !path.components().any(|part| part.as_os_str() == "bin") {
            continue;
        }
        if path.file_name().and_then(|name| name.to_str()) != Some(wanted.as_str()) {
            continue;
        }
        let size = entry.size();
        if size > MAX_CLI_BYTES {
            return Err(AppError::BadRequest(format!(
                "{wanted} is larger than the {MAX_CLI_BYTES}-byte limit"
            )));
        }
        let mut binary = Vec::with_capacity(size as usize);
        entry
            .read_to_end(&mut binary)
            .map_err(|error| AppError::BadRequest(format!("could not read {wanted}: {error}")))?;
        if binary.len() as u64 > MAX_CLI_BYTES {
            return Err(AppError::BadRequest(format!(
                "{wanted} grew past the {MAX_CLI_BYTES}-byte limit"
            )));
        }
        return Ok(binary);
    }
    Err(AppError::BadRequest(format!(
        "the release archive has no bin/{wanted}"
    )))
}

/// The manifest a store-installed app gets. Rewritten on every install, so it
/// never carries anything a hand edit should keep.
fn manifest_toml(app: &CraftApp, release: &Release) -> String {
    let escape = |value: &str| value.replace('\\', "\\\\").replace('"', "\\\"");
    format!(
        "# Generated by the Craft store on every install/update — do not edit.\n\
         name = \"{id}\"\n\
         version = \"{version}\"\n\
         api_level = 1\n\
         kind = \"web\"\n\
         description = \"{tagline}\"\n\
         summary = \"{name} — the app's own web build, installed by the Craft store\"\n\
         author = \"{publisher}\"\n\
         web_dir = \"web\"\n\
         category = \"Craft\"\n",
        id = escape(app.id),
        version = release.version,
        name = escape(app.name),
        tagline = escape(app.tagline),
        publisher = escape(app.publisher),
    )
}

// ── HTTP handlers ───────────────────────────────────────────────────────────

/// GET /api/plugins/store — the catalog with installed/latest versions,
/// install state and progress. Cheap: cached data plus a background refresh of
/// whatever is stale, which the caller sees on its next poll.
pub async fn store_list(
    State(state): State<AppState>,
    Extension(_traveler): Extension<Traveler>,
) -> Result<Json<serde_json::Value>, AppError> {
    Ok(Json(json!({ "success": true, "data": state.store.snapshot(&state) })))
}

/// GET /api/plugins/store/icon?id=photocraft — the app's own icon (PNG), so
/// the store can show it before the app is installed.
pub async fn store_icon(
    State(state): State<AppState>,
    Extension(_traveler): Extension<Traveler>,
    axum::extract::Query(query): axum::extract::Query<HashMap<String, String>>,
) -> Result<axum::response::Response, AppError> {
    use axum::response::IntoResponse;
    let id = query.get("id").ok_or_else(|| AppError::BadRequest("id required".into()))?;
    let bytes = state
        .store
        .icon(id)
        .await
        .ok_or_else(|| AppError::NotFound(format!("no icon for '{id}'")))?;
    Ok((
        [
            (axum::http::header::CONTENT_TYPE, "image/png"),
            (axum::http::header::CACHE_CONTROL, "private, max-age=86400"),
        ],
        bytes,
    )
        .into_response())
}

/// POST /api/plugins/store/refresh — re-check every app's latest release,
/// ignoring the cache. Returns as soon as the check is scheduled.
pub async fn store_refresh(
    State(state): State<AppState>,
    Extension(_traveler): Extension<Traveler>,
) -> Result<Json<serde_json::Value>, AppError> {
    state.store.spawn_refresh(true);
    Ok(Json(json!({ "success": true, "data": { "refreshing": true } })))
}

/// POST /api/plugins/store/install  body {"id":"photocraft"} — download,
/// verify and install (or update) one app, **its command-line tool (AI control)
/// included**, unless the user turned that off for the app. The work runs in the
/// background; progress and failures are reported by the store snapshot and the
/// plugin install log.
pub async fn store_install(
    State(state): State<AppState>,
    Extension(_traveler): Extension<Traveler>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, AppError> {
    let id = body
        .get("id")
        .and_then(|value| value.as_str())
        .ok_or_else(|| AppError::BadRequest("id required".into()))?;
    state.store.start_install(&state, id).await?;
    Ok(Json(json!({ "success": true, "data": { "installing": id } })))
}

/// POST /api/plugins/store/mcp  body {"id":"photocraft","enable":true|false} —
/// the AI-control switch: record whether the user wants it, and install/remove
/// the app's command-line tool (its MCP server) to match. On by default: an
/// app's install brings the CLI unless this turned it off. The agent can use it
/// while that app's window is open, and focus mode narrows that to the focused
/// apps; the rule is enforced by the MCP host, not by prompt wording.
pub async fn store_mcp(
    State(state): State<AppState>,
    Extension(_traveler): Extension<Traveler>,
    Json(body): Json<serde_json::Value>,
) -> Result<Json<serde_json::Value>, AppError> {
    let id = body
        .get("id")
        .and_then(|value| value.as_str())
        .ok_or_else(|| AppError::BadRequest("id required".into()))?;
    let enable = body
        .get("enable")
        .and_then(|value| value.as_bool())
        .unwrap_or(true);
    state.store.set_ai_control(&state, id, enable).await?;
    Ok(Json(json!({
        "success": true,
        "data": { "id": id, "mcp": enable },
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A trimmed real release: PhotoCraft v0.10.0 as GitHub answers it. The
    /// web asset's size and digest are the published ones (its archive wraps
    /// the site in a single `photocraft-web-0.10.0/` folder).
    const PHOTOCRAFT_RELEASE: &str = r#"{
        "tag_name": "v0.10.0",
        "assets": [
            {
                "name": "photocraft-0.10.0-linux-x86_64.AppImage",
                "browser_download_url": "https://github.com/storytold/photocraft/releases/download/v0.10.0/photocraft-0.10.0-linux-x86_64.AppImage",
                "size": 78852915,
                "digest": "sha256:cd1a33c979e8a5da94ded81d7648e779cb8069b77e4aca743c8d177ca5270d77"
            },
            {
                "name": "photocraft-web-0.10.0.zip",
                "browser_download_url": "https://github.com/storytold/photocraft/releases/download/v0.10.0/photocraft-web-0.10.0.zip",
                "size": 11428841,
                "digest": "sha256:b121472d1cdc2f24530b8239c4f32843afdbc1da994244e98a2ce4835b410590"
            },
            {
                "name": "photocraft-0.10.0-linux-x86_64.tar.gz",
                "browser_download_url": "https://github.com/storytold/photocraft/releases/download/v0.10.0/photocraft-0.10.0-linux-x86_64.tar.gz",
                "size": 83037328,
                "digest": "sha256:c5d455785d9c2eaf695bf8e6327c4d6d23a39ddb956a6114f0c5b64326f984e1"
            },
            {
                "name": "SHA256SUMS.txt",
                "browser_download_url": "https://github.com/storytold/photocraft/releases/download/v0.10.0/SHA256SUMS.txt",
                "size": 2554
            }
        ]
    }"#;

    fn parse(json: &str) -> GitHubRelease {
        serde_json::from_str(json).expect("fixture parses")
    }

    #[test]
    fn suite_ids_are_unique_repo_stems() {
        assert_eq!(SUITE.len(), 17);
        let mut ids: Vec<_> = SUITE.iter().map(|app| app.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), SUITE.len());
        for app in &SUITE {
            assert_eq!(app.name.to_lowercase().replace(' ', "-"), app.id);
            assert!(app.website().starts_with("https://"));
            assert!(app.repo().ends_with(&format!("/{}", app.id)));
            assert_eq!(app.community, app.repo.is_some(), "only community apps live elsewhere");
        }
    }

    /// The platform packages come first in a real release; the web build is
    /// what we install, and only for the app's own stems.
    #[test]
    fn the_web_build_is_picked_from_a_release() {
        let release = parse(PHOTOCRAFT_RELEASE);
        let app = CraftApp::by_id("photocraft").expect("known app");
        let picked = release_from_github(app, &release).expect("web asset found");
        assert_eq!(picked.version, semver::Version::new(0, 10, 0));
        assert_eq!(picked.asset_name, "photocraft-web-0.10.0.zip");
        assert_eq!(picked.asset_size, 11_428_841);
        assert_eq!(
            picked.sha256.as_deref(),
            Some("b121472d1cdc2f24530b8239c4f32843afdbc1da994244e98a2ce4835b410590")
        );
        // The same release carries the Linux package the CLI (MCP server) comes
        // from; its digest is the published one.
        let cli = picked.cli.as_ref().expect("the Linux CLI package is picked");
        assert_eq!(cli.name, "photocraft-0.10.0-linux-x86_64.tar.gz");
        assert_eq!(cli.size, 83_037_328);
        assert_eq!(
            cli.sha256.as_deref(),
            Some("c5d455785d9c2eaf695bf8e6327c4d6d23a39ddb956a6114f0c5b64326f984e1")
        );

        // Another app's release must not satisfy this one.
        let other = CraftApp::by_id("filmcraft").expect("known app");
        assert!(release_from_github(other, &release).is_err());
    }

    /// PdfCraft shipped as `printcraft` until 0.2.1; older releases must
    /// still resolve.
    #[test]
    fn former_asset_stems_are_accepted() {
        let release = parse(
            r#"{"tag_name": "v0.2.0", "assets": [{ "name": "printcraft-web-0.2.0.zip",
                "browser_download_url": "https://github.com/storytold/pdfcraft/releases/download/v0.2.0/printcraft-web-0.2.0.zip",
                "size": 1 }]}"#,
        );
        let pdf = CraftApp::by_id("pdfcraft").expect("known app");
        let picked = release_from_github(pdf, &release).expect("web asset found");
        assert_eq!(picked.version, semver::Version::new(0, 2, 0));
        assert_eq!(picked.sha256, None);
    }

    /// The tag carries the version; a release without a web build is reported,
    /// not installed.
    #[test]
    fn releases_without_a_web_build_are_rejected() {
        let release = parse(r#"{"tag_name": "v1.2.3", "assets": []}"#);
        let app = CraftApp::by_id("wordcraft").expect("known app");
        let error = release_from_github(app, &release).expect_err("no web asset");
        assert!(error.contains("wordcraft-web"), "{error}");

        let release = parse(r#"{"tag_name": "nightly", "assets": []}"#);
        assert!(release_from_github(app, &release).is_err());
    }

    #[test]
    fn digests_are_only_accepted_as_sha256_hex() {
        let asset = |digest: Option<&str>| GitHubAsset {
            name: "x.zip".into(),
            browser_download_url: String::new(),
            size: 0,
            digest: digest.map(str::to_string),
        };
        assert_eq!(
            asset_sha256(&asset(Some("sha256:ABCDEF"))),
            None,
            "a short digest is not a checksum"
        );
        assert_eq!(asset_sha256(&asset(None)), None);
        let hex = "a".repeat(64);
        assert_eq!(asset_sha256(&asset(Some(&format!("sha256:{hex}")))), Some(hex.clone()));
        // A bare hex digest (no scheme) is accepted too.
        assert_eq!(asset_sha256(&asset(Some(&hex))), Some(hex));
        assert_eq!(asset_sha256(&asset(Some("sha512:deadbeef"))), None);
    }

    /// A connectivity failure is not a release answer: it is retried after a
    /// few seconds, while a real answer (a release, a 404, no web build) keeps
    /// the normal one-hour TTL. This is what lets a live image that boots
    /// before its network comes up recover without waiting an hour.
    #[test]
    fn connectivity_failures_expire_sooner_than_release_answers() {
        let release = Release {
            version: semver::Version::new(0, 10, 0),
            asset_name: "photocraft-web-0.10.0.zip".into(),
            asset_url: String::new(),
            asset_size: 1,
            sha256: None,
            cli: None,
        };
        let cached = |result: Result<Release, String>, age: Duration| CachedRelease {
            release: result,
            fetched: Instant::now() - age,
            etag: None,
        };

        assert!(cached(Ok(release.clone()), Duration::from_secs(30)).fresh());
        assert!(!cached(Ok(release), RELEASE_TTL + Duration::from_secs(1)).fresh());

        let offline = || Err("error sending request: dns error: failed to lookup address".into());
        assert!(cached(offline(), RELEASE_RETRY_TTL / 2).fresh());
        assert!(!cached(offline(), RELEASE_RETRY_TTL + Duration::from_secs(1)).fresh());

        // A 404 or a malformed release is a real answer: retrying it quickly
        // would only waste GitHub's rate limit.
        let missing = || Err("GitHub answered 404 Not Found for https://api.github.com/x".into());
        assert!(cached(missing(), RELEASE_RETRY_TTL + Duration::from_secs(1)).fresh());
    }

    #[test]
    fn transient_lookup_errors_are_recognised() {
        for error in [
            "error sending request for url (https://api.github.com/x): dns error: failed to lookup address information",
            "error sending request for url (https://api.github.com/x): operation timed out",
            "connection reset by peer",
            "Network is unreachable",
            "GitHub answered 403 Forbidden for https://api.github.com/x",
            "GitHub answered 429 Too Many Requests for https://api.github.com/x",
            "GitHub answered 503 Service Unavailable for https://api.github.com/x",
        ] {
            assert!(transient_lookup_error(error), "{error} must be retried");
        }
        for error in [
            "GitHub answered 404 Not Found for https://api.github.com/x",
            "photocraft: the release has no photocraft-web asset",
            "the release list did not change",
        ] {
            assert!(!transient_lookup_error(error), "{error} is a real answer");
        }
    }

    /// Downloads are GitHub-only, whatever a (hostile) API response claims.
    #[test]
    fn downloads_are_restricted_to_github() {        assert!(download_host_allowed(
            "https://github.com/storytold/photocraft/releases/download/v0.10.0/photocraft-web-0.10.0.zip"
        ));
        assert!(download_host_allowed("https://objects.githubusercontent.com/x"));
        assert!(download_host_allowed("https://release-assets.githubusercontent.com/x"));
        for bad in [
            "https://example.com/photocraft-web-0.10.0.zip",
            "https://github.com.evil.example/x.zip",
            "https://evil.example/github.com/x.zip",
            "http://127.0.0.1:8080/x.zip",
            "file:///etc/passwd",
            "not a url",
        ] {
            assert!(!download_host_allowed(bad), "{bad} must be refused");
        }
    }

    /// The Linux package carries the whole app; only its `bin/<app>-cli` is
    /// extracted. The archive nests it under the package directory
    /// (`photocraft-0.10.0-linux-x86_64/bin/`).
    #[test]
    fn the_cli_is_pulled_out_of_the_linux_package() {        use flate2::write::GzEncoder;
        use flate2::Compression;

        let encoder = GzEncoder::new(Vec::new(), Compression::default());
        let mut builder = tar::Builder::new(encoder);
        for (name, body) in [
            ("photocraft-0.10.0-linux-x86_64/bin/photocraft", b"app".as_slice()),
            ("photocraft-0.10.0-linux-x86_64/bin/photocraft-cli", b"cli-binary".as_slice()),
        ] {
            let mut header = tar::Header::new_gnu();
            header.set_size(body.len() as u64);
            header.set_mode(0o755);
            header.set_cksum();
            builder
                .append_data(&mut header, name, body)
                .expect("append entry");
        }
        let bytes = builder.into_inner().expect("tar").finish().expect("gzip");
        let _ = bytes.len();

        let cli = extract_cli(&bytes, "photocraft").expect("the CLI is in the package");
        assert_eq!(cli, b"cli-binary");
        // Another app's package does not satisfy this one.
        assert!(extract_cli(&bytes, "filmcraft").is_err());
    }

    /// The generated manifest has to load as an ordinary web-app plugin: the
    /// loader's host extras are what select the no-cdylib path.
    #[test]
    fn the_generated_manifest_loads_as_a_web_app() {
        let app = CraftApp::by_id("photocraft").expect("known app");
        let release = Release {
            version: semver::Version::new(0, 10, 0),
            asset_name: "photocraft-web-0.10.0.zip".into(),
            asset_url: String::new(),
            asset_size: 0,
            sha256: None,
            cli: None,
        };
        let toml_text = manifest_toml(app, &release);
        let manifest: shiny_plugin_sdk::manifest::Manifest =
            toml::from_str(&toml_text).expect("generated manifest parses");
        assert_eq!(manifest.name, "photocraft");
        assert_eq!(manifest.version, semver::Version::new(0, 10, 0));
        assert_eq!(manifest.entry_symbol, "", "a web app has no entry symbol");
        let extras = crate::plugins::loader::parse_extras(&toml_text);
        assert!(extras.kind.is_web());
        assert_eq!(extras.category.as_deref(), Some("Craft"));
        // Quotes in names/taglines must not break the document.
        let odd = CraftApp { former_ids: &[], ..*app };
        let escaped = manifest_toml(&CraftApp { tagline: "a \"quoted\" tagline", ..odd }, &release);
        assert!(toml::from_str::<shiny_plugin_sdk::manifest::Manifest>(&escaped).is_ok());
    }

    /// The one rule behind "AI control comes with the app": on by default, off
    /// respected, a current CLI left alone (no 60–124 MB re-download on an app
    /// update), and a release without a CLI reported instead of guessed. The
    /// update path and the updater both read it, for every app id.
    #[test]
    fn ai_control_install_plan_handles_with_and_without_it() {
        let dir = tempfile::tempdir().expect("temp dir");
        let plugins_dir = dir.path();
        let app = CraftApp::by_id("vectorcraft").expect("known app");
        let asset = CliAsset {
            name: "vectorcraft-1.2.3-linux-x86_64.tar.gz".into(),
            url: "https://github.com/storytold/vectorcraft/releases/download/v1.2.3/x.tar.gz"
                .into(),
            size: 42,
            sha256: None,
        };
        let release = Release {
            version: semver::Version::new(1, 2, 3),
            asset_name: "vectorcraft-web-1.2.3.zip".into(),
            asset_url: String::new(),
            asset_size: 0,
            sha256: None,
            cli: Some(asset.clone()),
        };

        // On by default: the app's install brings the CLI.
        assert_eq!(
            cli_plan(plugins_dir, app, &release),
            CliPlan::Install(asset.clone())
        );

        // "AI control off" survives an install/update.
        let marker = crate::plugins::craft_mcp::opt_out_path(plugins_dir, app.id);
        std::fs::create_dir_all(marker.parent().unwrap()).unwrap();
        std::fs::write(&marker, "1").unwrap();
        assert_eq!(cli_plan(plugins_dir, app, &release), CliPlan::OptedOut);
        std::fs::remove_file(&marker).unwrap();

        // Already at this release: nothing to download.
        let cli = crate::plugins::craft_mcp::cli_path(plugins_dir, app.id);
        std::fs::create_dir_all(cli.parent().unwrap()).unwrap();
        std::fs::write(&cli, b"bin").unwrap();
        std::fs::write(
            crate::plugins::craft_mcp::version_path(plugins_dir, app.id),
            "1.2.3",
        )
        .unwrap();
        assert_eq!(cli_plan(plugins_dir, app, &release), CliPlan::Current);

        // A release with no CLI for this platform is named, not retried.
        std::fs::remove_file(&cli).unwrap();
        assert_eq!(
            cli_plan(plugins_dir, app, &Release { cli: None, ..release }),
            CliPlan::Unavailable
        );
    }
}
