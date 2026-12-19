pub mod health;
mod diagnostics;
pub mod artifacts;
pub mod auth;
pub mod countme;
pub mod background;
pub mod imagegen;
pub mod songgen;
pub mod fonts;
pub mod preferences;
pub mod travelers;
pub mod trips;
pub mod map_tiles;
pub mod map_vector;
pub mod gps;
pub mod print;
pub mod users;
pub mod screen_lock;
pub mod guidance;
pub mod locations;
pub mod diary;
pub mod chat;
pub mod search;
pub mod local_search;
pub mod settings_search;
pub mod agent;
pub mod voice;
pub mod insights;
pub mod ai;
pub mod ollama;
pub mod network;
pub mod audio;
pub mod battery;
pub mod bluetooth;
pub mod power;
pub mod display;
pub mod hw_keyboard;
pub mod pointer;
pub mod touchbar;
pub mod keyboard_backlight;
pub mod screen_brightness;
pub mod remote;
pub mod events;
pub mod notify;
pub mod system;
pub mod sse;

use axum::http::{header, HeaderValue, StatusCode};
use axum::response::IntoResponse;
use axum::Router;
use axum::routing::{delete, get, patch, post, put};
use shiny_plugin_sdk::routes::{HttpMethod, RouteHandler, RouteSpec};
use sqlx::SqlitePool;
use std::sync::Arc;
use tower::ServiceExt;
use tower_http::compression::predicate::{NotForContentType, Predicate, SizeAbove};
use tower_http::compression::CompressionLayer;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::set_header::SetResponseHeaderLayer;

use crate::auth::auth_middleware;
use crate::config::Config;
use crate::plugins::PluginManager;use crate::services::audio::AudioService;
use crate::services::battery::BatteryService;
use crate::services::bluetooth::BluetoothService;
use crate::services::diary_gen::DiaryGenerator;
use crate::services::display::DisplayService;
use crate::services::pointer::PointerService;
use crate::services::gpsd::GpsdService;
use crate::services::network::NetworkService;
use crate::services::ollama::OllamaClient;
use crate::services::power::PowerService;
use crate::services::osm::OsmService;
use crate::services::supertonic::SupertonicClient;
use crate::services::touchbar::TouchBarService;
use crate::services::keyboard_backlight::KeyboardBacklightService;
use crate::services::screen_brightness::ScreenBrightnessService;
use crate::services::web_search::SearchService;
use crate::services::whisper::WhisperClient;
use crate::services::qwen_tts::QwenClient;
use crate::services::image_gen::ImageGenClient;
use crate::services::song_gen::SongGenClient;

/// Content-Security-Policy for the whole app.
///
/// The UI is fully self-hosted (Leaflet, marked and Vosk are vendored under
/// `/vendor`), so `script-src 'self'` is enough — inline `<script>` and inline
/// event handlers are forbidden, which is the backstop for the sanitized
/// markdown path. `'wasm-unsafe-eval'` is required by the in-browser Vosk
/// recognizer, and **`'unsafe-eval'` by the worker it runs in**: vosk-browser
/// builds its worker from a blob, and the emscripten glue inside it evaluates a
/// string to start up. `'wasm-unsafe-eval'` only permits WebAssembly
/// compilation, so without plain `'unsafe-eval'` Chromium refuses that blob
/// outright ("Refused to evaluate a string as JavaScript") and every Vosk load
/// fails with *"Speech model failed to load"* — the whole engine, and the wake
/// word with it, is dead. A blob worker inherits this document's policy, so
/// the allowance has to live here. Styles stay `'unsafe-inline'` for the many
/// `style` attributes the UI sets; images may come from anywhere (map tiles,
/// article images).
///
/// Three app features need explicit allowances:
/// - The top bar's weather chip and the clock read Open-Meteo directly from the
///   browser (free, no API key) for the forecast and the located place's
///   timezone, so `api.open-meteo.com` is in `connect-src`.
/// - The Radio window queries the public Radio Browser directory (plus
///   MusicBrainz and the Cover Art Archive for now-playing artwork) directly
///   from the browser, and its `<audio>` element opens the station's real
///   stream URL. Those API hosts are in `connect-src` — including
///   `archive.org`/`*.archive.org`, where Cover Art Archive redirects its
///   JSON — and `media-src` admits external `http(s)` streams (many stations
///   are plain HTTP).
/// - The Browser plugin's start page is a sandboxed `srcdoc` iframe whose
///   click/refresh handler is a **static** inline `<script>`; CSP hashes are the
///   only way to allow an inline script in a sandboxed (opaque-origin) frame, so
///   the script's exact SHA-256 is allowlisted below. Editing that script in
///   `plugins/browser/web/plugin.js` requires updating the hash here —
///   `web/js/tests/cspHomeShelfHash.test.mjs` fails when the two drift apart.
///   The script must stay free of interpolation: a `${…}` in it makes its bytes
///   locale-dependent, no single hash can match, and the start page is refused
///   (translated strings it needs ride in its JSON data block instead).
/// - Frames are used across the app (the sandboxed `srcdoc` shelves, mail
///   bodies, the YouTube embed), so `frame-src` is left permissive. Note this
///   only governs pages the app itself frames; ordinary browsing happens in
///   native child webviews at the site's real origin, which our CSP never sees.
///   `frame-ancestors 'none'` still stops other sites from framing the app.
const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; \
script-src 'self' 'wasm-unsafe-eval' 'unsafe-eval' 'sha256-yOpwBkINKkE4q1liWuaOlZHIdUCiktnJo0YiJUzvW6g='; \
style-src 'self' 'unsafe-inline'; \
img-src 'self' data: blob: http: https:; \
connect-src 'self' https://api.open-meteo.com https://*.api.radio-browser.info https://musicbrainz.org https://coverartarchive.org https://archive.org https://*.archive.org; \
font-src 'self' data:; \
media-src 'self' blob: https: http:; \
worker-src 'self' blob:; \
object-src 'none'; \
frame-src 'self' https: http: data: blob:; \
base-uri 'none'; \
form-action 'self'; \
frame-ancestors 'none'";

/// Content-Security-Policy for a **framed plugin** (`kind = "web"` or
/// `"hybrid"`): a static site the shell mounts in an iframe at
/// `/plugins/<name>/`.
///
/// These sites are built by their upstream projects (trunk + wasm-bindgen) and
/// installed from release archives we verify against their published SHA-256,
/// so they are the same trust class as a plugin cdylib. They need two things
/// the shell's policy forbids: `'unsafe-inline'` for the inline module script
/// their `index.html` uses to boot, and `'wasm-unsafe-eval'`/`'unsafe-eval'`
/// for instantiating their wasm. `frame-ancestors 'self'` (against the shell's
/// `'none'`) is what lets the shell frame them; stray framing by a website is
/// still impossible because the frame's parent must be this origin.
const WEB_APP_CONTENT_SECURITY_POLICY: &str = "default-src 'self' data: blob:; \
script-src 'self' 'unsafe-inline' 'unsafe-eval' 'wasm-unsafe-eval' blob:; \
style-src 'self' 'unsafe-inline'; \
img-src 'self' data: blob:; \
font-src 'self' data:; \
media-src 'self' data: blob:; \
worker-src 'self' blob:; \
connect-src 'self' data: blob:; \
object-src 'none'; \
base-uri 'none'; \
form-action 'none'; \
frame-ancestors 'self'";

