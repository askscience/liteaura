use axum::extract::{ConnectInfo, Query, State};
use axum::http::header::SET_COOKIE;
use axum::http::{HeaderMap, StatusCode};
use axum::http::HeaderValue;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Sliding-window limiter for the unauthenticated auth endpoints. The
/// privileged PAM helper has its own limiter, but the default local-Argon2 path
/// has none: each attempt costs ~19 MiB, so an unlimited login endpoint is both
/// a brute-force and a memory-exhaustion primitive.
struct RateLimiter {
    hits: std::sync::Mutex<HashMap<String, Vec<Instant>>>,
}

impl RateLimiter {
    fn new() -> Self {
        Self { hits: std::sync::Mutex::new(HashMap::new()) }
    }

    /// Record an attempt. Returns `Err(retry_after_secs)` when over budget.
    fn check(&self, key: &str, max: usize, window: Duration) -> Result<(), u64> {
        let now = Instant::now();
        let mut map = self.hits.lock().unwrap_or_else(|e| e.into_inner());
        // Opportunistic cleanup so unique keys cannot grow the map forever.
        if map.len() > 10_000 {
            map.retain(|_, v| v.iter().any(|t| now.duration_since(*t) < window));
        }
        let entry = map.entry(key.to_string()).or_default();
        entry.retain(|t| now.duration_since(*t) < window);
        if entry.len() >= max {
            let oldest = entry.first().copied().unwrap_or(now);
            return Err((window - now.duration_since(oldest)).as_secs().max(1));
        }
        entry.push(now);
        Ok(())
    }
}

static LOGIN_LIMITER: std::sync::LazyLock<RateLimiter> =
    std::sync::LazyLock::new(RateLimiter::new);
static REGISTER_LIMITER: std::sync::LazyLock<RateLimiter> =
    std::sync::LazyLock::new(RateLimiter::new);
static BOOTSTRAP_LIMITER: std::sync::LazyLock<RateLimiter> =
    std::sync::LazyLock::new(RateLimiter::new);

/// 429 with a `Retry-After` header, shaped like every other API error.
fn too_many_attempts(retry_after_secs: u64) -> Response {
    let mut response = (
        StatusCode::TOO_MANY_REQUESTS,
        Json(serde_json::json!({
            "success": false,
            "data": null,
            "error": "Too many attempts — wait a moment and retry"
        })),
    )
        .into_response();
    if let Ok(value) = HeaderValue::from_str(&retry_after_secs.to_string()) {
        response.headers_mut().insert("retry-after", value);
    }
    response
}

/// Was this request delivered over TLS (directly or by a reverse proxy such as
/// Tailscale Funnel)? Determines whether the session cookie is marked `Secure`.
fn request_is_https(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .map(|v| v.eq_ignore_ascii_case("https"))
        .unwrap_or(false)
}

/// Session cookie with the standard hardening. `Secure` is added only when the
/// request actually arrived over HTTPS: the kiosk and plain-HTTP LAN setups
/// (loopback is a trusted origin in modern browsers) would otherwise lose the
/// cookie entirely.
fn session_cookie(token: &str, secure: bool) -> String {
    let mut cookie =
        format!("shiny_token={token}; Path=/; SameSite=Lax; Max-Age=31536000; HttpOnly");
    if secure {
        cookie.push_str("; Secure");
    }
    cookie
}

use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString, rand_core::OsRng};
use argon2::Argon2;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use std::net::SocketAddr;

use serde::Deserialize;

use crate::api::AppState;
use crate::errors::AppError;
use crate::models::{AuthResponse, LoginRequest, RegisterRequest, Traveler, TravelerPublic};
use crate::services::auth_helper::{LoginSessionOutcome, VerifyOutcome};
use crate::services::unix_user::UnixUser;

/// Hash a password with Argon2id, returned as a PHC string
/// (`$argon2id$v=19$…`). Verification accepts both this format and the
/// legacy unsalted SHA-256 hashes of pre-upgrade accounts.
fn hash_password(password: &str) -> Result<String, AppError> {
    let salt = SaltString::generate(&mut OsRng);
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| AppError::Internal(format!("failed to hash password: {e}")))
}

/// The pre-upgrade scheme: unsalted SHA-256, hex encoded. Kept only so
/// existing accounts can log in and be rehashed on success.
fn legacy_hash_password(password: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(password.as_bytes());
    hex::encode(hasher.finalize())
}

/// Outcome of checking a password against a stored hash.
enum PasswordCheck {
    Match,
    /// Correct password stored under the legacy scheme — upgrade it.
    MatchNeedsRehash,
    NoMatch,
}

fn verify_password(stored: &str, password: &str) -> PasswordCheck {
    if stored.starts_with("$argon2") {
        let parsed = match PasswordHash::new(stored) {
            Ok(p) => p,
            Err(_) => return PasswordCheck::NoMatch,
        };
        if Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok()
        {
            PasswordCheck::Match
        } else {
            PasswordCheck::NoMatch
        }
    } else if stored == legacy_hash_password(password) {
        PasswordCheck::MatchNeedsRehash
    } else {
        PasswordCheck::NoMatch
    }
}

