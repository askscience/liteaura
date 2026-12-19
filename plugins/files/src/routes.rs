//! Files plugin REST routes — served through the plugin's `RouteSpec`s.
//!
//! Every handler is wrapped with `bridged_route` so its `tokio::fs` work runs
//! on the plugin-owned runtime. All paths are home-relative and sandboxed by
//! `fs_util::resolve`; see that module for the escape checks.

use std::path::Path;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{FromRequest, FromRequestParts, Request};
use axum::http::header::{
    ACCEPT_RANGES, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_SECURITY_POLICY,
    CONTENT_TYPE, RANGE,
};
use axum::response::{IntoResponse, Response};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value as Json};

use shiny_plugin_sdk::errors::AppError;
use shiny_plugin_sdk::routes::{bridged_route, RouteHandler, ok, user_id};
use shiny_plugin_sdk::services::PluginCtx;

use crate::fs_util;
use crate::preview;

/// Ceiling for a single file read into memory by `read`/`raw`/`download`.
const MAX_INLINE: usize = 256 * 1024 * 1024;
/// Largest byte window served per ranged request. Media players fetch the next
/// window themselves, so this bounds memory for huge videos.
const RANGE_CHUNK: usize = 4 * 1024 * 1024;
/// Ceiling for an uploaded file body.
const MAX_UPLOAD: usize = 128 * 1024 * 1024;
/// Ceiling for a document converted/previewed in memory (ODT/ODS/ODP).
const MAX_DOCUMENT: usize = 32 * 1024 * 1024;

/// Read at most `max` bytes from the head of a file.
///
/// `tokio::fs::read` allocates the whole file: a multi-GB download in the
/// user's home would exhaust memory before any truncation ran.
async fn read_prefix(path: &Path, max: usize) -> std::io::Result<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    let file = tokio::fs::File::open(path).await?;
    let mut buf = Vec::with_capacity(max.min(64 * 1024));
    file.take(max as u64).read_to_end(&mut buf).await?;
    Ok(buf)
}

pub fn handle(ctx: &Arc<PluginCtx>, tag: &str) -> Option<RouteHandler> {
    let ctx = ctx.clone();
    Some(match tag {
        "files_list" => list(ctx),
        "files_home" => home(ctx),
        "files_read" => read(ctx),
        "files_text" => text(ctx),
        "files_render" => render(ctx),
        "files_raw" => raw(ctx),
        "files_thumb" => thumb(ctx),
        "files_video_info" => video_info(ctx),
        "files_video_frame" => video_frame(ctx),
        "files_download" => download(ctx),
        "files_upload" => upload(ctx),
        "files_write" => write(ctx),
        "files_mkdir" => mkdir(ctx),
        "files_rename" => rename(ctx),
        "files_delete" => delete(ctx),
        "files_restore" => restore(ctx),
        "files_empty_trash" => empty_trash(ctx),
        "files_search" => search(ctx),
        "files_recent" => recent(ctx),
        "files_space" => space(ctx),
        "files_volumes" => volumes_list(ctx),
        "files_volumes_mount" => volumes_action(ctx, VolumeAction::Mount),
        "files_volumes_unmount" => volumes_action(ctx, VolumeAction::Unmount),
        "files_volumes_eject" => volumes_action(ctx, VolumeAction::Eject),
        "files_volumes_automount" => volumes_automount(ctx),
        "files_archive_list" => archive_list(ctx),
        "files_archive_extract" => archive_extract(ctx),
        "files_archive_compress" => archive_compress(ctx),
        "files_bookmarks" => bookmarks_list(ctx),
        "files_bookmarks_add" => bookmarks_add(ctx),
        "files_bookmarks_remove" => bookmarks_remove(ctx),
        other => return crate::share::routes::handle(&ctx, other),
    })
}

