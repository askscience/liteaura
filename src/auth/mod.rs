pub mod remote_sessions;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::{Body, HttpBody};
use axum::extract::{State, Request};
use axum::middleware::Next;
use axum::response::Response;
use axum::http::{HeaderValue, StatusCode};
use bytes::Bytes;
use http::header::AUTHORIZATION;
use sqlx::SqlitePool;

use crate::api::AppState;
use crate::config::Config;
use crate::models::Traveler;

/// A per-session shared secret that lets the **local** kiosk (and the
/// server-mode window) authenticate without a password. It is written to a 0600
/// file in the user's runtime dir at startup and accepted **only from
/// loopback**, so it can never be used over Iroh or the LAN. The web login is
/// untouched — remote clients still present a real password.
///
/// The token is single-use: a successful `/api/auth/session` bootstrap rotates
/// it and rewrites the file, so a token recovered from argv, logs or browser
/// history is already dead by the time an attacker tries it. Rotation *is* the
/// single-use guarantee — there is no separate "already redeemed" flag, because
/// a flag would also reject the replacement token, and a kiosk relaunched inside
/// the same server process (a Server-mode round trip, a crashed shell) has
/// nothing else to bootstrap with.
#[derive(Clone, Default)]
pub struct SessionAuth {
    pub user_id: Option<String>,
    token: Arc<tokio::sync::RwLock<String>>,
    token_file: Option<PathBuf>,
}

impl SessionAuth {
    /// Constant-time comparison of a presented token against the live secret.
    /// Does not consume it: this is the auth-middleware path, which must keep
    /// accepting the token for the whole life of the kiosk session.
    pub async fn matches(&self, presented: &str) -> bool {
        let token = self.token.read().await;
        constant_time_eq(presented.as_bytes(), token.as_bytes())
    }

    /// Check `presented` against the live secret and rotate it, in one critical
    /// section. Returns the replacement token (also persisted, so the next kiosk
    /// launch can bootstrap too), or `None` when `presented` is not the live
    /// secret — which covers both a replay of a redeemed token and a stale token
    /// read before a server restart, with no check-then-act window in between.
    pub async fn consume_and_rotate(&self, presented: &str) -> Option<String> {
        let new_token = uuid::Uuid::new_v4().to_string();
        {
            let mut guard = self.token.write().await;
            if !constant_time_eq(presented.as_bytes(), guard.as_bytes()) {
                return None;
            }
            *guard = new_token.clone();
        }
        if let Some(path) = &self.token_file {
            if let Err(e) = write_secret(path, &new_token) {
                tracing::warn!("could not rewrite rotated session token: {e}");
            }
        }
        Some(new_token)
    }
}

/// Length-checked byte comparison that does not early-exit on the first
/// mismatch. Used for the local session secret.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Build the session token and bind it to the account of the OS user running
/// the server.
pub async fn init_session(pool: &SqlitePool, config: &Config) -> SessionAuth {
    let token = uuid::Uuid::new_v4().to_string();
    let user_id = session_user_id(pool).await;
    let token_file = if user_id.is_some() {
        session_token_path(config)
    } else {
        None
    };
    if let Some(path) = &token_file {
        match write_secret(path, &token) {
            Ok(()) => tracing::info!("session token written to {}", path.display()),
            Err(e) => tracing::warn!("could not write session token: {e}"),
        }
    }
    SessionAuth {
        user_id,
        token: Arc::new(tokio::sync::RwLock::new(token)),
        token_file,
    }
}

fn session_token_path(config: &Config) -> Option<PathBuf> {
    if let Some(p) = config
        .session_token_file
        .as_ref()
        .filter(|p| !p.trim().is_empty())
    {
        return Some(PathBuf::from(p));
    }
    std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|d| !d.is_empty())
        .map(|d| PathBuf::from(d).join("shiny-session-token"))
}

fn write_secret(path: &Path, value: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(value.as_bytes())
}

/// The Shiny account bound to the OS user running this server, if any.
#[cfg(target_os = "linux")]
async fn session_user_id(pool: &SqlitePool) -> Option<String> {
    let uid = unsafe { libc::getuid() };
    let user = crate::services::unix_user::lookup_uid(uid)?;
    if !user.is_human() {
        return None;
    }
    let normalized = user.name.to_lowercase();
    sqlx::query_scalar::<_, String>(
        "SELECT id FROM travelers WHERE unix_user = ?1 OR username = ?2 LIMIT 1",
    )
    .bind(&user.name)
    .bind(&normalized)
    .fetch_optional(pool)
    .await
    .ok()
    .flatten()
}

#[cfg(not(target_os = "linux"))]
async fn session_user_id(_pool: &SqlitePool) -> Option<String> {
    None
}

pub(crate) fn is_loopback<B>(req: &Request<B>) -> bool {
    req.extensions()
        .get::<axum::extract::ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip().is_loopback())
        .unwrap_or(false)
}