/// Build the auth response and attach the `shiny_token` session cookie. The
/// cookie is what lets the browser re-authenticate automatically on the next
/// page load — no reliance on localStorage surviving a reload.
fn session_response(
    token: String,
    traveler: TravelerPublic,
    secure: bool,
) -> Result<Response, AppError> {
    let cookie = session_cookie(&token, secure);
    let mut response = Json(AuthResponse { token, traveler }).into_response();
    response.headers_mut().insert(
        SET_COOKIE,
        HeaderValue::from_str(&cookie)
            .map_err(|_| AppError::Internal("failed to build session cookie".into()))?,
    );
    Ok(response)
}

/// Invalidate the caller's session server-side and clear the `shiny_token`
/// cookie. The cookie is `HttpOnly`, so JavaScript cannot remove it — the
/// browser relies on this `Set-Cookie` (Max-Age=0) to drop it. Without this,
/// "log out" would only wipe localStorage and the next page load would
/// auto-restore the session from the cookie.
pub async fn logout(
    State(state): State<AppState>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    Extension(traveler): Extension<Traveler>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    if crate::api::remote::is_local(&remote, &headers) {
        sqlx::query("UPDATE travelers SET auth_token = NULL, updated_at = datetime('now') WHERE id = ?1")
            .bind(&traveler.id)
            .execute(&state.pool)
            .await
            .map_err(AppError::Database)?;
    } else if let Some(token) = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    {
        // A remote screen signs out itself only, never the machine's kiosk.
        crate::auth::remote_sessions::global().close(token);
        crate::services::screen_lock::global().unlock(&crate::services::screen_lock::Screen::remote(token));
    }

    let mut response = Json(serde_json::json!({ "success": true })).into_response();
    let secure = request_is_https(&headers);
    let clear = session_cookie_cleared(secure);
    response.headers_mut().insert(
        SET_COOKIE,
        HeaderValue::from_str(&clear)
            .map_err(|_| AppError::Internal("failed to build session cookie".into()))?,
    );
    response.headers_mut().append(
        SET_COOKIE,
        HeaderValue::from_str(&remote_media_cookie_cleared(secure))
            .map_err(|_| AppError::Internal("failed to build session cookie".into()))?,
    );
    Ok(response)
}

/// The `Set-Cookie` that drops the session cookie, mirroring `session_cookie`'s
/// attributes so the browser matches and removes it.
fn remote_media_cookie(token: &str, secure: bool) -> String {
    let mut cookie = format!("{}={token}; Path=/api/; SameSite=Strict; HttpOnly", crate::auth::REMOTE_MEDIA_COOKIE);
    if secure {
        cookie.push_str("; Secure");
    }
    cookie
}

fn remote_media_cookie_cleared(secure: bool) -> String {
    let mut cookie = format!("{}=; Path=/api/; SameSite=Strict; Max-Age=0; HttpOnly", crate::auth::REMOTE_MEDIA_COOKIE);
    if secure {
        cookie.push_str("; Secure");
    }
    cookie
}

fn session_cookie_cleared(secure: bool) -> String {
    let mut cookie = "shiny_token=; Path=/; SameSite=Lax; Max-Age=0; HttpOnly".to_string();
    if secure {
        cookie.push_str("; Secure");
    }
    cookie
}

fn normalize_username(username: &str) -> String {
    username.trim().to_lowercase()
}

/// The uid this server runs as — the session's own OS account.
#[cfg(unix)]
fn session_uid() -> u32 {
    unsafe { libc::getuid() }
}
#[cfg(not(unix))]
fn session_uid() -> u32 {
    0
}

/// Listing OS accounts is a host capability: only the machine itself may
/// enumerate it — not the LAN, and not a client behind Iroh or Tailscale
/// Funnel (whose requests arrive from a loopback peer).
fn require_local(remote: &SocketAddr, headers: &HeaderMap) -> Result<(), AppError> {
    if crate::api::remote::is_local(remote, headers) {
        return Ok(());
    }
    Err(AppError::Unauthorized(
        "the Linux user list is only available from the local machine".into(),
    ))
}

/// The rate-limit bucket for a request's source. Every Iroh/Funnel request
/// arrives from 127.0.0.1, so tunnelled traffic gets a bucket of its own:
/// remote attempts must not be able to lock the local kiosk out of signing in.
fn limiter_source(remote: &SocketAddr, headers: &HeaderMap) -> String {
    if crate::api::remote::is_remote(headers) {
        "remote".into()
    } else {
        remote.ip().to_string()
    }
}