/* ── helpers ────────────────────────────────────────────────── */
/// Resolve the request's home directory: the caller's real OS home when core
/// bound them to a Linux account, otherwise the virtual `~/.shiny/home/<id>`.
///
/// Takes owned inputs (not `&Request`) because the request body is not `Sync`
/// and a shared borrow held across the `await` would make the handler future
/// non-`Send`.
pub(crate) async fn request_home(uid: &str, os_home: Option<String>) -> Result<std::path::PathBuf, AppError> {
    fs_util::ensure_home_for(uid, os_home.as_deref()).await
}
pub(crate) async fn take_query<T: DeserializeOwned + Send + 'static>(
    req: Request,
) -> Result<(T, Request), AppError> {
    let (mut parts, body) = req.into_parts();
    let query = axum::extract::Query::<T>::from_request_parts(&mut parts, &())
        .await
        .map_err(|e| AppError::BadRequest(format!("invalid query: {e}")))?;
    Ok((query.0, Request::from_parts(parts, body)))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct PathQuery {
    path: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ReadQuery {
    path: Option<String>,
    max: Option<usize>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ThumbQuery {
    path: Option<String>,
    size: Option<u32>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct FrameQuery {
    path: Option<String>,
    /// Timestamp in seconds.
    t: Option<f64>,
    size: Option<u32>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct UploadQuery {
    path: Option<String>,
    name: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SearchQuery {
    q: Option<String>,
    path: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RecentQuery {
    limit: Option<usize>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct WriteBody {
    path: Option<String>,
    content: Option<String>,
    append: Option<bool>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RenameBody {
    from: Option<String>,
    to: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct PathBody {
    path: Option<String>,
    name: Option<String>,
}

/// Ensure the path exists and is a directory.
async fn require_dir(path: &Path) -> Result<(), AppError> {
    let meta = tokio::fs::metadata(path)
        .await
        .map_err(|_| AppError::NotFound("folder not found".into()))?;
    if !meta.is_dir() {
        return Err(AppError::BadRequest("not a folder".into()));
    }
    Ok(())
}

/// Reject a leaf name containing separators or NUL.
fn clean_name(name: &str) -> Result<String, AppError> {
    let name = name.trim();
    if name.is_empty() || name == "." || name == ".." {
        return Err(AppError::BadRequest("invalid name".into()));
    }
    if name.contains('/') || name.contains('\\') || name.contains('\0') {
        return Err(AppError::BadRequest("name may not contain separators".into()));
    }
    Ok(name.to_string())
}

fn sanitize_filename(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, '"' | '\\' | '\r' | '\n' | '\0'))
        .collect()
}

fn parse_range(header: &str, len: usize) -> Option<(usize, usize)> {
    let spec = header.strip_prefix("bytes=")?;
    let (start_s, end_s) = spec.split_once('-')?;
    let (start, end) = if start_s.is_empty() {
        // suffix range: -N
        let n: usize = end_s.parse().ok()?;
        (len.saturating_sub(n), len.saturating_sub(1))
    } else {
        let start: usize = start_s.parse().ok()?;
        let end: usize = if end_s.is_empty() {
            len.saturating_sub(1)
        } else {
            end_s.parse().ok()?
        };
        (start, end.min(len.saturating_sub(1)))
    };
    if start > end || start >= len {
        return None;
    }
    Some((start, end))
}

/* ── handlers ───────────────────────────────────────────────── */

fn list(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let _ = &ctx;
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            let (q, _req) = take_query::<PathQuery>(req).await?;
            let rel = q.path.unwrap_or_default();
            let dir = fs_util::resolve(&home, &rel).await?;
            require_dir(&dir).await?;
            let entries = fs_util::list_dir(&home, &dir).await?;
            Ok(ok(json!({
                "path": fs_util::rel_display(&home, &dir),
                "home": fs_util::home_display_for(&home),
                "entries": entries,
            })))
        }
    })
}

fn home(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let _ = &ctx;
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            let entries = fs_util::list_dir(&home, &home).await?;
            Ok(ok(json!({
                "home": fs_util::home_display_for(&home),
                "classic": fs_util::CLASSIC_DIRS,
                "path": "",
                "entries": entries,
            })))
        }
    })
}

fn read(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let _ = &ctx;
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            let (q, _req) = take_query::<ReadQuery>(req).await?;
            let rel = q.path.unwrap_or_default();
            let path = fs_util::resolve(&home, &rel).await?;
            let meta = tokio::fs::metadata(&path)
                .await
                .map_err(|_| AppError::NotFound("file not found".into()))?;
            if meta.is_dir() {
                return Err(AppError::BadRequest("cannot read a folder".into()));
            }
            let limit = q.max.unwrap_or(1024 * 1024).clamp(1024, 8 * 1024 * 1024);
            // Read only a prefix; `fs::read` would allocate the whole file.
            let bytes = read_prefix(&path, limit.saturating_add(1)).await?;
            let size = meta.len() as usize;
            if bytes.iter().take(8192).any(|&b| b == 0) {
                return Err(AppError::BadRequest("binary file — download instead".into()));
            }
            let truncated = size > limit || bytes.len() > limit;
            let slice = &bytes[..bytes.len().min(limit)];
            let content = String::from_utf8_lossy(slice).into_owned();
            Ok(ok(json!({
                "path": fs_util::rel_display(&home, &path),
                "content": content,
                "size": size,
                "truncated": truncated,
            })))
        }
    })
}

fn text(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let _ = &ctx;
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            let (q, _req) = take_query::<PathQuery>(req).await?;
            let rel = q.path.unwrap_or_default();
            let path = fs_util::resolve(&home, &rel).await?;
            let meta = tokio::fs::metadata(&path)
                .await
                .map_err(|_| AppError::NotFound("file not found".into()))?;
            if meta.len() as usize > MAX_DOCUMENT {
                return Err(AppError::BadRequest(
                    "document is too large to convert".into(),
                ));
            }
            let bytes = tokio::fs::read(&path).await?;
            let ext = preview::ext_of(&path);
            let content = match ext.as_str() {
                "odt" => shiny_plugin_sdk::odt::odt_to_plain_text(&bytes)?,
                "ods" => {
                    let cells = shiny_plugin_sdk::ods::ods_to_cells(&bytes)?;
                    cells
                        .iter()
                        .map(|(k, v)| format!("{k}\t{v}"))
                        .collect::<Vec<_>>()
                        .join("\n")
                }
                "odp" => {
                    let slides = shiny_plugin_sdk::odp::odp_to_slides(&bytes)?;
                    slides
                        .iter()
                        .enumerate()
                        .map(|(i, s)| {
                            let mut block = format!("Slide {} — {}", i + 1, s.title);
                            if !s.subtitle.is_empty() {
                                block.push_str(&format!("\n{}", s.subtitle));
                            }
                            for b in &s.bullets {
                                block.push_str(&format!("\n• {b}"));
                            }
                            if !s.body.is_empty() {
                                block.push_str(&format!("\n{}", s.body));
                            }
                            block
                        })
                        .collect::<Vec<_>>()
                        .join("\n\n")
                }
                _ => {
                    let limit = 1024 * 1024usize;
                    let slice = &bytes[..bytes.len().min(limit)];
                    String::from_utf8_lossy(slice).into_owned()
                }
            };
            Ok(ok(json!({
                "path": fs_util::rel_display(&home, &path),
                "content": content,
            })))
        }
    })
}

