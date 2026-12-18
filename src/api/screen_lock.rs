//! `/api/screen-lock`: the lock screen, held by the server
//! (`services::screen_lock`). The page locks and unlocks through here, and
//! [`screen_lock_gate`] answers `423 locked` to anything else a locked screen
//! asks for, so reloading the page no longer opens the desktop.

use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::json;

use crate::api::AppState;
use crate::models::Traveler;
use crate::services::screen_lock::{self, Screen};

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn locked_response() -> Response {
    (
        StatusCode::LOCKED,
        Json(json!({ "success": false, "code": "locked", "error": "The screen is locked", "data": null })),
    )
        .into_response()
}

/// Which screen a request comes from, set by the gate for the handlers: the
/// machine's own, or the remote session its token names.
fn screen_of(req: &Request) -> Screen {
    let local = crate::auth::is_loopback(req) && !crate::api::remote::is_remote(req.headers());
    if local {
        return Screen::local();
    }
    let token = crate::auth::remote_token(req.headers()).unwrap_or_default();
    Screen::remote(&token)
}

/// Runs after the sign-in check: a locked screen may only reach the lock.
pub async fn screen_lock_gate(mut req: Request, next: Next) -> Response {
    let screen = screen_of(&req);
    req.extensions_mut().insert(screen.clone());
    if screen_lock::global().blocks(&screen)
        && !screen_lock::allowed_while_locked(req.method().as_str(), req.uri().path())
    {
        return locked_response();
    }
    next.run(req).await
}

fn state_json(screen: &Screen) -> serde_json::Value {
    match screen_lock::global().get(screen) {
        Some(l) => json!({ "locked": true, "password": l.password, "since": l.since }),
        None => json!({ "locked": false }),
    }
}

/// `GET /api/screen-lock`: is this screen locked?
pub async fn status(Extension(screen): Extension<Screen>) -> Response {
    Json(json!({ "success": true, "data": state_json(&screen) })).into_response()
}

#[derive(Deserialize)]
pub struct LockBody {
    #[serde(default)]
    pub password: bool,
}

/// `POST /api/screen-lock` `{password}`: lock this screen.
pub async fn lock(Extension(screen): Extension<Screen>, Json(body): Json<LockBody>) -> Response {
    screen_lock::global().lock(&screen, body.password, now());
    Json(json!({ "success": true, "data": state_json(&screen) })).into_response()
}

#[derive(Deserialize)]
pub struct UnlockBody {
    #[serde(default)]
    pub password: String,
}

/// `POST /api/screen-lock/unlock` `{password}`: the password is checked when
/// the lock asks for it. A screen that is not locked is simply unlocked.
pub async fn unlock(
    State(state): State<AppState>,
    Extension(traveler): Extension<Traveler>,
    Extension(screen): Extension<Screen>,
    Json(body): Json<UnlockBody>,
) -> Response {
    let lock = screen_lock::global().get(&screen);
    if lock.is_some_and(|l| l.password) {
        match crate::api::auth::check_account_password(&state, &traveler, &body.password).await {
            Ok(Some(true)) => {}
            Ok(Some(false)) => {
                return Json(json!({ "success": true, "data": { "unlocked": false } })).into_response();
            }
            Ok(None) => {
                return (
                    StatusCode::TOO_MANY_REQUESTS,
                    Json(json!({ "success": false, "code": "too_many", "error": "Too many attempts, wait a minute", "data": null })),
                )
                    .into_response();
            }
            Err(e) => return e.into_response(),
        }
    }
    screen_lock::global().unlock(&screen);
    Json(json!({ "success": true, "data": { "unlocked": true } })).into_response()
}