/// `GET /api/auth/sessions` — the desktops the login screen can start:
/// LiteAura first, then every other desktop installed on the machine
/// (`crates/liteaura-sessions`). Only the greeter offers a choice; any other
/// server answers with LiteAura alone.
pub async fn sessions(
    State(state): State<AppState>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    require_local(&remote, &headers)?;
    let mut list = vec![serde_json::json!({ "id": liteaura_sessions::LITEAURA, "name": "LiteAura" })];
    if state.config.greeter_mode {
        let found = tokio::task::spawn_blocking(|| {
            liteaura_sessions::list(&liteaura_sessions::dirs_from_env(), liteaura_sessions::x_available())
        })
        .await
        .unwrap_or_default();
        list.extend(found.into_iter().map(|s| {
            serde_json::json!({ "id": s.id, "name": s.name, "names": s.names, "kind": s.kind.as_str() })
        }));
    }
    Ok(Json(serde_json::json!({ "sessions": list })).into_response())
}

/// `GET /api/auth/unix-users` — the real Linux accounts the login picker can
/// offer. Empty (and `enabled: false`) unless Linux-user mode is on, so the
/// frontend can fall back to its stored profiles.
pub async fn unix_users(
    State(state): State<AppState>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    require_local(&remote, &headers)?;
    let enabled = state.config.linux_users;
    let mut users: Vec<serde_json::Value> = if enabled {
        crate::services::unix_user::list_human_users()
            .into_iter()
            .map(|u| {
                // The login screen dresses itself in the look each account
                // published from its own session (services::greeter_look).
                // Its profile picture travels with the look; it is sent on
                // its own so the look stays small.
                let mut look = if state.config.greeter_mode {
                    crate::services::greeter_look::read(&crate::services::greeter_look::dir(), &u.name, u.uid)
                } else {
                    None
                };
                let avatar = look.as_mut().and_then(|l| l.avatar.take());
                // A trophy a parent gave a child, shown under its name.
                let note = if state.config.greeter_mode {
                    let now = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs() as i64)
                        .unwrap_or(0);
                    crate::services::greeter_look::read_note(&crate::services::greeter_look::dir(), &u.name, 0, now)
                } else {
                    None
                };
                // A child always signs into LiteAura (shiny-auth enforces
                // it); the login screen hides the desktop picker for them.
                let child = state.config.greeter_mode
                    && crate::services::family::rules::rules_path(std::path::Path::new("/"), &u.name).exists();
                serde_json::json!({
                    "name": u.name,
                    "display_name": u.display_name(),
                    "uid": u.uid,
                    "look": look,
                    "avatar": avatar,
                    "note": note,
                    "child": child,
                })
            })
            .collect()
    } else {
        Vec::new()
    };
    // A session server can only sign in the account it runs as (see `login`),
    // so the picker must not offer anything else. The greeter is the opposite:
    // its whole job is to offer every account.
    if enabled && state.config.login_self_only && !state.config.greeter_mode {
        let uid = session_uid() as u64;
        users.retain(|u| u.get("uid").and_then(serde_json::Value::as_u64) == Some(uid));
    }
    // A session server has the accounts' own pictures in its database.
    if enabled && !state.config.greeter_mode {
        for user in &mut users {
            let name = user["name"].as_str().unwrap_or_default().to_string();
            let avatar: Option<String> = sqlx::query_scalar(
                "SELECT avatar FROM travelers WHERE unix_user = ?1 OR username = ?1 \
                 ORDER BY unix_user IS NULL LIMIT 1",
            )
            .bind(&name)
            .fetch_optional(&state.pool)
            .await
            .ok()
            .flatten()
            .flatten();
            user["avatar"] = serde_json::json!(avatar);
        }
    }
    Ok(Json(serde_json::json!({
        "enabled": enabled,
        "greeter": state.config.greeter_mode,
        "users": users,
    }))
    .into_response())
}

/// The kiosk web view *navigates* to the session bootstrap, so whatever body
/// comes back is what the screen shows. Every loopback failure therefore
/// redirects to the app instead of answering with a JSON error: a raw
/// `{"success":false,…}` body is not a usable kiosk screen, whereas `/` always
/// resolves to something — the durable cookie keeps the user signed in, and
/// without one the app shows its own login screen. A non-loopback caller still
/// gets a `401`, since that is API misuse rather than a kiosk boot.
fn app_redirect() -> Response {
    axum::response::Redirect::to("/").into_response()
}

/// `GET /api/auth/session?token=…` — the loopback-only kiosk auto-login.
///
/// The server's per-session token (written to `$XDG_RUNTIME_DIR`) is exchanged
/// for the account's durable `shiny_token` cookie and a redirect to the app. It
/// is rejected from any non-loopback peer, so it can never be used over Iroh or
/// the LAN — remote clients still log in with a password.
#[derive(Deserialize)]
pub struct SessionQuery {
    token: Option<String>,
}