/// Rich preview for Office documents: `.odt` → HTML, `.ods` → a cell grid,
/// `.odp` → slide data. Powers the quick-look so documents don't read as raw
/// bytes. Uses the SDK's OpenDocument codecs.
fn render(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let _ = &ctx;
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            let (q, _req) = take_query::<PathQuery>(req).await?;
            let rel = q.path.unwrap_or_default();
            let path = fs_util::resolve(&home, &rel).await?;
            let meta = tokio::fs::metadata(&path)
                .await
                .map_err(|_| AppError::NotFound("file not found".into()))?;
            if meta.len() as usize > MAX_DOCUMENT {
                return Err(AppError::BadRequest(
                    "document is too large to preview".into(),
                ));
            }
            let bytes = tokio::fs::read(&path).await?;
            let display = fs_util::rel_display(&home, &path);
            let data = match preview::ext_of(&path).as_str() {
                "odt" => json!({
                    "format": "doc",
                    "html": shiny_plugin_sdk::odt::odt_to_html(&bytes)?,
                }),
                "ods" => json!({
                    "format": "sheet",
                    "grid": ods_grid(&bytes)?,
                }),
                "odp" => json!({
                    "format": "slides",
                    "slides": odp_slides(&bytes)?,
                }),
                _ => return Err(AppError::BadRequest("no rich preview for this type".into())),
            };
            let mut out = data;
            if let Some(obj) = out.as_object_mut() {
                obj.insert("path".into(), json!(display));
            }
            Ok(ok(out))
        }
    })
}

/// Parse an A1-style cell reference into `(row, col)` zero-based indices.
fn cell_ref(key: &str) -> Option<(usize, usize)> {
    let mut col = 0usize;
    let mut row = 0usize;
    let mut seen_digit = false;
    for c in key.chars() {
        if c.is_ascii_alphabetic() {
            if seen_digit {
                return None;
            }
            col = col * 26 + (c.to_ascii_uppercase() as usize - 'A' as usize + 1);
        } else if c.is_ascii_digit() {
            seen_digit = true;
            row = row * 10 + (c as usize - '0' as usize);
        } else {
            return None;
        }
    }
    if col == 0 || row == 0 {
        return None;
    }
    Some((row - 1, col - 1))
}

/// Turn an `.ods` cell map into a rectangular grid (capped to keep the payload
/// small for very large sheets).
fn ods_grid(bytes: &[u8]) -> Result<Json, AppError> {
    const MAX_ROWS: usize = 300;
    const MAX_COLS: usize = 32;
    let cells = shiny_plugin_sdk::ods::ods_to_cells(bytes)?;
    let mut rows: Vec<Vec<String>> = Vec::new();
    for (key, value) in &cells {
        if let Some((r, c)) = cell_ref(key) {
            if r >= MAX_ROWS || c >= MAX_COLS {
                continue;
            }
            while rows.len() <= r {
                rows.push(Vec::new());
            }
            if rows[r].len() <= c {
                rows[r].resize(c + 1, String::new());
            }
            rows[r][c] = value.clone();
        }
    }
    Ok(json!(rows))
}

/// Turn an `.odp` into the slide fields the preview renders.
fn odp_slides(bytes: &[u8]) -> Result<Json, AppError> {
    let slides = shiny_plugin_sdk::odp::odp_to_slides(bytes)?;
    let out: Vec<Json> = slides
        .iter()
        .map(|s| {
            json!({
                "layout": s.layout,
                "title": s.title,
                "subtitle": s.subtitle,
                "bullets": s.bullets,
                "columns": s.columns,
                "body": s.body,
                "attribution": s.attribution,
            })
        })
        .collect();
    Ok(json!(out))
}