/// Cache policy for web-app assets, applied only inside the web-app router.
/// Their builds are content-hashed and immutable, and the shell would
/// otherwise re-download tens of megabytes of wasm on every reload (the core
/// serves everything else `no-store`). The entry document is revalidated so a
/// new version of the app is picked up the next time it is opened.
async fn web_app_cache_policy(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let revalidate = {
        let path = req.uri().path();
        path.ends_with('/') || path.ends_with("/index.html")
    };
    let mut response = next.run(req).await;
    let value = if revalidate {
        "no-cache"
    } else {
        "public, max-age=31536000, immutable"
    };
    if let Ok(value) = axum::http::HeaderValue::from_str(value) {
        response
            .headers_mut()
            .insert(axum::http::header::CACHE_CONTROL, value);
    }
    response
}

#[derive(Clone)]
pub struct AppState {
    pub pool: SqlitePool,
    pub config: Config,
    pub ollama: OllamaClient,
    pub search: SearchService,
    pub osm: OsmService,
    pub gpsd: GpsdService,
    /// Host Wi-Fi/Ethernet state (NetworkManager over D-Bus).
    pub network: NetworkService,
    /// Host volume/mute/default devices (PipeWire via the Pulse socket).
    pub audio: AudioService,
    /// Host battery/supply state (the kernel's sysfs power-supply class).
    pub battery: BatteryService,
    /// Host Bluetooth adapter and devices (BlueZ over D-Bus).
    pub bluetooth: BluetoothService,
    /// Host power actions (reboot / power off / suspend) via freedesktop logind.
    pub power: PowerService,
    /// Host interface scale (webview page zoom); the kiosk shell applies it.
    pub display: DisplayService,
    /// Host mouse/touchpad options (libinput device properties over XInput2).
    pub pointer: PointerService,
    pub hw_keyboard: crate::services::hw_keyboard::HwKeyboardService,
    /// Host Touch Bar capability (T2 MacBook); the web UI listens for its keys.
    pub touchbar: TouchBarService,
    /// Host keyboard backlight LED (the Mac's `kbd_backlight`).
    pub keyboard_backlight: KeyboardBacklightService,
    /// Host panel brightness (the Mac's `gmux_backlight`).
    pub screen_brightness: ScreenBrightnessService,
    pub diary_gen: Arc<DiaryGenerator>,
    /// In-flight agent turns, so a stop request can abort one mid-answer.
    pub agent_turns: crate::services::agent_cancel::TurnRegistry,
    /// Terminal commands waiting for the user's allow/deny answer, plus the
    /// conversations where commands were allowed for the whole chat.
    pub approvals: crate::services::approval::ApprovalRegistry,
    /// Questions, plans and choices the assistant put to the user mid-turn,
    /// waiting for their answer (`services::ask`).
    pub asks: crate::services::ask::AskRegistry,
    /// Errors plugin windows reported from the page, for the plugin builder.
    pub plugin_console: crate::services::plugin_dev::console::Console,
    pub supertonic: SupertonicClient,
    /// faster-whisper streaming STT sidecar (optional; Vosk is the fallback).
    pub whisper: WhisperClient,
    /// Qwen3-TTS sidecar (qwentts.cpp; optional high-quality TTS engine).
    pub qwen_tts: QwenClient,
    /// Z-Image Turbo image generation (stable-diffusion.cpp `sd-cli`).
    pub image_gen: ImageGenClient,
    /// YuE2 song generation (HOT-Step-CPP `ace-server`).
    pub song_gen: SongGenClient,
    /// Plugin manager: hosts the ToolRegistry + loaded cdylibs.
    pub plugins: PluginManager,
    /// Craft store: installs and updates the Craft App Suite's web builds as
    /// web-app plugins (`/api/plugins/store`).
    pub store: crate::plugins::store::Store,
    /// LiteAura plugin catalogue: process plugins published as signed
    /// archives (`/api/plugins/catalog`).
    pub catalog: crate::plugins::catalog::Catalog,
    /// Craft app MCP servers: one runs per open Craft app, and focus mode
    /// narrows that to the focused apps (see `plugins::craft_mcp`).
    pub craft_mcp: crate::plugins::craft_mcp::CraftMcp,
    /// Craft control-channel proxy: when a page shows an app and exposes its
    /// documented page API, the app's CLI connects here instead of running
    /// headless (see `plugins::craft_control`).
    pub craft_control: crate::plugins::craft_control::CraftControl,
    /// Iroh remote-access service.
    pub iroh: crate::services::iroh_remote::IrohRemote,
    /// Tailscale Serve/Funnel access (a public `*.ts.net` HTTPS URL).
    pub tailscale: crate::services::tailscale::TailscaleService,
    /// Loopback-only session token for the local kiosk / server-mode window.
    pub session: crate::auth::SessionAuth,
    /// The request to swap the server for its new binary (`api::system`).
    pub reexec: Arc<crate::application::reexec::ReexecSignal>,
    /// Admin-supplied router-rebuild trigger (set by `main.rs` once the live
    /// router swap is wired up).
    pub router_rebuild: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl AppState {
    /// Resolve the AI provider for one traveler: the shared Ollama client by
    /// default, or an OpenAI-compatible client when that provider is configured
    /// in the user's Assistant settings.
    pub async fn resolve_ai(&self, traveler_id: &str) -> crate::services::ai::ResolvedAi {
        crate::services::ai::resolve_for_user(&self.pool, &self.ollama, traveler_id).await
    }

    /// Resolve the real Linux account a Shiny traveler is bound to, when
    /// Linux-user mode is on. Prefers the stored `unix_user` and falls back to
    /// the account's username, so existing accounts are mapped on first use.
    pub fn os_identity_for(
        &self,
        traveler: &crate::models::Traveler,
    ) -> Option<crate::services::unix_user::UnixUser> {
        if !self.config.linux_users {
            return None;
        }
        let name = traveler
            .unix_user
            .as_deref()
            .or(traveler.username.as_deref())?;
        // Never map a Shiny account to a system/non-human OS account. `root`
        // is the dangerous case: an account named "root" (possible while
        // linux_users is off) must not inherit /root as its Files sandbox once
        // the flag is enabled.
        crate::services::unix_user::lookup_name(name).filter(|u| u.is_human())
    }

    /// Enter server mode at startup when the session user asked for it (their
    /// `remote.autostart` preference). Always writes the supervisor's state
    /// file, so `shiny-session` knows which window to open.
    pub async fn autostart_remote(&self) {
        let Some(user_id) = self.session.user_id.as_deref() else {
            crate::api::remote::write_state(false);
            return;
        };
        let autostart = sqlx::query_scalar::<_, String>(
            "SELECT value FROM user_preferences WHERE user_id = ?1 AND key = 'remote.autostart'",
        )
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await
        .ok()
        .flatten()
        .map(|v| v == "true" || v == "1")
        .unwrap_or(false);

        if autostart {
            match self.iroh.start(self.config.server_port).await {
                Ok(_) => {
                    crate::api::remote::write_state(true);
                    tracing::info!("iroh: remote access autostarted");
                }
                Err(e) => tracing::warn!("iroh autostart failed: {e:?}"),
            }
        } else {
            crate::api::remote::write_state(false);
        }
    }

    /// Build an `Arc<PluginCtx>` for handing to plugins at install/on_load time.
    pub fn plugin_ctx(&self) -> Arc<shiny_plugin_sdk::services::PluginCtx> {
        // A neutral manifest is used when constructing the base ctx; the loader
        // replaces it with the plugin's real manifest at install time.
        static EMPTY: std::sync::OnceLock<shiny_plugin_sdk::manifest::Manifest> = std::sync::OnceLock::new();
        let empty = EMPTY.get_or_init(|| shiny_plugin_sdk::manifest::Manifest {
            name: String::new(),
            version: semver::Version::new(0, 0, 0),
            api_level: shiny_plugin_sdk::CORE_API_LEVEL,
            entry_symbol: String::new(),
            target_triple: None,
            description: None,
            author: None,
            summary: None,
            migrations_dir: "migrations".into(),
            skills_dir: "skills".into(),
            web_dir: "web".into(),
            signature: None,
        });
        shiny_plugin_sdk::services::PluginCtx::new(
            self.config.snapshot(),
            empty.clone(),
        )
    }
}

/// Re-serialize a request's captured path params into a header the plugin can
/// read. axum stores path params in request extensions as its private
/// `UrlParams` type; a plugin's own axum copy has a different `TypeId` for that
/// type, so a plugin's `Path` extractor can never see them. We extract them
/// here (core-side, same axum as the router that captured them) and re-encode
/// them as a plain header, which crosses the dlopen boundary safely.
async fn inject_path_params(req: axum::extract::Request) -> axum::extract::Request {
    use axum::extract::{FromRequestParts, RawPathParams};
    let (mut parts, body) = req.into_parts();
    // A client must never be able to smuggle path parameters onto a route the
    // core did not capture them for. Drop any inbound header first, then
    // re-add the real path params (if this route has any).
    parts
        .headers
        .remove(shiny_plugin_sdk::routes::PATH_PARAMS_HEADER);
    let params: Vec<(String, String)> = RawPathParams::from_request_parts(&mut parts, &())
        .await
        .map(|p| {
            p.iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        })
        .unwrap_or_default();
    if !params.is_empty() {
        if let Ok(json) = serde_json::to_string(&params) {
            if let Ok(value) = axum::http::HeaderValue::from_bytes(json.as_bytes()) {
                parts
                    .headers
                    .insert(shiny_plugin_sdk::routes::PATH_PARAMS_HEADER, value);
            }
        }
    }
    axum::extract::Request::from_parts(parts, body)
}

/// Mount one plugin `RouteSpec` onto a fresh router, applying auth middleware
/// unless the spec declares `public` (or `admin`, which is treated as `auth`
/// since core has no admin role).
fn plugin_route(state: &AppState, spec: RouteSpec, handler: RouteHandler) -> Router<AppState> {
    let path = spec.path.clone();
    let method_router = match spec.method {
        HttpMethod::Get => {
            let h = handler.clone();
            get(move |req: axum::extract::Request| {
                let h = h.clone();
                async move {
                    let req = inject_path_params(req).await;
                    h(req).await
                }
            })
        }
        HttpMethod::Post => {
            let h = handler.clone();
            post(move |req: axum::extract::Request| {
                let h = h.clone();
                async move {
                    let req = inject_path_params(req).await;
                    h(req).await
                }
            })
        }
        HttpMethod::Put => {
            let h = handler.clone();
            put(move |req: axum::extract::Request| {
                let h = h.clone();
                async move {
                    let req = inject_path_params(req).await;
                    h(req).await
                }
            })
        }
        HttpMethod::Delete => {
            let h = handler.clone();
            delete(move |req: axum::extract::Request| {
                let h = h.clone();
                async move {
                    let req = inject_path_params(req).await;
                    h(req).await
                }
            })
        }
        HttpMethod::Patch => {
            let h = handler.clone();
            patch(move |req: axum::extract::Request| {
                let h = h.clone();
                async move {
                    let req = inject_path_params(req).await;
                    h(req).await
                }
            })
        }
    };

    let router = Router::new().route(&path, method_router);
    if spec.auth == "public" {
        // A public route never sees core-injected identity. Strip any
        // client-supplied identity/OS headers so a handler reading them cannot
        // be spoofed — the same hardening `auth_middleware` applies on
        // authenticated routes.
        router.layer(axum::middleware::from_fn(strip_identity_headers))
    } else {
        router
            .layer(axum::middleware::from_fn(screen_lock::screen_lock_gate))
            .layer(axum::middleware::from_fn_with_state(state.clone(), auth_middleware))
    }
}

/// Remove every core-injected identity header from a request. Used on plugin
/// routes that opt out of auth, where `auth_middleware` never runs.
async fn strip_identity_headers(
    mut req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    for name in [
        shiny_plugin_sdk::routes::USER_ID_HEADER,
        shiny_plugin_sdk::routes::TRAVELER_ID_HEADER,
        shiny_plugin_sdk::routes::OS_USER_HEADER,
        shiny_plugin_sdk::routes::OS_HOME_HEADER,
        shiny_plugin_sdk::routes::OS_UID_HEADER,
        shiny_plugin_sdk::routes::PATH_PARAMS_HEADER,
    ] {
        req.headers_mut().remove(name);
    }
    next.run(req).await
}

/// Build the plugin-contributed portion of the router: every installed
/// plugin's `RouteSpec` routes plus its served `web/` assets.
fn build_plugin_routes(state: &AppState) -> Router<AppState> {
    let mut router: Router<AppState> = Router::new();
    let routes = drop_overlapping_routes(state.plugins.routes(), |(name, spec, _)| {
        (name.as_str(), spec.method, spec.path.as_str())
    });
    for (name, spec, handler) in routes {
        let gated = plugin_route(state, spec, handler)
            .layer(axum::middleware::from_fn_with_state(state.clone(), family_plugin_gate))
            .layer(axum::Extension(PluginName(name)));
        router = router.merge(gated);
    }
    // Plugin upload routes (multipart archives/documents/images) routinely
    // exceed axum's 2MB default body limit. Rather than disabling the limit
    // entirely, raise it to a generous ceiling; plugins still clamp their own
    // uploads (raw-Request handlers read the body themselves, so this is a
    // backstop for extractor-based handlers).
    router = router.layer(axum::extract::DefaultBodyLimit::max(160 * 1024 * 1024));

    // Serve each installed native plugin's web assets at /plugins/<name>/.
    // Register the ServeDir for every plugin unconditionally: ServeDir reads
    // from disk per request, so a plugin whose web/ dir (or icon.svg) is added
    // after startup is still served — no restart needed. Web-app plugins are
    // served by `build_webapp_routes` instead: the shell frames them, so they
    // carry different headers.
    for manifest in state.plugins.list() {
        if state.plugins.kind_for(&manifest.name).is_framed() {
            continue;
        }
        if let Some(web_path) = plugin_web_root(state, &manifest) {
            let files = Router::new()
                .nest_service(&format!("/plugins/{}", manifest.name), ServeDir::new(web_path))
                .layer(axum::middleware::from_fn_with_state(state.clone(), family_plugin_gate))
                .layer(axum::Extension(PluginName(manifest.name.clone())));
            router = router.merge(files);
        }
    }
    router
}

/// Two plugins claiming the same method and path would make axum panic while
/// the router is built, and the whole server would fail to start (a stale
/// plugin left beside the one that replaced it, e.g. Image beside Photos).
/// Keep one route per method and path: the plugin loaded later wins, since the
/// writable plugins dir loads after the system baseline and holds the newer
/// installs. Path parameters are compared by position, not by name.
fn drop_overlapping_routes<T>(
    routes: Vec<T>,
    key: impl Fn(&T) -> (&str, HttpMethod, &str),
) -> Vec<T> {
    fn shape(path: &str) -> String {
        path.split('/')
            .map(|seg| match seg.chars().next() {
                Some(':') | Some('{') => ":",
                Some('*') => "*",
                _ => seg,
            })
            .collect::<Vec<_>>()
            .join("/")
    }
    let mut seen: std::collections::HashMap<(HttpMethod, String), String> =
        std::collections::HashMap::new();
    let mut kept = Vec::with_capacity(routes.len());
    for route in routes.into_iter().rev() {
        let (name, method, path) = key(&route);
        let slot = (method, shape(path));
        if let Some(winner) = seen.get(&slot) {
            tracing::warn!(
                "plugin '{name}' route {method:?} {path} is already served by plugin '{winner}'; skipped"
            );
            continue;
        }
        seen.insert(slot, name.to_string());
        kept.push(route);
    }
    kept.reverse();
    kept
}

/// The directory a plugin serves at `/plugins/<name>/`, or `None` when it
/// cannot be served. `web_dir` is attacker-controlled in `plugin.toml`; the
/// loader already rejects absolute/`..` values, and this second check keeps
/// the router safe even if a manifest was produced by an older build. The
/// install dir follows whichever copy won the load: a user override lives in
/// the writable plugins dir, a system plugin in the read-only baseline.
fn plugin_web_root(
    state: &AppState,
    manifest: &shiny_plugin_sdk::manifest::Manifest,
) -> Option<std::path::PathBuf> {
    if let Err(e) = crate::plugins::loader::validate_relative_path("web_dir", &manifest.web_dir) {
        tracing::warn!(
            "plugin '{}' has an invalid web_dir, not serving it: {e}",
            manifest.name
        );
        return None;
    }
    let install_dir = state.plugins.plugin_dir_for(&manifest.name)?;
    Some(install_dir.join(&manifest.web_dir))
}

/// Serve installed **framed** plugins (`kind = "web"` or `"hybrid"`): static
/// sites mounted in a plugin window's iframe. `build_router` merges this router *after* the
/// shell's header layers, so the shell's `X-Frame-Options: DENY` and
/// `frame-ancestors 'none'` — which are `overriding` — never reach these
/// documents; the web-app stack below applies to them instead.
fn build_webapp_routes(state: &AppState) -> Router<AppState> {
    let mut router: Router<AppState> = Router::new();
    for manifest in state.plugins.list() {
        if !state.plugins.kind_for(&manifest.name).is_framed() {
            continue;
        }
        if let Some(web_path) = plugin_web_root(state, &manifest) {
            // An app may ship `file.gz` / `file.br` next to a big file (a
            // game engine's 40 MB wasm): those are sent to browsers that
            // accept them, with no compression work per request.
            let files = Router::new()
                .nest_service(
                    &format!("/plugins/{}", manifest.name),
                    ServeDir::new(web_path).precompressed_br().precompressed_gzip(),
                )
                .layer(axum::middleware::from_fn_with_state(state.clone(), family_plugin_gate))
                .layer(axum::Extension(PluginName(manifest.name.clone())));
            router = router.merge(files);
        }
    }
    router
}

/// Reject host-capability mutations from a remote (Iroh) client. The transparent
/// proxy makes the request's TCP peer loopback, so `require_local` alone would
/// let a remote client change the machine's audio, network or display.
async fn host_remote_gate(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    if remote::is_remote(req.headers()) && req.method() != axum::http::Method::GET {
        return axum::http::StatusCode::FORBIDDEN.into_response();
    }
    next.run(req).await
}

/// Changes a child's account may not make (family rules): system settings,
/// installing code, remote access, model downloads. Reading stays allowed.
const CHILD_BLOCKED_PREFIXES: &[&str] = &[
    "/api/network/",
    "/api/bluetooth/",
    "/api/display",
    "/api/remote/",
    "/api/system/reexec",
    "/api/plugins/install",
    "/api/plugins/uninstall",
    "/api/plugins/rescan",
    "/api/plugins/catalog/install",
    "/api/plugins/catalog/refresh",
    "/api/plugins/store/",
    "/api/plugins/dev/",
    "/api/voice/download",
    "/api/voice/whisper/download",
    "/api/voice/qwen/download",
    "/api/imagegen/download",
    "/api/songgen/download",
    "/api/songgen/models/",
    "/api/voice/whisper/models/",
    "/api/voice/qwen/models/",
    "/api/ai/ollama/models/",
];

fn child_blocked(method: &axum::http::Method, path: &str) -> bool {
    method != axum::http::Method::GET
        && method != axum::http::Method::HEAD
        && CHILD_BLOCKED_PREFIXES.iter().any(|p| path.starts_with(p))
}

fn family_refusal() -> axum::response::Response {
    (
        axum::http::StatusCode::FORBIDDEN,
        axum::Json(serde_json::json!({
            "success": false,
            "data": null,
            "error": "Not allowed by the family settings",
            "code": "family",
        })),
    )
        .into_response()
}

/// Refuse the changes a child may not make (see `CHILD_BLOCKED_PREFIXES`).
async fn child_gate(req: axum::extract::Request, next: axum::middleware::Next) -> axum::response::Response {
    if child_blocked(req.method(), req.uri().path()) && crate::services::family::global().is_child() {
        return family_refusal();
    }
    next.run(req).await
}

/// Refuse a plugin's routes and files when the family rules hide it.
async fn family_plugin_gate(
    axum::extract::State(state): axum::extract::State<AppState>,
    axum::extract::Extension(name): axum::extract::Extension<PluginName>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    if state.plugins.family_blocked(&name.0) {
        return family_refusal();
    }
    next.run(req).await
}

#[derive(Clone)]
struct PluginName(String);

/// Resolve the caller's interface language (`Accept-Language`) and run the
/// request with it in scope: error rendering and plugin metadata read it.
async fn locale_middleware(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let locale = crate::i18n::locale_from(req.headers());
    crate::i18n::scope(locale, next.run(req)).await
}

/// Paths that are files or API endpoints, never SPA navigation. A missing one
/// must return a small 404 instead of the 18 KB `index.html` fallback.
fn is_shell_asset_path(path: &str) -> bool {
    let path = path.trim_start_matches('/');
    if path.is_empty() {
        return false;
    }
    const PREFIXES: &[&str] = &[
        "js/", "css/", "ui/", "themes/", "vendor/", "plugins/", "i18n/", "assets/", "api/",
    ];
    PREFIXES.iter().any(|prefix| path.starts_with(prefix))
        || std::path::Path::new(path).extension().is_some()
}

/// The shell's Content-Security-Policy and framing rule on every response,
/// with one exception: a document that already declares a CSP starting with
/// `sandbox` (a plugin's untrusted page, e.g. Capture's HTML graphics) keeps
/// its own, stricter policy. `sandbox` gives it an opaque origin, so it can
/// neither read the app's storage nor call its API with the user's cookie;
/// it may then be framed by the shell (`SAMEORIGIN`) and nothing else.
async fn shell_frame_policy(req: axum::extract::Request, next: axum::middleware::Next) -> axum::response::Response {
    let mut res = next.run(req).await;
    let sandboxed = res
        .headers()
        .get(header::CONTENT_SECURITY_POLICY)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.trim_start().to_ascii_lowercase().starts_with("sandbox"));
    let headers = res.headers_mut();
    if sandboxed {
        headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("SAMEORIGIN"));
    } else {
        headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(CONTENT_SECURITY_POLICY));
        headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    }
    res
}