/// The signed-in account a request's credentials name: its Bearer token,
/// then its `shiny_token` cookie, then (only for a `local` request) the kiosk's
/// session token. Shared by the auth middleware and routes that also accept
/// other credentials (`/api/notify` takes a plugin's host token too).
pub async fn resolve_traveler(
    state: &AppState,
    headers: &axum::http::HeaderMap,
    local: bool,
) -> Result<Option<Traveler>, StatusCode> {
    let auth_header = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|v| v.to_string());

    let cookie_token = headers
        .get(axum::http::header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(extract_session_cookie);

    // A remote screen (a tunnel, the LAN) is let in only with a session of its
    // own, opened with the password (`remote_sessions`): never with the
    // machine's durable token, nor a cookie left from an older sign-in.
    if !local {
        let Some(id) = remote_token(headers).and_then(|t| remote_sessions::global().check(&t)) else {
            return Ok(None);
        };
        return sqlx::query_as::<_, Traveler>("SELECT * FROM travelers WHERE id = ?1")
            .bind(id)
            .fetch_optional(&state.pool)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR);
    }

    // Try the Bearer token first, then the `shiny_token` session cookie. A
    // valid cookie rescues a request whose localStorage token has gone stale,
    // and keeps a user signed in across page reloads.
    let mut traveler = None;
    for candidate in [auth_header.as_ref(), cookie_token.as_ref()]
        .into_iter()
        .flatten()
    {
        match sqlx::query_as::<_, Traveler>("SELECT * FROM travelers WHERE auth_token = ?1")
            .bind(candidate)
            .fetch_optional(&state.pool)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        {
            Some(t) => {
                traveler = Some(t);
                break;
            }
            None => continue,
        }
    }

    // The loopback-only session token: the local kiosk's auto-trust. Never valid
    // from elsewhere, and compared in constant time.
    if traveler.is_none() {
        if let Some(user_id) = state.session.user_id.as_deref() {
            let presented = auth_header.as_deref().or(cookie_token.as_deref());
            let valid = match presented {
                Some(p) => state.session.matches(p).await,
                None => false,
            };
            if valid && local {
                traveler = sqlx::query_as::<_, Traveler>("SELECT * FROM travelers WHERE id = ?1")
                    .bind(user_id)
                    .fetch_optional(&state.pool)
                    .await
                    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            }
        }
    }
    Ok(traveler)
}

pub async fn auth_middleware<B>(
    State(state): State<AppState>,
    req: Request<B>,
    next: Next,
) -> Result<Response, StatusCode>
where
    B: HttpBody<Data = Bytes> + Send + 'static,
    B::Error: Into<Box<dyn std::error::Error + Send + Sync>>,
{
    let local = is_loopback(&req) && !crate::api::remote::is_remote(req.headers());
    let traveler = resolve_traveler(&state, req.headers(), local).await?;

    let traveler = traveler.ok_or(StatusCode::UNAUTHORIZED)?;

    let user_id = traveler.id.clone();
    // Resolve the bound Linux account once, before the identity is moved into
    // request extensions, so plugins get the real home as headers.
    let os_identity = state.os_identity_for(&traveler);

    let mut req = req.map(Body::new);
    {
        // Portable identity for plugin route handlers (they can't reference
        // the core `Traveler` type). Hand the id over as request headers:
        // `http::Extensions` keys by `TypeId`, and each plugin statically
        // links its own copy of the SDK, so a `UserId` inserted here has a
        // different `TypeId` than the one the plugin looks up. Header names
        // are matched by string comparison and cross the dlopen boundary.
        //
        // OS identity headers are stripped unconditionally first: a
        // client-supplied `x-shiny-os-home` must never survive when core did
        // not resolve an OS account (e.g. linux_users=false). Leaving them in
        // place let any authenticated user point the Files plugin's sandbox
        // root at `/`.
        {
            let headers = req.headers_mut();
            headers.remove(shiny_plugin_sdk::routes::OS_USER_HEADER);
            headers.remove(shiny_plugin_sdk::routes::OS_HOME_HEADER);
            headers.remove(shiny_plugin_sdk::routes::OS_UID_HEADER);
        }

        if let Ok(value) = HeaderValue::from_str(&user_id) {
            let headers = req.headers_mut();
            headers.insert(shiny_plugin_sdk::routes::USER_ID_HEADER, value.clone());
            headers.insert(shiny_plugin_sdk::routes::TRAVELER_ID_HEADER, value);
        }

        if let Some(os) = &os_identity {
            let headers = req.headers_mut();
            if let Ok(v) = HeaderValue::from_str(&os.name) {
                headers.insert(shiny_plugin_sdk::routes::OS_USER_HEADER, v);
            }
            if let Ok(v) = HeaderValue::from_str(&os.home) {
                headers.insert(shiny_plugin_sdk::routes::OS_HOME_HEADER, v);
            }
            if let Ok(v) = HeaderValue::from_str(&os.uid.to_string()) {
                headers.insert(shiny_plugin_sdk::routes::OS_UID_HEADER, v);
            }
        }

        let extensions = req.extensions_mut();
        extensions.insert(shiny_plugin_sdk::routes::UserId(user_id.clone()));
        extensions.insert(shiny_plugin_sdk::routes::TravelerId(user_id));
        extensions.insert(traveler);
    }

    Ok(next.run(req).await)
}

