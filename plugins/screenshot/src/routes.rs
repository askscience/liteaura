//! Screenshot REST routes (the window's and the top-bar module's API). Thin
//! wrappers over [`crate::store`], [`crate::grab`] and [`crate::clipboard`].

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{FromRequest, Request};
use axum::http::header::{CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE};
use axum::response::Response;
use serde::Deserialize;
use serde_json::{json, Value as Json};

use shiny_plugin_sdk::errors::AppError;
use shiny_plugin_sdk::routes::{bridged_route, is_remote_request, ok, os_home_from_request, take_path, take_query, user_id, RouteHandler};
use shiny_plugin_sdk::services::PluginCtx;

use crate::{clipboard, grab, store, Rect};

pub fn handle(ctx: &Arc<PluginCtx>, tag: &str) -> Option<RouteHandler> {
    let ctx = ctx.clone();
    Some(match tag {
        "status" => status(),
        "shots_list" => shots_list(ctx),
        "capture" => capture(ctx),
        "shot_get" => shot_get(ctx),
        "shot_update" => shot_update(ctx),
        "shot_delete" => shot_delete(ctx),
        "shot_region" => shot_region(ctx),
        "shot_original" => shot_file(ctx, FileKind::Original),
        "shot_image" => shot_file(ctx, FileKind::Rendered),
        "shot_thumb" => shot_file(ctx, FileKind::Thumb),
        "shot_save" => shot_save(ctx),
        "shot_copy" => shot_copy(ctx),
        _ => return None,
    })
}

/// The caller's home: the real OS home when core bound them to an account.
pub fn home(req: &Request) -> PathBuf {
    os_home_from_request(req)
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

/// Reading the screen (and the machine's clipboard) is for the machine
/// itself, like Capture's recording: a remote client sees the history only.
fn local_only(req: &Request) -> Result<(), AppError> {
    if is_remote_request(req) {
        return Err(AppError::BadRequest("screenshots can only be taken on the machine itself".into()));
    }
    Ok(())
}

async fn json_body<T: serde::de::DeserializeOwned + Default>(req: Request) -> Result<T, AppError> {
    let bytes = axum::body::to_bytes(req.into_body(), 4 * 1024 * 1024)
        .await
        .map_err(|_| AppError::BadRequest("the request is too large".into()))?;
    if bytes.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(T::default());
    }
    serde_json::from_slice(&bytes).map_err(|e| AppError::BadRequest(format!("invalid JSON body: {e}")))
}

/// What the window needs to know before offering a capture.
pub fn status_json(home: &std::path::Path) -> Json {
    let supported = grab::available();
    let screen = if supported { grab::screen_size().ok() } else { None };
    let save_dir = store::default_save_dir(home);
    json!({
        "supported": supported && screen.is_some(),
        "session": grab::session_type(),
        "display": grab::display_label(),
        "screen": screen.map(|(w, h)| json!({ "width": w, "height": h })),
        "clipboard": clipboard::available(),
        "save_dir": save_dir,
        "save_dir_home": store::home_relative(home, &save_dir),
        "message": if supported && screen.is_some() { Json::Null } else { json!(grab::UNSUPPORTED) },
    })
}

/* ── GET /api/screenshot/status ─────────────────────────────── */

fn status() -> RouteHandler {
    bridged_route(move |req: Request| async move {
        user_id(&req)?;
        let mut v = status_json(&home(&req));
        v["remote"] = json!(is_remote_request(&req));
        Ok(ok(v))
    })
}

/* ── GET /api/screenshot/shots ──────────────────────────────── */

fn shots_list(ctx: Arc<PluginCtx>) -> RouteHandler {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Q {
        limit: Option<usize>,
    }
    bridged_route(move |req: Request| {
        let ctx = ctx.clone();
        async move {
            let uid = user_id(&req)?;
            let home = home(&req);
            let (q, _req) = take_query::<Q>(req).await?;
            let shots = store::list(ctx.db(), &uid, q.limit.unwrap_or(store::HISTORY_CAP))?;
            let list: Vec<Json> = shots.iter().map(|s| s.to_json(&home)).collect();
            Ok(ok(json!({ "shots": list, "count": list.len() })))
        }
    })
}

/* ── POST /api/screenshot/capture ───────────────────────────── */

#[derive(Deserialize, Default)]
#[serde(default)]
struct CaptureBody {
    /// full | region | window
    mode: Option<String>,
    /// Screen pixels. A window shot needs it; a region shot without it is the
    /// frozen full screen the region is chosen on (then `/region`).
    rect: Option<Json>,
    /// The window's title (a window shot).
    title: Option<String>,
    /// The assistant asked for it (the user confirmed on screen).
    by_assistant: Option<bool>,
}

fn capture(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let ctx = ctx.clone();
        async move {
            let uid = user_id(&req)?;
            local_only(&req)?;
            let home = home(&req);
            let b: CaptureBody = json_body(req).await?;
            let mode = b.mode.unwrap_or_else(|| "full".into());
            if !store::MODES.contains(&mode.as_str()) {
                return Err(AppError::BadRequest("mode must be full, region or window".into()));
            }
            let rect = b.rect.as_ref().and_then(Rect::from_json);
            if mode == "window" && rect.is_none() {
                return Err(AppError::BadRequest("a window shot needs the window's rect".into()));
            }
            let want = if mode == "full" { None } else { rect };
            let img = grab::grab(want).map_err(AppError::BadRequest)?;
            let shot = store::create(
                ctx.db(),
                &uid,
                &home,
                &img,
                &mode,
                b.title.as_deref().unwrap_or(""),
                b.by_assistant.unwrap_or(false),
            )?;
            Ok(ok(shot.to_json(&home)))
        }
    })
}