/// Cache policy for the shell router. `no-cache` lets the browser store and
/// revalidate assets (`ServeDir` already answers `If-Modified-Since` with a
/// 304), while API responses and SSE stay out of every cache. Web-app routes
/// are merged after this layer and keep their own immutable policy.
async fn shell_cache_policy(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let path = req.uri().path().to_string();
    let is_api = path.starts_with("/api/");
    // Model archives are static files, not per-user API data.
    let is_static_api = path.starts_with("/api/voice/models/");
    // Map tiles (raster and vector assets) set their own Cache-Control.
    let keeps_own_cache = path.starts_with("/api/map/tiles/") || path.starts_with("/api/map/vector/");
    let is_event = path.ends_with("/events");

    let mut response = next.run(req).await;
    if keeps_own_cache && response.status().is_success() {
        return response;
    }
    let value = if response.status() == StatusCode::NOT_FOUND || (is_api && !is_static_api) {
        "no-store"
    } else {
        "no-cache"
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(value));
    if is_event {
        response.headers_mut().insert(
            header::HeaderName::from_static("x-accel-buffering"),
            HeaderValue::from_static("no"),
        );
    }
    response
}

pub fn build_router(state: AppState) -> Router {
    let web_dir = state.config.web_dir.clone();
    let vosk_models_dir = state.config.vosk_models_dir.clone();

    // Server-side i18n: point the catalogue loader at the served directory and
    // the installed plugins, and install the translator the SDK's error
    // renderer calls into.
    crate::i18n::init(&web_dir, &state.config.plugins_dir);
    shiny_plugin_sdk::errors::set_message_translator(crate::i18n::translate_current);

    let public_routes = Router::new()
        .route("/api/auth/register", post(auth::register))
        .route("/api/auth/login", post(auth::login))
        .route("/api/auth/unix-users", get(auth::unix_users))
        .route("/api/auth/sessions", get(auth::sessions))
        .route("/api/auth/session", get(auth::session_bootstrap))
        .route("/api/voice/languages", get(voice::voice_languages))
        .nest_service(
            "/api/voice/models/vosk",
            ServeDir::new(vosk_models_dir),
        );

    let protected_routes = Router::new()
        .route("/api/plugins", get(crate::plugins::admin_api::list))
        .route("/api/plugins/active", get(crate::plugins::admin_api::active))
        .route("/api/plugins/activate", post(crate::plugins::admin_api::activate))
        .route("/api/plugins/deactivate", post(crate::plugins::admin_api::deactivate))
        // Fresh-session reset (session.remember off) and the shell's "window
        // closed" signal: the window is client state, but an app's MCP process
        // must stop now, gracefully, instead of at the next agent turn.
        .route("/api/plugins/session/reset", post(crate::plugins::admin_api::reset_session))
        .route("/api/plugins/window/closed", post(crate::plugins::admin_api::window_closed))
        .route("/api/plugins/install.log", get(crate::plugins::admin_api::install_log))
        // What runs, for the page to notice an update; the swap to a new binary.
        .route("/api/system/version", get(system::version))
        .route("/api/system/reexec", post(system::reexec))
        // Craft store: the Craft App Suite's web builds as web-app plugins.
        .route("/api/plugins/catalog", get(crate::plugins::catalog::catalog_list))
        .route("/api/plugins/catalog/refresh", post(crate::plugins::catalog::catalog_refresh))
        .route("/api/plugins/catalog/screenshot/:sha", get(crate::plugins::catalog::catalog_screenshot))
        .route("/api/plugins/store", get(crate::plugins::store::store_list))
        .route("/api/plugins/store/refresh", post(crate::plugins::store::store_refresh))
        .route("/api/plugins/store/icon", get(crate::plugins::store::store_icon))
        // Craft control-channel proxy: the page's side of a live app link.
        .route("/api/plugins/craft/control/events", get(crate::plugins::craft_control::events))
        .route("/api/plugins/craft/control/reply", post(crate::plugins::craft_control::reply))
        .route("/api/travelers/me", get(travelers::get_me).put(travelers::update_me))
        .route("/api/auth/logout", post(auth::logout))
        .route("/api/auth/verify-password", post(auth::verify_password_route))
        .route("/api/screen-lock", get(screen_lock::status).post(screen_lock::lock))
        .route("/api/screen-lock/unlock", post(screen_lock::unlock))
        .route("/api/preferences", get(preferences::get_preferences).put(preferences::put_preferences))
        .route("/api/search/local", get(local_search::search))
        .route("/api/search/local/status", get(local_search::status))
        .route("/api/search/local/rebuild", post(local_search::rebuild))
        .route("/api/settings/search", get(settings_search::search))
        .route("/api/greeter-look", put(auth::publish_greeter_look))
        // Installed font families — the appearance "Global font" picker and the
        // Writer's font menu read the live fontconfig list (see fonts.rs).
        .route("/api/fonts", get(fonts::list))
        // Host panels (network/audio/display/backlight/brightness/touchbar) are
        // registered separately in `host_routes` below so the remote-client gate
        // can wrap them without wrapping the rest of the API.
        .route("/api/remote/status", get(remote::status))
        .route("/api/remote/enable", post(remote::enable))
        .route("/api/remote/rotate", post(remote::rotate))
        .route("/api/remote/qr", get(remote::qr))
        .route("/api/remote/pair", post(remote::pair))
        .route("/api/remote/unpair", post(remote::unpair))
        // Tailscale Funnel: a public `*.ts.net` HTTPS URL (kept alongside Iroh).
        .route("/api/remote/tailscale/enable", post(remote::tailscale_enable))
        .route("/api/remote/tailscale/disable", post(remote::tailscale_disable))
        .route("/api/remote/tailscale/qr", get(remote::tailscale_qr))
        // Desktop background image: upload/serve/remove the caller's file.
        .route("/api/background", get(background::serve).post(background::upload)
            .layer(axum::extract::DefaultBodyLimit::max(16 * 1024 * 1024))
            .delete(background::remove))
        .route("/api/trips", get(trips::list).post(trips::create))
        .route("/api/trips/active", get(trips::get_active))
        .route("/api/trips/:id", get(trips::get_one).put(trips::update))
        .route("/api/trips/:id/start", post(trips::start_trip))
        .route("/api/trips/:id/end", post(trips::end_trip))
        .route("/api/trips/:id/stats", get(trips::stats))
        .route("/api/locations", post(locations::submit).get(locations::list))
        .route("/api/trips/:id/route", get(locations::route))
        .route("/api/map/search", get(trips::map_search))
        .route("/api/map/reverse", get(trips::map_reverse))
        .route("/api/map/route", get(trips::map_route))
        .route("/api/map/poi", get(trips::map_poi))
        .route("/api/map/tiles/:z/:x/:y", get(map_tiles::tile))
        // OpenFreeMap vector styles/tiles/glyphs/sprites, allow-listed and cached.
        .route("/api/map/vector/*path", get(map_vector::asset))
        .route("/api/map/directions", get(trips::map_directions))
        // Latest host GPS fix from gpsd (or the opt-in mock).
        .route("/api/gps", get(gps::current))
        .route("/api/gps/smooth", post(gps::smooth))
        // System printing over CUPS (the shared print dialog).
        .route("/api/print", post(print::print_file))
        .route("/api/print/printers", get(print::printers))
        .route("/api/print/document", post(print::print_document))
        .route("/api/print/spool", post(print::spool))
        .route("/api/print/spool/:name", get(print::spool_file))
        .route("/api/print/jobs", get(print::jobs))
        .route("/api/print/jobs/:id/:action", post(print::job_action))
        // Settings > Users, through the root helper shiny-users-helper.
        .route("/api/users", get(users::list).post(users::create))
        .route("/api/users/me", get(users::me))
        .route("/api/system/countme", get(countme::get).put(countme::put))
        .route("/api/users/unlock", post(users::unlock))
        .route("/api/users/:name", delete(users::remove))
        .route("/api/users/:name/password", put(users::set_password))
        .route("/api/users/:name/admin", put(users::set_admin))
        .route("/api/users/:name/name", put(users::set_name))
        .route("/api/users/:name/family", get(users::family_get).put(users::family_set))
        .route("/api/users/:name/family/allow", post(users::family_allow))
        .route("/api/users/:name/family/revoke", post(users::family_revoke))
        .route("/api/users/:name/family/usage", get(users::family_usage))
        .route("/api/family/me", get(users::family_me))
        .route("/api/family/tick", post(users::family_tick))
        .route("/api/family/trophies", get(users::trophies_own))
        .route("/api/family/trophies/share", post(users::trophies_share))
        .route("/api/family/trophies/seen", post(users::trophies_seen))
        .route("/api/family/event", post(users::trophies_event))
        .route("/api/users/:name/family/trophies", get(users::trophies_child))
        .route("/api/users/:name/family/give", post(users::trophies_give))
        .route("/api/users/:name/family/give-again", post(users::trophies_give_again))
        .route("/api/users/:name/family/take-back", post(users::trophies_take_back))
        .route("/api/navigate/start", get(trips::navigate_start))
        .route("/api/navigate/guide", post(guidance::start).get(guidance::current))
        .route("/api/navigate/progress", post(guidance::progress))
        .route("/api/navigate/stop", post(guidance::stop))
        .route("/api/diary", get(diary::list))
        .route("/api/diary/:date", get(diary::get_by_date))
        .route("/api/diary/search", get(diary::search))
        .route("/api/diary/generate", post(diary::generate))
        .route("/api/chat", post(chat::send_message))
        .route("/api/chat/history", get(chat::history))
        .route("/api/chat/conversations", get(chat::list_conversations).post(chat::create_conversation))
        .route("/api/chat/conversations/:id", get(chat::conversation_messages).delete(chat::delete_conversation))
        .route("/api/search", post(search::search_web))
        .route("/api/agent", post(agent::handle_agent_dispatch))
        .route("/api/agent/approve", post(agent::handle_agent_approve))
        // Answer the question, plan or choice card the turn is waiting on.
        .route("/api/agent/answer", post(agent::handle_agent_answer))
        // Stop the answer currently being generated (voice barge-in, or the
        // stop button in text mode).
        .route("/api/agent/stop", post(agent::handle_agent_stop))
        .route("/api/agent/turn/:id", get(agent::handle_agent_turn))
        .route("/api/agent/steer", post(agent::handle_agent_steer))
        .route("/api/ai/models", get(ai::list_models))
        .route("/api/ai/ollama/models/:name", delete(ai::delete_ollama_model))
        .route("/api/ai/thinking", get(ai::thinking))
        .route("/api/ai/profiles", get(ai::list_profiles).post(ai::save_profile))
        .route("/api/ai/profiles/:id", axum::routing::delete(ai::delete_profile).put(ai::update_profile))
        .route("/api/ai/choices", get(ai::choices))
        .route("/api/ai/context", get(ai::context))
        .route("/api/ai/profiles/:id/apply", post(ai::apply_profile))
        .route("/api/ai/local", get(ai::local_status).delete(ai::local_remove))
        .route("/api/ai/local/install", post(ai::local_install))
        .route("/api/ai/local/cancel", post(ai::local_cancel))
        .route("/api/ai/local/start", post(ai::local_start))
        .route("/api/ai/local/stop", post(ai::local_stop))
        .route("/api/ai/local/settings", axum::routing::put(ai::local_settings))
        .route("/api/ollama/models", get(ollama::list_models))
        .route("/api/insights/context", get(insights::context))
        .route("/api/artifacts", get(artifacts::list).post(artifacts::create))
        .route("/api/artifacts/:id", get(artifacts::get_one).put(artifacts::update))
        .route("/api/tts", post(voice::tts))
        .route("/api/voice/status", get(voice::voice_status))
        .route("/api/voice/download", post(voice::voice_download))
        // faster-whisper: model downloads + streaming STT proxy. Audio chunks
        // are raw PCM up to ~64 KB each; the default 2 MB body cap is plenty.
        .route("/api/voice/whisper/download", post(voice::voice_whisper_download))
        .route("/api/voice/whisper/models/:model", delete(voice::voice_whisper_remove))
        // Qwen3-TTS (optional TTS engine): GGUF model downloads.
        .route("/api/voice/qwen/download", post(voice::voice_qwen_download))
        .route("/api/voice/qwen/models/:model", delete(voice::voice_qwen_remove))
        .route("/api/voice/qwen/restart", post(voice::voice_qwen_restart))
        // Z-Image Turbo (local image generation): model status/downloads and
        // the chat's `<img>` endpoint. `/api/imagegen/*` deliberately avoids
        // the image plugin's `/api/images/*` namespace.
        .route("/api/imagegen/status", get(imagegen::status))
        .route("/api/imagegen/download", post(imagegen::download))
        .route("/api/imagegen/images/:name", get(imagegen::serve))
        // YuE2 (local song generation): model status/downloads and the audio
        // endpoint the chat's track player embeds. `/api/songgen/*`
        // deliberately avoids a future music plugin's `/api/music/*` namespace.
        .route("/api/songgen/status", get(songgen::status))
        .route("/api/songgen/download", post(songgen::download))
        .route("/api/songgen/models/:quality", delete(songgen::remove_model))
        .route("/api/songgen/tracks/:name", get(songgen::serve))
        // Background song jobs for the Studio window (the chat uses the
        // `generate_song` tool instead).
        .route("/api/songgen/generate", post(songgen::generate))
        .route("/api/songgen/jobs/:id", get(songgen::job))
        .route("/api/voice/stt/chunk", post(voice::voice_stt_chunk))
        .route("/api/voice/stt/close", post(voice::voice_stt_close));

    // Host-capability routes. A remote (Iroh) client may read the host panels
    // (the handlers report `available:false`, so the UI hides them) but must
    // never mutate the machine — even though the transparent proxy makes the
    // request's TCP peer loopback.
    let host_routes = Router::new()
        // Every live stream on one connection (panels + Craft control): see
        // events.rs for why the per-stream routes below are kept only for
        // older pages.
        .route("/api/events", get(events::events))
        .route("/api/network/status", get(network::status))
        .route("/api/network/events", get(network::events))
        .route("/api/network/scan", post(network::scan))
        .route("/api/network/connect", post(network::connect))
        .route("/api/network/disconnect", post(network::disconnect))
        .route("/api/network/forget", post(network::forget))
        .route("/api/network/wifi-power", post(network::wifi_power))
        .route("/api/audio/status", get(audio::status))
        .route("/api/audio/events", get(audio::events))
        .route("/api/audio/volume", post(audio::volume))
        .route("/api/audio/mute", post(audio::mute))
        .route("/api/audio/default", post(audio::default_device))
        .route("/api/battery/status", get(battery::status))
        .route("/api/battery/events", get(battery::events))
        .route("/api/bluetooth/status", get(bluetooth::status))
        .route("/api/bluetooth/events", get(bluetooth::events))
        .route("/api/bluetooth/power", post(bluetooth::power))
        .route("/api/bluetooth/scan", post(bluetooth::scan))
        .route("/api/bluetooth/pair", post(bluetooth::pair))
        .route("/api/bluetooth/connect", post(bluetooth::connect))
        .route("/api/bluetooth/disconnect", post(bluetooth::disconnect))
        .route("/api/bluetooth/forget", post(bluetooth::forget))
        .route("/api/bluetooth/trust", post(bluetooth::trust))
        .route("/api/power/status", get(power::status))
        .route("/api/power/reboot", post(power::reboot))
        .route("/api/power/off", post(power::power_off))
        .route("/api/power/suspend", post(power::suspend))
        .route("/api/display", get(display::status).put(display::set_scale))
        .route("/api/pointer", get(pointer::status).put(pointer::update))
        .route("/api/physical-keyboard", get(hw_keyboard::status).put(hw_keyboard::update))
        .route("/api/touchbar", get(touchbar::status))
        .route(
            "/api/keyboard/backlight",
            get(keyboard_backlight::status).post(keyboard_backlight::set),
        )
        .route(
            "/api/screen/brightness",
            get(screen_brightness::status).post(screen_brightness::set),
        )
        .layer(axum::middleware::from_fn(host_remote_gate));

    // Routes that change what code runs on this machine. A plugin is a native
    // library loaded into this process or an executable it starts (and a store
    // app ships a CLI the server executes), so only the machine itself may install, remove or reload one:
    // a signed-in Iroh/Funnel/LAN client must not be able to.
    let plugin_admin_routes = Router::new()
        // Plugin archives are multi-MB zip/tar.gz uploads (cdylib inside) —
        // lift axum's 2MB default body limit on this route only.
        .route("/api/plugins/install", post(crate::plugins::admin_api::install)
            .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024)))
        .route("/api/plugins/uninstall", post(crate::plugins::admin_api::uninstall))
        // Plugins changed on disk (a package upgrade, a copied build): load them again.
        .route("/api/plugins/rescan", post(crate::plugins::admin_api::rescan))
        .route("/api/plugins/catalog/install", post(crate::plugins::catalog::catalog_install))
        .route("/api/plugins/store/install", post(crate::plugins::store::store_install))
        .route("/api/plugins/store/mcp", post(crate::plugins::store::store_mcp))
        // A plugin window's errors, reported by the page for the plugin builder.
        .route("/api/plugins/dev/console", post(crate::services::plugin_dev::console::report))
        .layer(axum::middleware::from_fn(remote::local_only_gate));

    let protected_routes = protected_routes
        .merge(host_routes)
        .merge(plugin_admin_routes)
        .layer(axum::middleware::from_fn(child_gate))
        .layer(axum::middleware::from_fn(screen_lock::screen_lock_gate))
        .layer(axum::middleware::from_fn_with_state(state.clone(), auth_middleware));

    let index_service = ServeFile::new(format!("{}/index.html", web_dir));
    let not_found_service = ServeFile::new(format!("{}/404.html", web_dir));
    let spa_fallback = tower::service_fn(move |req: axum::extract::Request| {
        let index_service = index_service.clone();
        let not_found_service = not_found_service.clone();
        async move {
            if is_shell_asset_path(req.uri().path()) {
                not_found_service.oneshot(req).await
            } else {
                index_service.oneshot(req).await
            }
        }
    });
    let static_files = ServeDir::new(&web_dir).not_found_service(spa_fallback);

    // Everything except web-app plugins runs under the shell's header policy.
    let shell = Router::new()
        // Plugins (their host token) and signed-in users (their own desktops)
        // push notifications; the handler authenticates both (notify.rs).
        .route(
            "/api/notify",
            post(notify::notify).layer(axum::extract::DefaultBodyLimit::max(notify::MAX_BODY)),
        )
        // A plugin's changes to the desktop search, with its host token.
        .route(
            "/api/search/items",
            post(local_search::items).layer(axum::extract::DefaultBodyLimit::max(32 * 1024 * 1024)),
        )
        .route("/api/health/live", get(health::live))
        .route("/api/health/ready", get(health::ready))
        .route("/api/health/instance", get(health::instance))
        .merge(public_routes)
        .merge(protected_routes)
        .merge(build_plugin_routes(&state))
        .fallback_service(static_files)
        // Every response runs with the caller's interface language in scope
        // (`Accept-Language`, sent by apiFetch), so error messages and plugin
        // metadata come back translated.
        .layer(axum::middleware::from_fn(locale_middleware))
        // The UI is same-origin and never needs CORS. The previous
        // `CorsLayer::permissive()` emitted `Access-Control-Allow-Origin: *`,
        // letting any website read this server's responses (and turning a
        // token leak into a durable cross-origin capability). There is no
        // legitimate cross-origin caller, so no CORS layer is added at all.
        //
        // Assets are stored but revalidated (`no-cache` + Last-Modified → 304),
        // while API responses and SSE stay out of every cache. The web-app
        // routes are merged after this layer and keep their own policy.
        .layer(axum::middleware::from_fn(shell_cache_policy))
        .layer(
            CompressionLayer::new()
                .br(true)
                .gzip(true)
                .compress_when(
                    SizeAbove::new(256)
                        .and(NotForContentType::GRPC)
                        .and(NotForContentType::IMAGES)
                        .and(NotForContentType::SSE)
                        .and(NotForContentType::const_new("application/pdf"))
                        .and(NotForContentType::const_new("application/zip"))
                        .and(NotForContentType::const_new("application/gzip"))
                        .and(NotForContentType::const_new("application/x-7z-compressed"))
                        .and(NotForContentType::const_new("application/octet-stream"))
                        .and(NotForContentType::const_new("application/vnd.oasis.opendocument"))
                        .and(NotForContentType::const_new("audio/"))
                        .and(NotForContentType::const_new("video/")),
                ),
        )
        .layer(axum::middleware::from_fn(shell_frame_policy))
        .layer(SetResponseHeaderLayer::overriding(
            axum::http::HeaderName::from_static("x-content-type-options"),
            axum::http::HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            axum::http::HeaderName::from_static("referrer-policy"),
            axum::http::HeaderValue::from_static("no-referrer"),
        ));

    // Web-app plugins are pages the shell frames in a window, so their headers
    // differ on purpose (see `WEB_APP_CONTENT_SECURITY_POLICY`). Merged AFTER
    // the shell's layers: those are `overriding`, so anything merged earlier
    // would have `DENY`/`frame-ancestors 'none'` stamped back onto the framed
    // document and the iframe would be refused.
    let web_apps = build_webapp_routes(&state)
        .layer(axum::middleware::from_fn(locale_middleware))
        .layer(axum::middleware::from_fn(web_app_cache_policy))
        .layer(SetResponseHeaderLayer::overriding(
            axum::http::HeaderName::from_static("content-security-policy"),
            axum::http::HeaderValue::from_static(WEB_APP_CONTENT_SECURITY_POLICY),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            axum::http::HeaderName::from_static("x-content-type-options"),
            axum::http::HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            axum::http::HeaderName::from_static("x-frame-options"),
            axum::http::HeaderValue::from_static("SAMEORIGIN"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            axum::http::HeaderName::from_static("referrer-policy"),
            axum::http::HeaderValue::from_static("no-referrer"),
        ));

    shell
        .merge(web_apps)
        // Outermost check: a request addressed to a foreign host name (DNS
        // rebinding) never reaches a handler.
        .layer(axum::middleware::from_fn(remote::host_gate))
        .layer(axum::middleware::from_fn(diagnostics::trace))
        .with_state(state)
}