pub async fn session_bootstrap(
    State(state): State<AppState>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<SessionQuery>,
) -> Result<Response, AppError> {
    if !crate::api::remote::is_local(&remote, &headers) {
        return Err(AppError::Unauthorized("this endpoint is local-only".into()));
    }
    if let Err(retry) = BOOTSTRAP_LIMITER.check(&remote.ip().to_string(), 10, Duration::from_secs(60))
    {
        tracing::warn!("kiosk bootstrap rate-limited ({retry}s); opening the app unauthenticated");
        return Ok(app_redirect());
    }
    let Some(user_id) = state.session.user_id.clone() else {
        tracing::warn!("no session account for this machine; opening the app unauthenticated");
        return Ok(app_redirect());
    };
    let provided = query.token.unwrap_or_default();
    // Validating and rotating in one step is also the single-use guard: the
    // redeemed token stops matching at the same instant, so a copy replayed
    // later — including a stale token read before a server restart — cannot
    // bootstrap a second time.
    if provided.is_empty() || state.session.consume_and_rotate(&provided).await.is_none() {
        tracing::warn!("stale or unknown kiosk bootstrap token; opening the app unauthenticated");
        return Ok(app_redirect());
    }

    // Ensure the account has a durable token, then hand it to the browser.
    let durable = Uuid::new_v4().to_string();
    sqlx::query(
        "UPDATE travelers SET auth_token = COALESCE(NULLIF(auth_token, ''), ?1), \
         updated_at = datetime('now') WHERE id = ?2",
    )
    .bind(&durable)
    .bind(&user_id)
    .execute(&state.pool)
    .await
    .map_err(AppError::Database)?;

    let token =
        sqlx::query_scalar::<_, Option<String>>("SELECT auth_token FROM travelers WHERE id = ?1")
            .bind(&user_id)
            .fetch_one(&state.pool)
            .await
            .map_err(AppError::Database)?
            .unwrap_or_default();

    let cookie = session_cookie(&token, request_is_https(&headers));
    let mut response = app_redirect();
    response.headers_mut().insert(
        SET_COOKIE,
        HeaderValue::from_str(&cookie)
            .map_err(|_| AppError::Internal("failed to build session cookie".into()))?,
    );
    Ok(response)
}

/// Resolve the traveler's Linux account and cache `unix_user`/`unix_uid`/
/// `unix_home` on the row. No-op when Linux-user mode is off or the account
/// doesn't exist in NSS.
async fn sync_unix_identity(state: &AppState, traveler: &mut Traveler) {
    if !state.config.linux_users {
        return;
    }
    let Some(name) = traveler
        .unix_user
        .as_deref()
        .or(traveler.username.as_deref())
    else {
        return;
    };
    let Some(user) = crate::services::unix_user::lookup_name(name).filter(|u| u.is_human()) else {
        return;
    };
    let changed = traveler.unix_user.as_deref() != Some(user.name.as_str())
        || traveler.unix_home.as_deref() != Some(user.home.as_str())
        || traveler.unix_uid != Some(user.uid as i64);
    if changed {
        let res = sqlx::query(
            "UPDATE travelers SET unix_user = ?1, unix_uid = ?2, unix_home = ?3, \
             updated_at = datetime('now') WHERE id = ?4",
        )
        .bind(&user.name)
        .bind(user.uid as i64)
        .bind(&user.home)
        .bind(&traveler.id)
        .execute(&state.pool)
        .await;
        if let Err(e) = res {
            tracing::warn!("Failed to cache Linux identity for {}: {}", traveler.id, e);
        }
    }
    traveler.unix_user = Some(user.name);
    traveler.unix_uid = Some(user.uid as i64);
    traveler.unix_home = Some(user.home);
}

/// Resolve the OS account named by the login form. Tries the typed value first
/// (NSS is case-sensitive) and then the normalized lowercase form.
fn resolve_os_user(input: &str, normalized: &str) -> Option<UnixUser> {
    crate::services::unix_user::lookup_name(input)
        .or_else(|| crate::services::unix_user::lookup_name(normalized))
        .filter(|u| u.is_human())
}