/// Extract the `shiny_token` value from a raw `Cookie` header, if present.
fn extract_session_cookie(cookie_header: &str) -> Option<String> {
    cookie_value(cookie_header, "shiny_token")
}

fn cookie_value(cookie_header: &str, wanted: &str) -> Option<String> {
    cookie_header.split(';').find_map(|part| {
        let (name, value) = part.trim().split_once('=')?;
        (name == wanted && !value.is_empty()).then(|| value.to_string())
    })
}

/// The cookie that carries a remote screen's session for media elements.
pub const REMOTE_MEDIA_COOKIE: &str = "shiny_media";

/// The remote session a request names: its Bearer token, or, for a load by
/// an `<audio>`, `<video>` or `<img>` element (which cannot send headers),
/// the remote media cookie. `Sec-Fetch-Dest` is set by the browser and
/// cannot be forged by a page, so the cookie never authorises a `fetch` or
/// a form: those still need the tab's own token.
pub fn remote_token(headers: &axum::http::HeaderMap) -> Option<String> {
    let bearer = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|t| !t.is_empty());
    if let Some(t) = bearer {
        return Some(t.to_string());
    }
    let media = headers
        .get("sec-fetch-dest")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|d| matches!(d, "audio" | "video" | "image" | "track"));
    if !media {
        return None;
    }
    headers
        .get(axum::http::header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|c| cookie_value(c, REMOTE_MEDIA_COOKIE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_remote_media_cookie_only_counts_for_media_elements() {
        use axum::http::{HeaderMap, HeaderValue};
        let mut h = HeaderMap::new();
        h.insert(axum::http::header::COOKIE, HeaderValue::from_static("a=1; shiny_media=tok; shiny_token=old"));
        assert_eq!(remote_token(&h), None, "a fetch carries no media destination");
        h.insert("sec-fetch-dest", HeaderValue::from_static("empty"));
        assert_eq!(remote_token(&h), None);
        for dest in ["audio", "video", "image"] {
            h.insert("sec-fetch-dest", HeaderValue::from_str(dest).unwrap());
            assert_eq!(remote_token(&h).as_deref(), Some("tok"));
        }
        h.insert(AUTHORIZATION, HeaderValue::from_static("Bearer tab"));
        assert_eq!(remote_token(&h).as_deref(), Some("tab"), "the tab's own token wins");
    }

    fn session_with(token: &str) -> SessionAuth {
        SessionAuth {
            user_id: Some("traveler-1".into()),
            token: Arc::new(tokio::sync::RwLock::new(token.to_string())),
            token_file: None,
        }
    }

    #[tokio::test]
    async fn redemption_rotates_the_secret() {
        let session = session_with("first");
        let rotated = session.consume_and_rotate("first").await.expect("redeemed");
        assert_ne!(rotated, "first");
        assert!(session.matches(&rotated).await);
        assert!(!session.matches("first").await);
    }

    /// The kiosk hands the server a single-use token, but it can be relaunched
    /// inside one server process (Server mode round trip, a restarted shell).
    /// Rotation replaces the secret rather than forbidding redemption outright,
    /// so the replacement has to work — otherwise every relaunch had no way to
    /// log in and the shell fell back to the app with no session.
    #[tokio::test]
    async fn a_relaunched_kiosk_bootstraps_with_the_rotated_token() {
        let session = session_with("first");
        let first = session.consume_and_rotate("first").await;
        let first = first.expect("first redemption");
        let second = session.consume_and_rotate(&first).await;
        let second = second.expect("second redemption");
        assert!(!session.matches(&first).await);
        assert!(session.matches(&second).await);
    }

    /// Single-use still holds: rotation is what makes a redeemed token dead, so
    /// a copy recovered from argv, logs or history cannot bootstrap again.
    #[tokio::test]
    async fn a_redeemed_token_cannot_be_replayed() {
        let session = session_with("first");
        session.consume_and_rotate("first").await.expect("redeemed");
        assert!(session.consume_and_rotate("first").await.is_none());
    }

    /// A token read from the file before the server restarted is simply unknown.
    #[tokio::test]
    async fn a_stale_token_is_rejected() {
        let session = session_with("current");
        assert!(session.consume_and_rotate("stale").await.is_none());
        // A rejected guess must leave the live secret untouched.
        assert!(session.matches("current").await);
    }

    /// The auth middleware reads the secret for every request, so `matches` must
    /// leave it usable for the whole kiosk session.
    #[tokio::test]
    async fn matches_does_not_consume() {
        let session = session_with("live");
        for _ in 0..5 {
            assert!(session.matches("live").await);
        }
    }
}