/// The type to serve an inline file with. HTML, scripts and XML would be
/// *executed* by a browser that navigates to (or includes) the URL; they are
/// only ever read as text by the app, so that is what they are served as.
/// SVG stays an image: it runs no script inside `<img>`, and the sandbox policy
/// covers a direct navigation.
fn inert_content_type(mime: &'static str) -> &'static str {
    match mime {
        "text/html" | "text/javascript" | "application/xml" | "application/xhtml+xml" => {
            "text/plain; charset=utf-8"
        }
        other => other,
    }
}

/// Inline bytes with range support — powers `<img>`, `<video>`, `<audio>` and
/// the PDF.js fetch. Auth comes from the same-origin session cookie.
fn raw(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let _ = &ctx;
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            let (q, req) = take_query::<PathQuery>(req).await?;
            let rel = q.path.unwrap_or_default();
            let path = fs_util::resolve(&home, &rel).await?;
            let meta = tokio::fs::metadata(&path)
                .await
                .map_err(|_| AppError::NotFound("file not found".into()))?;
            if !meta.is_file() {
                return Err(AppError::BadRequest("not a file".into()));
            }
            let len = meta.len();
            // A file in the home is untrusted content on the app's own origin:
            // it may have come from a download, a mail attachment or the
            // assistant. Active types are served as plain text, and every
            // response is sandboxed, so a navigation to this URL can never run
            // script with the user's session (images, media, PDF.js and text
            // fetches are unaffected).
            let ct = inert_content_type(preview::mime_for(&path));
            let filename = sanitize_filename(
                path.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "file".into())
                    .as_str(),
            );
            let range = req
                .headers()
                .get(RANGE)
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);

            // A ranged request is served as one bounded window. The plugin may
            // not hand the host a live file stream: a body built with
            // `Body::from_stream` is polled on the *host* runtime, and a
            // `tokio::fs::File` opened on the plugin runtime then panics with
            // "no reactor running" and aborts the process (PLUGINS.md §15). So
            // the window is read on the plugin runtime and returned as bytes.
            //
            // The window is capped at `RANGE_CHUNK`, so an open-ended
            // `bytes=start-` over a multi-GB video costs a few MB of RAM, not
            // the whole remainder; HTML media simply asks for the next window
            // as it plays. That is what makes progressive playback and seeking
            // work over the network port.
            if let Some((start, end)) = range.as_deref().and_then(|r| parse_range(r, len as usize)) {
                use tokio::io::{AsyncReadExt, AsyncSeekExt};
                let end = end.min(start.saturating_add(RANGE_CHUNK - 1));
                let mut file = tokio::fs::File::open(&path).await?;
                file.seek(std::io::SeekFrom::Start(start as u64)).await?;
                let mut buf = vec![0u8; end - start + 1];
                file.read_exact(&mut buf).await?;
                return Ok(Response::builder()
                    .status(axum::http::StatusCode::PARTIAL_CONTENT)
                    .header(CONTENT_TYPE, ct)
                    .header(CONTENT_LENGTH, buf.len().to_string())
                    .header(CONTENT_RANGE, format!("bytes {start}-{end}/{len}"))
                    .header(ACCEPT_RANGES, "bytes")
                    .header(CONTENT_SECURITY_POLICY, "sandbox")
                    .body(Body::from(buf))
                    .map_err(|e| AppError::Internal(format!("response: {e}")))?);
            }

            // No `Range`: images, PDF.js and small files are read whole (capped
            // below). Media elements always range, so this is never the video
            // path in practice.
            if len as usize > MAX_INLINE {
                return Err(AppError::BadRequest("file too large to inline".into()));
            }
            let bytes = tokio::fs::read(&path).await?;
            Ok(Response::builder()
                .header(CONTENT_TYPE, ct)
                .header(CONTENT_LENGTH, bytes.len().to_string())
                .header(ACCEPT_RANGES, "bytes")
                .header(CONTENT_DISPOSITION, format!("inline; filename=\"{filename}\""))
                .header(CONTENT_SECURITY_POLICY, "sandbox")
                .body(Body::from(bytes))
                .map_err(|e| AppError::Internal(format!("response: {e}")))?)
        }
    })
}

/// Downscaled, cached thumbnail for a raster image or a video (JPEG when
/// opaque, PNG with transparency).
fn thumb(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let _ = &ctx;
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            let (q, _req) = take_query::<ThumbQuery>(req).await?;
            let size = q.size.unwrap_or(256).clamp(32, 1024);
            let rel = q.path.unwrap_or_default();
            let path = fs_util::resolve(&home, &rel).await?;
            let is_video = preview::is_video(&path);
            if !preview::is_thumbnailable_image(&path) && !is_video {
                return Err(AppError::BadRequest("not a thumbnailable file".into()));
            }
            let meta = tokio::fs::metadata(&path)
                .await
                .map_err(|_| AppError::NotFound("file not found".into()))?;
            let cache_dir = fs_util::thumbs_dir(&home);
            tokio::fs::create_dir_all(&cache_dir).await?;
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let cache_file = cache_dir.join(fs_util::thumb_cache_name(&rel, meta.len(), mtime, size));
            if let Ok(cached) = tokio::fs::read(&cache_file).await {
                return Ok(image_response(cached));
            }

            let size_inner = size;
            let source = path.clone();
            // Images are decoded with photon-rs; videos get a real frame from
            // ffmpeg — one PNG, never a re-encode of the video itself.
            let thumb = tokio::task::spawn_blocking(move || {
                if is_video {
                    preview::video_thumbnail(&source, size_inner)
                } else {
                    let bytes = std::fs::read(&source)
                        .map_err(|e| AppError::Internal(format!("read: {e}")))?;
                    preview::thumbnail(&bytes, size_inner)
                }
            })
            .await
            .map_err(|e| AppError::Internal(format!("thumbnail task: {e}")))??;
            let _ = tokio::fs::write(&cache_file, &thumb).await;
            Ok(image_response(thumb))
        }
    })
}