#[cfg(test)]
mod shell_path_tests {

    #[test]
    fn overlapping_plugin_routes_keep_the_later_plugin() {
        use shiny_plugin_sdk::routes::HttpMethod::{Get, Post};
        let routes = vec![
            ("image", Get, "/api/images"),
            ("image", Get, "/api/images/:id"),
            ("image", Get, "/api/image-only"),
            ("photos", Get, "/api/images"),
            ("photos", Post, "/api/images"),
            ("photos", Get, "/api/images/{image}"),
        ];
        let kept = super::drop_overlapping_routes(routes, |r| (r.0, r.1, r.2));
        assert_eq!(
            kept,
            vec![
                ("image", Get, "/api/image-only"),
                ("photos", Get, "/api/images"),
                ("photos", Post, "/api/images"),
                ("photos", Get, "/api/images/{image}"),
            ]
        );
    }

    use super::is_shell_asset_path;

    #[test]
    fn assets_and_api_paths_never_get_the_spa_fallback() {
        for path in [
            "/js/app.js",
            "/css/tiles.css",
            "/ui/icons/ui/close.svg",
            "/themes/dusk/theme.json",
            "/vendor/leaflet/leaflet.js",
            "/plugins/files/plugin.js",
            "/i18n/en.json",
            "/assets/logo.png",
            "/api/plugins",
            "/favicon.svg",
        ] {
            assert!(is_shell_asset_path(path), "{path} should be an asset/API path");
        }
    }