/// Find the Shiny account bound to a Linux user, provisioning one on first
/// PAM login. The account is keyed by `unix_user` (exact) and `username`
/// (normalized), so an account created earlier by a local registration is
/// adopted rather than duplicated.
async fn find_or_provision_linux_user(
    state: &AppState,
    user: &UnixUser,
) -> Result<Traveler, AppError> {
    let username = normalize_username(&user.name);

    if let Some(existing) = sqlx::query_as::<_, Traveler>(
        "SELECT * FROM travelers WHERE unix_user = ?1 OR username = ?2 LIMIT 1",
    )
    .bind(&user.name)
    .bind(&username)
    .fetch_optional(&state.pool)
    .await
    .map_err(AppError::Database)?
    {
        return Ok(existing);
    }

    let existing_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM travelers")
        .fetch_one(&state.pool)
        .await
        .unwrap_or(0);
    let is_first_user = existing_count == 0;

    let id = Uuid::new_v4().to_string();
    let email = format!("{username}@shiny.local");
    let name = user.display_name();

    sqlx::query(
        "INSERT INTO travelers \
         (id, name, email, password_hash, auth_token, username, avatar, \
          unix_user, unix_uid, unix_home, auth_source, is_admin, created_at, updated_at) \
         VALUES (?1, ?2, ?3, '!pam', NULL, ?4, NULL, ?5, ?6, ?7, 'pam', ?8, datetime('now'), datetime('now'))",
    )
    .bind(&id)
    .bind(&name)
    .bind(&email)
    .bind(&username)
    .bind(&user.name)
    .bind(user.uid as i64)
    .bind(&user.home)
    .bind(is_first_user as i64)
    .execute(&state.pool)
    .await
    .map_err(AppError::Database)?;

    tracing::info!(
        "Provisioned Shiny account for Linux user {} (uid {})",
        user.name,
        user.uid
    );

    // Give plugins a chance to provision per-user state (e.g. the Files home).
    state.plugins.notify_user_registered(&id).await;
    crate::services::ai_switch::seed_new_user(&state.pool, &id).await;

    sqlx::query_as::<_, Traveler>("SELECT * FROM travelers WHERE id = ?1")
        .bind(&id)
        .fetch_one(&state.pool)
        .await
        .map_err(AppError::Database)
}

/// The account of the Linux user this server runs as, created when missing.
///
/// A per-user server (`SHINY_LINUX_USERS`, not the login screen) belongs to
/// one account, which has just signed in on the machine's login screen. On
/// that account's first session the database is empty, so without this there
/// is nothing to bind the kiosk's boot token to and the app asks for the
/// password a second time. Returns the new account's id when one was created:
/// plugins are not loaded yet at this point, so the caller tells them once
/// they are (`notify_user_registered`).
pub async fn provision_session_account(state: &AppState) -> Option<String> {
    if !state.config.linux_users || state.config.greeter_mode {
        return None;
    }
    let uid = unsafe { libc::getuid() };
    let user = crate::services::unix_user::lookup_uid(uid)?;
    if !user.is_human() {
        return None;
    }
    let username = normalize_username(&user.name);
    let exists: Option<String> = sqlx::query_scalar(
        "SELECT id FROM travelers WHERE unix_user = ?1 OR username = ?2 LIMIT 1",
    )
    .bind(&user.name)
    .bind(&username)
    .fetch_optional(&state.pool)
    .await
    .ok()
    .flatten();
    if exists.is_some() {
        return None;
    }
    match find_or_provision_linux_user(state, &user).await {
        Ok(traveler) => Some(traveler.id),
        Err(error) => {
            tracing::warn!("could not create the account of {}: {error}", user.name);
            None
        }
    }
}

pub(crate) fn validate_username(username: &str) -> Result<(), AppError> {
    if username.len() < 2 {
        return Err(AppError::BadRequest("Username must be at least 2 characters".into()));
    }
    if username.len() > 32 {
        return Err(AppError::BadRequest("Username must be 32 characters or fewer".into()));
    }
    if !username
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(AppError::BadRequest(
            "Username may only contain letters, numbers, underscores, and hyphens".into(),
        ));
    }
    Ok(())
}

pub(crate) fn validate_avatar(avatar: &Option<String>, allow_empty: bool) -> Result<(), AppError> {
    if let Some(data) = avatar {
        if data.len() > 512_000 {
            return Err(AppError::BadRequest("Profile picture is too large".into()));
        }
        // Travelers may clear their avatar with an empty string; auth profile
        // updates require a real `data:image/...` value.
        if data.is_empty() && allow_empty {
            return Ok(());
        }
        if !data.starts_with("data:image/") {
            return Err(AppError::BadRequest("Invalid profile picture format".into()));
        }
    }
    Ok(())
}