/// A thumbnail or a frame, typed by its own bytes (JPEG or PNG).
fn image_response(bytes: Vec<u8>) -> Response {
    Response::builder()
        .header(CONTENT_TYPE, preview::image_mime(&bytes))
        .header(CONTENT_LENGTH, bytes.len().to_string())
        .body(Body::from(bytes))
        .unwrap_or_else(|_| AppError::Internal("response".into()).into_response())
}

/// `ffprobe` metadata for a video (duration, size, codecs). Powers the custom
/// player's timeline; the window never has to rely on the webview to decode a
/// header just to learn how long the clip is.
fn video_info(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let _ = &ctx;
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            let (q, _req) = take_query::<PathQuery>(req).await?;
            let path = fs_util::resolve(&home, &q.path.unwrap_or_default()).await?;
            if !preview::is_video(&path) {
                return Err(AppError::BadRequest("not a video".into()));
            }
            let info = tokio::task::spawn_blocking(move || preview::video_info_json(&path))
                .await
                .map_err(|e| AppError::Internal(format!("ffprobe task: {e}")))?;
            Ok(ok(info.unwrap_or_else(|| json!({ "duration": 0.0 }))))
        }
    })
}

/// One ffmpeg-extracted PNG frame at `t` seconds — the player poster and the
/// scrub preview. Always a still frame; the video stream itself is untouched.
fn video_frame(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let _ = &ctx;
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            let (q, _req) = take_query::<FrameQuery>(req).await?;
            let path = fs_util::resolve(&home, &q.path.unwrap_or_default()).await?;
            if !preview::is_video(&path) {
                return Err(AppError::BadRequest("not a video".into()));
            }
            let size = q.size.unwrap_or(640).clamp(64, 1024);
            let at = q.t.unwrap_or(0.0);
            let png = tokio::task::spawn_blocking(move || preview::video_frame_png(&path, at, size))
                .await
                .map_err(|e| AppError::Internal(format!("frame task: {e}")))??;
            Ok(image_response(png))
        }
    })
}


fn download(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let _ = &ctx;
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            let (q, _req) = take_query::<PathQuery>(req).await?;
            let rel = q.path.unwrap_or_default();
            let path = fs_util::resolve(&home, &rel).await?;
            let meta = tokio::fs::metadata(&path)
                .await
                .map_err(|_| AppError::NotFound("file not found".into()))?;
            if !meta.is_file() {
                return Err(AppError::BadRequest("cannot download a folder".into()));
            }
            if meta.len() as usize > MAX_INLINE {
                return Err(AppError::BadRequest("file too large to download".into()));
            }
            let bytes = tokio::fs::read(&path).await?;
            let filename = sanitize_filename(
                path.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "file".into())
                    .as_str(),
            );
            Ok(Response::builder()
                .header(CONTENT_TYPE, preview::mime_for(&path))
                .header(CONTENT_LENGTH, bytes.len().to_string())
                .header(
                    CONTENT_DISPOSITION,
                    format!("attachment; filename=\"{filename}\""),
                )
                .body(Body::from(bytes))
                .map_err(|e| AppError::Internal(format!("response: {e}")))?)
        }
    })
}

fn upload(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let _ = &ctx;
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            let (q, req) = take_query::<UploadQuery>(req).await?;
            let name = clean_name(&q.name.unwrap_or_default())?;
            let dir_rel = q.path.unwrap_or_default();
            let dir = fs_util::resolve(&home, &dir_rel).await?;
            require_dir(&dir).await?;

            // Raw octet-stream body with an explicit limit — the plugin's axum
            // copy can't see core's DefaultBodyLimit extension across the
            // dlopen boundary, so the limit is passed directly here.
            let bytes = axum::body::to_bytes(req.into_body(), MAX_UPLOAD)
                .await
                .map_err(|e| AppError::BadRequest(format!("upload too large or invalid: {e}")))?;
            let rel = if dir_rel.trim().is_empty() {
                name.clone()
            } else {
                format!("{}/{}", dir_rel.trim().trim_end_matches('/'), name)
            };
            let dest = fs_util::resolve(&home, &rel).await?;
            tokio::fs::write(&dest, &bytes).await?;
            Ok(ok(json!({
                "path": fs_util::rel_display(&home, &dest),
                "name": name,
                "size": bytes.len(),
            })))
        }
    })
}

fn write(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let _ = &ctx;
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            let axum::Json(body) = axum::Json::<WriteBody>::from_request(req, &())
                .await
                .map_err(|e| AppError::BadRequest(format!("invalid JSON body: {e}")))?;
            let rel = body.path.unwrap_or_default();
            let content = body.content.unwrap_or_default();
            let dest = fs_util::resolve(&home, &rel).await?;
            if let Some(parent) = dest.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            if body.append.unwrap_or(false) {
                use tokio::io::AsyncWriteExt;
                let mut f = tokio::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&dest)
                    .await?;
                f.write_all(content.as_bytes()).await?;
            } else {
                tokio::fs::write(&dest, content.as_bytes()).await?;
            }
            Ok(ok(json!({
                "path": fs_util::rel_display(&home, &dest),
                "size": content.len(),
            })))
        }
    })
}