    #[test]
    fn navigation_paths_keep_the_spa_fallback() {
        for path in ["/", "/settings", "/plugins", "/chat/123", "/themes"] {
            assert!(!is_shell_asset_path(path), "{path} should be navigation");
        }
    }

    #[tokio::test]
    async fn sandboxed_documents_keep_their_policy() {
        use super::{get, header, shell_frame_policy, Router};
        use axum::body::Body;
        use axum::http::Request;
        use tower::ServiceExt;
        let app = Router::new()
            .route("/plain", get(|| async { "x" }))
            .route(
                "/sandboxed",
                get(|| async {
                    ([(header::CONTENT_SECURITY_POLICY, "sandbox allow-scripts; default-src 'none'")], "x")
                }),
            )
            .route(
                "/other-csp",
                get(|| async { ([(header::CONTENT_SECURITY_POLICY, "default-src *")], "x") }),
            )
            .layer(axum::middleware::from_fn(shell_frame_policy));
        let get_ = |p: &'static str| {
            let app = app.clone();
            async move { app.oneshot(Request::get(p).body(Body::empty()).unwrap()).await.unwrap() }
        };
        let plain = get_("/plain").await;
        assert_eq!(plain.headers()["x-frame-options"], "DENY");
        assert!(plain.headers()["content-security-policy"].to_str().unwrap().contains("frame-ancestors 'none'"));
        let sb = get_("/sandboxed").await;
        assert_eq!(sb.headers()["x-frame-options"], "SAMEORIGIN");
        assert!(sb.headers()["content-security-policy"].to_str().unwrap().starts_with("sandbox"));
        // A looser policy that is not a sandbox is replaced by the shell's.
        let other = get_("/other-csp").await;
        assert!(other.headers()["content-security-policy"].to_str().unwrap().contains("frame-ancestors 'none'"));
        assert_eq!(other.headers()["x-frame-options"], "DENY");
    }
}

#[cfg(test)]
mod family_gate_tests {
    use super::child_blocked;
    use axum::http::Method;

    #[test]
    fn a_child_reads_but_does_not_change_the_system() {
        assert!(child_blocked(&Method::POST, "/api/network/connect"));
        assert!(child_blocked(&Method::POST, "/api/plugins/catalog/install"));
        assert!(child_blocked(&Method::DELETE, "/api/remote/unpair"));
        assert!(!child_blocked(&Method::GET, "/api/network/status"));
        assert!(!child_blocked(&Method::POST, "/api/audio/volume"));
        assert!(!child_blocked(&Method::POST, "/api/plugins/activate"));
    }
}