pub async fn register(
    State(state): State<AppState>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<RegisterRequest>,
) -> Result<Response, AppError> {
    // Creating an account is done at the machine (or on its own network), never
    // through a tunnel: anyone who learns the Funnel URL or the Iroh link could
    // otherwise mint themselves a signed-in session.
    if crate::api::remote::is_remote(&headers) {
        return Ok(crate::api::remote::local_only_response(
            "accounts can only be created from the local machine",
        ));
    }
    // Account creation is unauthenticated and each call costs an Argon2 hash;
    // throttle per source address.
    if let Err(retry) = REGISTER_LIMITER.check(&remote.ip().to_string(), 5, Duration::from_secs(3600)) {
        return Ok(too_many_attempts(retry));
    }
    if state.config.linux_users {
        return Err(AppError::BadRequest(
            "This system signs in with Linux accounts; self-registration is disabled.".into(),
        ));
    }
    let username = normalize_username(&req.username);
    validate_username(&username)?;
    validate_avatar(&req.avatar, false)?;

    let existing = sqlx::query_scalar::<_, i64>(
        "SELECT COUNT(*) FROM travelers WHERE username = ?1",
    )
    .bind(&username)
    .fetch_one(&state.pool)
    .await
    .map_err(AppError::Database)?;

    if existing > 0 {
        return Err(AppError::BadRequest("Username already taken".into()));
    }

    let token = Uuid::new_v4().to_string();
    let traveler = Traveler::new(username.clone(), username.clone(), hash_password(&req.password)?);

    // One statement decides who is the admin: the first registered traveler,
    // so the Plugins UI is usable out of the box without ADMIN_TOKEN. Counting
    // in the INSERT itself is atomic — two first sign-ups racing each other
    // can no longer both (or neither) end up admin.
    let inserted = sqlx::query_scalar::<_, bool>(
        "INSERT INTO travelers (id, name, email, password_hash, auth_token, username, avatar, is_admin, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, (SELECT COUNT(*) = 0 FROM travelers), datetime('now'), datetime('now')) \
         RETURNING is_admin",
    )
    .bind(&traveler.id)
    .bind(&traveler.name)
    .bind(&traveler.email)
    .bind(&traveler.password_hash)
    .bind(&token)
    .bind(&username)
    .bind(&req.avatar)
    .fetch_one(&state.pool)
    .await;
    let is_first_user = match inserted {
        Ok(is_admin) => is_admin,
        // Lost a race for the same name against the check above.
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => {
            return Err(AppError::BadRequest("Username already taken".into()));
        }
        Err(e) => return Err(AppError::Database(e)),
    };

    let mut public = traveler.to_public();
    public.avatar = req.avatar;
    public.is_admin = is_first_user;

    // Give plugins a chance to provision per-user state for the new account.
    // The Files plugin creates the user's classic home folders here.
    state.plugins.notify_user_registered(&traveler.id).await;
    crate::services::ai_switch::seed_new_user(&state.pool, &traveler.id).await;

    session_response(token, public, request_is_https(&headers))
}