fn mkdir(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let _ = &ctx;
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            let axum::Json(body) = axum::Json::<PathBody>::from_request(req, &())
                .await
                .map_err(|e| AppError::BadRequest(format!("invalid JSON body: {e}")))?;
            let rel = body.path.unwrap_or_default();
            if rel.trim().is_empty() {
                return Err(AppError::BadRequest("path required".into()));
            }
            let dest = fs_util::resolve(&home, &rel).await?;
            tokio::fs::create_dir_all(&dest).await?;
            Ok(ok(json!({ "path": fs_util::rel_display(&home, &dest) })))
        }
    })
}

fn rename(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let ctx = ctx.clone();
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            let axum::Json(body) = axum::Json::<RenameBody>::from_request(req, &())
                .await
                .map_err(|e| AppError::BadRequest(format!("invalid JSON body: {e}")))?;
            let from_rel = body.from.unwrap_or_default();
            let to_rel = body.to.unwrap_or_default();
            if from_rel.trim().is_empty() || to_rel.trim().is_empty() {
                return Err(AppError::BadRequest("from and to are required".into()));
            }
            let from = fs_util::resolve(&home, &from_rel).await?;
            let to = fs_util::resolve(&home, &to_rel).await?;
            if !tokio::fs::symlink_metadata(&from).await.is_ok() {
                return Err(AppError::NotFound("source not found".into()));
            }
            if let Some(parent) = to.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            fs_util::move_entry(&from, &to).await?;
            let (from_rel, to_rel) = (fs_util::rel_display(&home, &from), fs_util::rel_display(&home, &to));
            // Bookmarks follow a renamed or moved folder.
            crate::bookmarks::moved(ctx.db(), &uid, &from_rel, &to_rel);
            Ok(ok(json!({
                "from": from_rel,
                "to": to_rel,
            })))
        }
    })
}

fn delete(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let _ = &ctx;
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            let axum::Json(body) = axum::Json::<PathBody>::from_request(req, &())
                .await
                .map_err(|e| AppError::BadRequest(format!("invalid JSON body: {e}")))?;
            let rel = body.path.unwrap_or_default();
            if rel.trim().is_empty() {
                return Err(AppError::BadRequest("cannot delete the home folder".into()));
            }
            let path = fs_util::resolve(&home, &rel).await?;
            if !tokio::fs::symlink_metadata(&path).await.is_ok() {
                return Err(AppError::NotFound("file not found".into()));
            }
            // Deleting from inside Trash is permanent; elsewhere it moves to
            // Trash. A drive has no Trash of ours (moving its files into the
            // home would fill it), so there the window confirms and deletes.
            if fs_util::is_in_trash(&rel) || crate::volumes::is_volume_path(&rel) {
                fs_util::delete_permanent(&path).await?;
                return Ok(ok(json!({ "deleted": fs_util::rel_display(&home, &path) })));
            }
            let trashed = fs_util::move_to_trash(&home, &path).await?;
            Ok(ok(json!({ "trashed": trashed })))
        }
    })
}

fn restore(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let _ = &ctx;
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            let axum::Json(body) = axum::Json::<PathBody>::from_request(req, &())
                .await
                .map_err(|e| AppError::BadRequest(format!("invalid JSON body: {e}")))?;
            let raw = body.name.or(body.path).unwrap_or_default();
            let name = clean_name(&fs_util::trash_entry_rel(&raw)?)?;
            let restored = fs_util::restore_from_trash(&home, &name).await?;
            Ok(ok(json!({ "restored": restored })))
        }
    })
}

fn empty_trash(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let _ = &ctx;
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            fs_util::empty_trash(&home).await?;
            Ok(ok(json!({ "emptied": true })))
        }
    })
}

fn search(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let _ = &ctx;
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            let (q, _req) = take_query::<SearchQuery>(req).await?;
            let needle = q.q.unwrap_or_default();
            if needle.trim().len() < 2 {
                return Ok(ok(json!({ "query": needle, "results": [] })));
            }
            let start = fs_util::resolve(&home, &q.path.unwrap_or_default()).await?;
            let results = fs_util::search(&home, &start, needle.trim(), 200).await?;
            Ok(ok(json!({ "query": needle, "results": results })))
        }
    })
}

/// The most recently modified files in the classic home folders, newest first
/// (the window's "Recent" place; the shell's launcher reads it too).
fn recent(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let _ = &ctx;
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            let (q, _req) = take_query::<RecentQuery>(req).await?;
            let limit = q.limit.unwrap_or(40).clamp(1, 200);
            let entries = fs_util::recent(&home, limit).await?;
            Ok(ok(json!({ "entries": entries })))
        }
    })
}

/// `GET /api/files/space`: the size and free space of the filesystem that
/// holds the user's home (the desktop widget's meter).
fn space(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let _ = &ctx;
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            let (total, free) = fs_util::disk_space(&home)
                .ok_or_else(|| AppError::Internal("cannot read the disk space".into()))?;
            Ok(ok(json!({ "total": total, "free": free, "used": total.saturating_sub(free) })))
        }
    })
}

/* ── removable drives (see volumes.rs) ──────────────────────── */