/* ── /api/screenshot/shots/:id ──────────────────────────────── */

fn shot_get(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let ctx = ctx.clone();
        async move {
            let uid = user_id(&req)?;
            let id = take_path(&req)?;
            let home = home(&req);
            Ok(ok(store::get(ctx.db(), &uid, &id)?.to_json(&home)))
        }
    })
}

fn shot_update(ctx: Arc<PluginCtx>) -> RouteHandler {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Body {
        items: Option<Vec<Json>>,
        /// `{x, y, w, h}`, or null / omitted for no crop.
        crop: Option<Json>,
    }
    bridged_route(move |req: Request| {
        let ctx = ctx.clone();
        async move {
            let uid = user_id(&req)?;
            let id = take_path(&req)?;
            let home = home(&req);
            let axum::Json(b) = axum::Json::<Body>::from_request(req, &())
                .await
                .map_err(|e| AppError::BadRequest(format!("invalid JSON body: {e}")))?;
            let current = store::get(ctx.db(), &uid, &id)?;
            let items = b.items.unwrap_or(current.items);
            let crop = b.crop.as_ref().and_then(Rect::from_json);
            Ok(ok(store::set_edit(ctx.db(), &uid, &home, &id, &items, crop)?.to_json(&home)))
        }
    })
}

fn shot_delete(ctx: Arc<PluginCtx>) -> RouteHandler {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Q {
        with_saved: Option<String>,
    }
    bridged_route(move |req: Request| {
        let ctx = ctx.clone();
        async move {
            let uid = user_id(&req)?;
            let id = take_path(&req)?;
            let home = home(&req);
            let (q, _req) = take_query::<Q>(req).await?;
            let with_saved = matches!(q.with_saved.as_deref(), Some("1" | "true" | "yes"));
            let shot = store::delete(ctx.db(), &uid, &home, &id, with_saved)?;
            Ok(ok(json!({ "deleted": true, "id": shot.id })))
        }
    })
}

/* ── POST /api/screenshot/shots/:id/region ──────────────────── */

fn shot_region(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let ctx = ctx.clone();
        async move {
            let uid = user_id(&req)?;
            let id = take_path(&req)?;
            let home = home(&req);
            let b: Json = json_body(req).await?;
            let r = Rect::from_json(&b).ok_or_else(|| AppError::BadRequest("x, y, w and h required".into()))?;
            Ok(ok(store::crop_original(ctx.db(), &uid, &home, &id, r, "region")?.to_json(&home)))
        }
    })
}

/* ── Pictures ───────────────────────────────────────────────── */

#[derive(Clone, Copy)]
enum FileKind {
    Original,
    Rendered,
    Thumb,
}

fn shot_file(ctx: Arc<PluginCtx>, kind: FileKind) -> RouteHandler {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Q {
        download: Option<String>,
    }
    bridged_route(move |req: Request| {
        let ctx = ctx.clone();
        async move {
            let uid = user_id(&req)?;
            let id = take_path(&req)?;
            let home = home(&req);
            let (q, _req) = take_query::<Q>(req).await?;
            let shot = store::get(ctx.db(), &uid, &id)?;
            let (mime, bytes) = match kind {
                FileKind::Original => (
                    "image/png",
                    std::fs::read(store::original_path(&home, &uid, &id)?)
                        .map_err(|_| AppError::NotFound("the screenshot file is missing".into()))?,
                ),
                FileKind::Thumb => {
                    let p = store::thumb_path(&home, &uid, &id)?;
                    match std::fs::read(&p) {
                        Ok(b) => ("image/jpeg", b),
                        // A missing thumbnail: the full picture still works.
                        Err(_) => ("image/png", store::render_png(&home, &uid, &shot)?),
                    }
                }
                FileKind::Rendered => ("image/png", store::render_png(&home, &uid, &shot)?),
            };
            let mut r = Response::builder()
                .header(CONTENT_TYPE, mime)
                .header(CACHE_CONTROL, "private, no-cache")
                .header("x-content-type-options", "nosniff");
            if q.download.is_some() {
                let name = store::default_file_name(chrono::Local::now());
                r = r.header(CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\""));
            }
            r.body(axum::body::Body::from(bytes))
                .map_err(|e| AppError::Internal(format!("picture: {e}")))
        }
    })
}

/* ── POST /api/screenshot/shots/:id/save ────────────────────── */

fn shot_save(ctx: Arc<PluginCtx>) -> RouteHandler {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Body {
        folder: Option<String>,
        name: Option<String>,
    }
    bridged_route(move |req: Request| {
        let ctx = ctx.clone();
        async move {
            let uid = user_id(&req)?;
            let id = take_path(&req)?;
            let home = home(&req);
            let b: Body = json_body(req).await?;
            let (shot, path, skipped) = store::save(ctx.db(), &uid, &home, &id, b.folder.as_deref(), b.name.as_deref())?;
            Ok(ok(json!({
                "shot": shot.to_json(&home),
                "path": path,
                "home_path": store::home_relative(&home, &path),
                "name": path.file_name().map(|n| n.to_string_lossy().into_owned()),
                "skipped_text": skipped,
            })))
        }
    })
}

/* ── POST /api/screenshot/shots/:id/copy ────────────────────── */

fn shot_copy(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let ctx = ctx.clone();
        async move {
            let uid = user_id(&req)?;
            local_only(&req)?;
            let id = take_path(&req)?;
            let home = home(&req);
            let shot = store::get(ctx.db(), &uid, &id)?;
            let png = store::render_png(&home, &uid, &shot)?;
            clipboard::copy_png(&png).map_err(AppError::BadRequest)?;
            Ok(ok(json!({ "copied": true, "id": shot.id })))
        }
    })
}