pub async fn login(
    State(state): State<AppState>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<LoginRequest>,
) -> Result<Response, AppError> {
    let input = req.username.trim().to_string();
    let username = normalize_username(&input);

    // Throttle before any password work. Per (source, account) first, then a
    // coarser per-source budget so one host cannot spray many accounts; each
    // Argon2 verify costs ~19 MiB, so this also removes the memory-DoS path.
    // The per-source budget goes first, so a flood of made-up usernames is cut
    // off before each one can add a key; and the key holds a bounded prefix of
    // the name, so an oversized username cannot grow the map either.
    let ip = limiter_source(&remote, &headers);
    if let Err(retry) = LOGIN_LIMITER.check(&format!("{ip}|*"), 40, Duration::from_secs(60)) {
        return Ok(too_many_attempts(retry));
    }
    let key_name: String = username.chars().take(64).collect();
    if let Err(retry) = LOGIN_LIMITER.check(&format!("{ip}|{key_name}"), 10, Duration::from_secs(60)) {
        return Ok(too_many_attempts(retry));
    }

    // Greeter mode: this server *is* the machine's login screen. There is no
    // Shiny account to sign into here — a verified password starts that
    // account's own session through the privileged helper, and the very next
    // thing the screen shows is that session's kiosk. No traveler row, no
    // cookie, nothing written to the database.
    if state.config.greeter_mode {
        let Some(user) = resolve_os_user(&input, &username) else {
            return Err(AppError::Unauthorized("Invalid username or password".into()));
        };
        return match crate::services::auth_helper::login_session(
            &state.config.auth_sock,
            &user.name,
            &req.password,
            req.session.as_deref(),
        )
        .await
        {
            LoginSessionOutcome::Started => Ok(Json(serde_json::json!({
                "session_starting": true,
                "user": user.name,
                "display_name": user.display_name(),
            }))
            .into_response()),
            LoginSessionOutcome::Denied => {
                Err(AppError::Unauthorized("Invalid username or password".into()))
            }
            LoginSessionOutcome::Unavailable => Err(AppError::Internal(
                "the sign-in helper is not available".into(),
            )),
            // The desktop picked on the login screen is gone (uninstalled
            // since the list was read): the screen says so by `code`.
            LoginSessionOutcome::BadSession => Ok((
                axum::http::StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "success": false,
                    "data": null,
                    "error": "That desktop is not installed",
                    "code": "invalid_session",
                })),
            )
                .into_response()),
            // A child's family rules: the login screen shows why by `code`.
            LoginSessionOutcome::Family(code) => Ok((
                axum::http::StatusCode::FORBIDDEN,
                Json(serde_json::json!({
                    "success": false,
                    "data": null,
                    "error": if code == "bedtime" { "It is bedtime" } else { "No time left today" },
                    "code": code,
                })),
            )
                .into_response()),
        };
    }

    // PAM path: when enabled, the real Linux password is authoritative. A
    // denial is final; only an unreachable helper falls back to the local hash.
    let mut os_user = None;
    if state.config.auth_enabled {
        if let Some(user) = resolve_os_user(&input, &username) {
            // This server runs as the session's own OS user and every plugin
            // (the Terminal's PTY included) executes as this process, so a
            // login for any other account would be served with *this* user's
            // privileges. Refuse it.
            if state.config.login_self_only && user.uid != session_uid() {
                tracing::warn!(
                    "refused PAM login for {} (uid {}) in a session running as uid {}",
                    user.name,
                    user.uid,
                    session_uid()
                );
                return Err(AppError::Unauthorized(
                    "This session signs in with the account it runs as.".into(),
                ));
            }
            match crate::services::auth_helper::verify(
                &state.config.auth_sock,
                &user.name,
                &req.password,
            )
            .await
            {
                VerifyOutcome::Ok => os_user = Some(user),
                VerifyOutcome::Denied => {
                    return Err(AppError::Unauthorized("Invalid username or password".into()));
                }
                VerifyOutcome::Unavailable => {
                    tracing::warn!("shiny-auth helper unavailable — trying the local hash");
                }
            }
        }
    }

    let mut traveler = if let Some(user) = &os_user {
        find_or_provision_linux_user(&state, user).await?
    } else {
        sqlx::query_as::<_, Traveler>(
            "SELECT * FROM travelers WHERE username = ?1",
        )
        .bind(&username)
        .fetch_optional(&state.pool)
        .await
        .map_err(AppError::Database)?
        .ok_or_else(|| AppError::Unauthorized("Invalid username or password".into()))?
    };

    // Check the stored hash only when PAM did not already vouch for the login.
    if os_user.is_none() {
        match verify_password(&traveler.password_hash, &req.password) {
            PasswordCheck::NoMatch => {
                return Err(AppError::Unauthorized("Invalid username or password".into()));
            }
            // Correct password against a legacy unsalted-SHA-256 hash: upgrade
            // the stored hash to Argon2id transparently.
            PasswordCheck::MatchNeedsRehash => {
                match hash_password(&req.password) {
                    Ok(argon_hash) => {
                        let res = sqlx::query(
                            "UPDATE travelers SET password_hash = ?1, updated_at = datetime('now') WHERE id = ?2",
                        )
                        .bind(&argon_hash)
                        .bind(&traveler.id)
                        .execute(&state.pool)
                        .await;
                        if let Err(e) = res {
                            tracing::warn!(
                                "Failed to upgrade password hash for user {}: {}",
                                traveler.id,
                                e
                            );
                        }
                    }
                    Err(e) => tracing::warn!("Failed to rehash legacy password: {e}"),
                }
            }
            PasswordCheck::Match => {}
        }
    }

    // Bind (or refresh) the real Linux account backing this login.
    sync_unix_identity(&state, &mut traveler).await;

    // From a remote screen: a session of its own, for this tab only, and no
    // durable cookie (an older one is dropped). See `auth::remote_sessions`.
    if !crate::api::remote::is_local(&remote, &headers) {
        let token = crate::auth::remote_sessions::global().open(&traveler.id);
        let mut response = Json(serde_json::json!({
            "token": token,
            "traveler": traveler.to_public(),
            "remote": true,
        }))
        .into_response();
        let secure = request_is_https(&headers);
        let clear = session_cookie_cleared(secure);
        response.headers_mut().insert(
            SET_COOKIE,
            HeaderValue::from_str(&clear)
                .map_err(|_| AppError::Internal("failed to build session cookie".into()))?,
        );
        // Media elements (music, video, photos) cannot send the tab's token:
        // they get this cookie, which counts only for their loads and ends
        // with the browser session. See `auth::remote_token`.
        response.headers_mut().append(
            SET_COOKIE,
            HeaderValue::from_str(&remote_media_cookie(&token, secure))
                .map_err(|_| AppError::Internal("failed to build session cookie".into()))?,
        );
        return Ok(response);
    }

    // Reuse the account's existing token when one is present so that logging
    // in from a second tab/device does NOT invalidate already-active sessions.
    // Previously every login minted a fresh token and overwrote this single
    // column, which silently kicked every other session back to the login
    // screen. The token is only minted on the very first login.
    let token = traveler
        .auth_token
        .clone()
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| Uuid::new_v4().to_string());

    sqlx::query("UPDATE travelers SET auth_token = ?1, updated_at = datetime('now') WHERE id = ?2")
        .bind(&token)
        .bind(&traveler.id)
        .execute(&state.pool)
        .await
        .map_err(AppError::Database)?;

    session_response(token, traveler.to_public(), request_is_https(&headers))
}

static VERIFY_LIMITER: std::sync::LazyLock<RateLimiter> =
    std::sync::LazyLock::new(RateLimiter::new);

#[derive(Debug, serde::Deserialize)]
pub struct VerifyPasswordRequest {
    pub password: String,
}