#[derive(Clone, Copy)]
enum VolumeAction {
    Mount,
    Unmount,
    Eject,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct VolumeBody {
    id: Option<String>,
    enabled: Option<bool>,
}

fn volumes_list(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let _ = &ctx;
        async move {
            user_id(&req)?;
            let list = crate::volumes::list().await;
            Ok(ok(serde_json::to_value(list).unwrap_or_default()))
        }
    })
}

fn volumes_action(ctx: Arc<PluginCtx>, action: VolumeAction) -> RouteHandler {
    bridged_route(move |req: Request| {
        let _ = &ctx;
        async move {
            user_id(&req)?;
            let axum::Json(body) = axum::Json::<VolumeBody>::from_request(req, &())
                .await
                .map_err(|e| AppError::BadRequest(format!("invalid JSON body: {e}")))?;
            let id = body.id.unwrap_or_default();
            let result = match action {
                VolumeAction::Mount => crate::volumes::mount(&id).await.map(|path| json!({ "path": path })),
                VolumeAction::Unmount => crate::volumes::unmount(&id).await.map(|()| json!({ "id": id })),
                VolumeAction::Eject => crate::volumes::eject(&id).await.map(|()| json!({ "id": id })),
            };
            result.map(ok).map_err(AppError::BadRequest)
        }
    })
}

fn volumes_automount(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let _ = &ctx;
        async move {
            user_id(&req)?;
            let axum::Json(body) = axum::Json::<VolumeBody>::from_request(req, &())
                .await
                .map_err(|e| AppError::BadRequest(format!("invalid JSON body: {e}")))?;
            let on = body.enabled.unwrap_or(true);
            crate::volumes::set_automount(on).map_err(AppError::Internal)?;
            Ok(ok(json!({ "automount": on })))
        }
    })
}

/* ── archives (src/archive.rs) ──────────────────────────────── */

#[derive(Deserialize, Default)]
#[serde(default)]
struct ExtractBody {
    path: Option<String>,
    /// Folder to extract into; the archive's own folder when empty.
    to: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct CompressBody {
    paths: Vec<String>,
    /// Archive file name (the extension is added when missing).
    name: Option<String>,
    /// `zip` (default), `tar` or `tar.gz`.
    format: Option<String>,
    /// Folder to write into; the first item's folder when empty.
    to: Option<String>,
}

async fn json_body<T: DeserializeOwned + Default>(req: Request) -> Result<T, AppError> {
    let bytes = axum::body::to_bytes(req.into_body(), 1024 * 1024)
        .await
        .map_err(|e| AppError::BadRequest(format!("invalid body: {e}")))?;
    if bytes.is_empty() {
        return Ok(T::default());
    }
    serde_json::from_slice(&bytes).map_err(|e| AppError::BadRequest(format!("invalid JSON body: {e}")))
}

/// Resolve an archive path: it must be an existing regular file.
pub(crate) async fn archive_file(home: &Path, rel: &str) -> Result<std::path::PathBuf, AppError> {
    if rel.trim().is_empty() {
        return Err(AppError::BadRequest("path required".into()));
    }
    let path = fs_util::resolve(home, rel).await?;
    let meta = tokio::fs::metadata(&path)
        .await
        .map_err(|_| AppError::NotFound("archive not found".into()))?;
    if !meta.is_file() {
        return Err(AppError::BadRequest("not a file".into()));
    }
    Ok(path)
}

/// Extract an archive into `to` (or its own folder); shared by the route and
/// the `file_extract` tool.
pub(crate) async fn extract_archive(home: &Path, rel: &str, to: Option<&str>) -> Result<Json, AppError> {
    let archive = archive_file(home, rel).await?;
    let into = match to.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => {
            let dir = fs_util::resolve(home, t).await?;
            tokio::fs::create_dir_all(&dir).await?;
            dir
        }
        None => archive.parent().map(Path::to_path_buf).unwrap_or_else(|| home.to_path_buf()),
    };
    if fs_util::is_in_trash(&fs_util::rel_display(home, &into)) {
        return Err(AppError::BadRequest("cannot extract into the trash".into()));
    }
    let out = crate::archive::run(move || crate::archive::extract(&archive, &into)).await?;
    Ok(json!({
        "path": fs_util::rel_display(home, &out.dest),
        "files": out.files,
        "dirs": out.dirs,
        "bytes": out.bytes,
        "skipped": out.skipped,
    }))
}