/// `POST /api/auth/verify-password` — does `password` match the signed-in
/// account's own login password?
///
/// For features that protect data with the user's password (the Browser's
/// password vault): they must not trust a password the client merely claims
/// is the login one. A PAM account is checked by the `shiny-auth` helper, a
/// local one against its stored hash; nothing is written and no session is
/// touched. Throttled per account like `login`, since each check costs an
/// Argon2 verify or a PAM round-trip.
pub async fn verify_password_route(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
    Json(req): Json<VerifyPasswordRequest>,
) -> Result<Response, AppError> {
    match check_account_password(&state, &traveler, &req.password).await? {
        Some(valid) => Ok(Json(serde_json::json!({ "success": true, "data": { "valid": valid }, "error": null }))
            .into_response()),
        None => Ok(too_many_attempts_now()),
    }
}

/// The throttled answer for too many password checks in a minute.
fn too_many_attempts_now() -> Response {
    too_many_attempts(60)
}

/// Check the signed-in account's own password (PAM through `shiny-auth`, or
/// the stored hash), throttled per account: `None` when there were too many
/// tries in the last minute. Shared by the password check and the lock screen.
pub async fn check_account_password(
    state: &AppState,
    traveler: &Traveler,
    password: &str,
) -> Result<Option<bool>, AppError> {
    if VERIFY_LIMITER.check(&traveler.id, 10, Duration::from_secs(60)).is_err() {
        return Ok(None);
    }
    let valid = if traveler.password_hash == "!pam" {
        let Some(user) = traveler.unix_user.as_deref().filter(|u| !u.is_empty()) else {
            return Err(AppError::Internal("this account has no Linux user bound".into()));
        };
        match crate::services::auth_helper::verify(&state.config.auth_sock, user, password)
            .await
        {
            VerifyOutcome::Ok => true,
            VerifyOutcome::Denied => false,
            VerifyOutcome::Unavailable => {
                return Err(AppError::Internal("the sign-in helper is not available".into()));
            }
        }
    } else {
        !matches!(verify_password(&traveler.password_hash, password), PasswordCheck::NoMatch)
    };
    Ok(Some(valid))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argon2_hash_round_trips() {
        let stored = hash_password("correct horse battery staple").expect("hash");
        assert!(stored.starts_with("$argon2"), "PHC string expected: {stored}");
        assert!(matches!(
            verify_password(&stored, "correct horse battery staple"),
            PasswordCheck::Match
        ));
        assert!(matches!(
            verify_password(&stored, "wrong password"),
            PasswordCheck::NoMatch
        ));
    }

    #[test]
    fn argon2_hashes_are_salted() {
        let a = hash_password("same password").expect("hash a");
        let b = hash_password("same password").expect("hash b");
        assert_ne!(a, b, "each hash must use a fresh salt");
    }

    #[test]
    fn legacy_sha256_hash_is_detected_for_rehash() {
        let legacy = legacy_hash_password("old-secret");
        assert_eq!(legacy.len(), 64, "hex sha-256");
        assert!(matches!(
            verify_password(&legacy, "old-secret"),
            PasswordCheck::MatchNeedsRehash
        ));
        assert!(matches!(
            verify_password(&legacy, "not-the-password"),
            PasswordCheck::NoMatch
        ));
    }

    #[test]
    fn malformed_argon2_string_is_rejected() {
        assert!(matches!(
            verify_password("$argon2id$not-a-real-hash", "x"),
            PasswordCheck::NoMatch
        ));
    }
}

/// `PUT /api/greeter-look` — publish the look this account picked (theme,
/// accent, gradient, motion, profile picture) for the machine's login screen.
///
/// Only a session server bound to its Linux account publishes, and only for
/// the account it runs as: the traveler must be that account. Anywhere else
/// (the greeter itself, a dev server, a remote app account) it answers
/// `published: false` and writes nothing.
pub async fn publish_greeter_look(
    State(state): State<AppState>,
    Extension(traveler): Extension<crate::models::Traveler>,
    Json(look): Json<crate::services::greeter_look::Look>,
) -> Result<Json<serde_json::Value>, AppError> {
    let published = if state.config.linux_users && !state.config.greeter_mode {
        let uid = session_uid();
        match crate::services::unix_user::lookup_uid(uid) {
            Some(user)
                if traveler.unix_user.as_deref() == Some(user.name.as_str())
                    || traveler.unix_uid == Some(i64::from(uid)) =>
            {
                tokio::task::spawn_blocking(move || {
                    crate::services::greeter_look::publish(
                        &crate::services::greeter_look::dir(),
                        &user.name,
                        &look,
                    )
                })
                .await
                .map_err(|e| AppError::Internal(e.to_string()))?
                .unwrap_or_else(|e| {
                    tracing::debug!("greeter look not published: {e}");
                    false
                })
            }
            _ => false,
        }
    } else {
        false
    };
    Ok(Json(serde_json::json!({ "success": true, "published": published })))
}