/// Pack `paths` into a new archive; shared by the route and `file_compress`.
pub(crate) async fn compress_paths(
    home: &Path,
    paths: &[String],
    name: Option<&str>,
    format: Option<&str>,
    to: Option<&str>,
) -> Result<Json, AppError> {
    let format = match format.map(str::trim).filter(|f| !f.is_empty()) {
        Some(f) => crate::archive::Format::parse(f)
            .ok_or_else(|| AppError::BadRequest("format must be zip, tar or tar.gz".into()))?,
        None => crate::archive::Format::Zip,
    };
    let mut sources = Vec::new();
    for rel in paths.iter().map(|p| p.trim()).filter(|p| !p.is_empty()) {
        let path = fs_util::resolve(home, rel).await?;
        if path == home {
            return Err(AppError::BadRequest("cannot archive the home folder itself".into()));
        }
        if tokio::fs::symlink_metadata(&path).await.is_err() {
            return Err(AppError::NotFound(format!("{rel} not found")));
        }
        sources.push(path);
    }
    if sources.is_empty() {
        return Err(AppError::BadRequest("paths required".into()));
    }
    let dir = match to.map(str::trim).filter(|t| !t.is_empty()) {
        Some(t) => {
            let dir = fs_util::resolve(home, t).await?;
            require_dir(&dir).await?;
            dir
        }
        None => sources[0].parent().map(Path::to_path_buf).unwrap_or_else(|| home.to_path_buf()),
    };
    let ext = format.extension();
    let base = match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => {
            let n = clean_name(n)?;
            if crate::archive::Format::from_name(&n) == Some(format) { n } else { format!("{n}.{ext}") }
        }
        None if sources.len() == 1 => {
            let own = sources[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            format!("{own}.{ext}")
        }
        None => format!("Archive.{ext}"),
    };
    let out = crate::archive::run(move || {
        let dest = crate::archive::free_path(&dir, &base);
        crate::archive::create(&sources, &dest, format)
    })
    .await?;
    Ok(json!({
        "path": fs_util::rel_display(home, &out.path),
        "format": format,
        "files": out.files,
        "dirs": out.dirs,
        "bytes": out.bytes,
        "size": out.size,
        "skipped": out.skipped,
    }))
}

/// An archive's contents (read-only), shared by the route and
/// `file_archive_contents`.
pub(crate) async fn list_archive(home: &Path, rel: &str) -> Result<Json, AppError> {
    let archive = archive_file(home, rel).await?;
    let display = fs_util::rel_display(home, &archive);
    let listing = crate::archive::run(move || crate::archive::list(&archive)).await?;
    Ok(json!({
        "path": display,
        "format": listing.format,
        "entries": listing.entries,
        "total_entries": listing.total_entries,
        "total_size": listing.total_size,
        "truncated": listing.truncated,
    }))
}

fn archive_list(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let _ = &ctx;
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            let (q, _req) = take_query::<PathQuery>(req).await?;
            Ok(ok(list_archive(&home, &q.path.unwrap_or_default()).await?))
        }
    })
}

fn archive_extract(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let _ = &ctx;
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            let body: ExtractBody = json_body(req).await?;
            Ok(ok(extract_archive(&home, &body.path.unwrap_or_default(), body.to.as_deref()).await?))
        }
    })
}

fn archive_compress(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let _ = &ctx;
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            let body: CompressBody = json_body(req).await?;
            Ok(ok(compress_paths(&home, &body.paths, body.name.as_deref(), body.format.as_deref(), body.to.as_deref()).await?))
        }
    })
}

/* ── bookmarks (src/bookmarks.rs) ───────────────────────────── */

#[derive(Deserialize, Default)]
#[serde(default)]
struct BookmarkBody {
    path: Option<String>,
    name: Option<String>,
}

/// The bookmarks with an `exists` flag (a folder may have gone since).
pub(crate) async fn bookmarks_json(ctx: &PluginCtx, uid: &str, home: &Path) -> Result<Json, AppError> {
    let mut out = Vec::new();
    for b in crate::bookmarks::list(ctx.db(), uid)? {
        let exists = match fs_util::resolve(home, &b.path).await {
            Ok(p) => tokio::fs::metadata(&p).await.map(|m| m.is_dir()).unwrap_or(false),
            Err(_) => false,
        };
        out.push(json!({ "path": b.path, "name": b.name, "exists": exists }));
    }
    Ok(json!({ "bookmarks": out }))
}

/// Check a folder to bookmark and return its canonical API path.
pub(crate) async fn bookmark_path(home: &Path, rel: &str) -> Result<String, AppError> {
    let dir = fs_util::resolve(home, rel).await?;
    require_dir(&dir).await?;
    Ok(fs_util::rel_display(home, &dir))
}

fn bookmarks_list(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let ctx = ctx.clone();
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            Ok(ok(bookmarks_json(&ctx, &uid, &home).await?))
        }
    })
}

fn bookmarks_add(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let ctx = ctx.clone();
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            let body: BookmarkBody = json_body(req).await?;
            let path = bookmark_path(&home, &body.path.unwrap_or_default()).await?;
            crate::bookmarks::add(ctx.db(), &uid, &path, &body.name.unwrap_or_default())?;
            Ok(ok(bookmarks_json(&ctx, &uid, &home).await?))
        }
    })
}

fn bookmarks_remove(ctx: Arc<PluginCtx>) -> RouteHandler {
    bridged_route(move |req: Request| {
        let ctx = ctx.clone();
        async move {
            let uid = user_id(&req)?;
            let home = request_home(&uid, shiny_plugin_sdk::os_home_from_request(&req)).await?;
            let body: BookmarkBody = json_body(req).await?;
            let path = body.path.unwrap_or_default();
            // Removal takes the stored form as is: the folder may be gone.
            crate::bookmarks::remove(ctx.db(), &uid, path.trim())?;
            Ok(ok(bookmarks_json(&ctx, &uid, &home).await?))
        }
    })
}
