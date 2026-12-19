//! Files plugin filesystem helpers: virtual home layout, sandboxed path
//! resolution, directory listing, trash and search. Everything here is real
//! filesystem I/O through `tokio::fs` — the plugin owns no database.

use futures::StreamExt;
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use shiny_plugin_sdk::errors::AppError;

use crate::preview;

/// The classic Linux home folders every account is provisioned with.
pub const CLASSIC_DIRS: &[&str] = &[
    "Desktop",
    "Documents",
    "Downloads",
    "Music",
    "Pictures",
    "Public",
    "Templates",
    "Videos",
];

pub const TRASH_DIR: &str = ".Trash";
pub const CACHE_DIR: &str = ".cache";

/// The OS home directory (real `$HOME`, falling back to `USERPROFILE`, then
/// the process working directory).
pub fn os_home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").map(PathBuf::from))
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

/// Root of every Shiny user's virtual home. Hidden app-data path so it never
/// collides with a project folder (the repo itself is often `~/shiny`).
pub fn shiny_root() -> PathBuf {
    os_home().join(".shiny").join("home")
}

/// Keep an account id usable as a single directory name.
pub use shiny_plugin_sdk::util::sanitize_user;

pub fn user_home(user_id: &str) -> PathBuf {
    shiny_root().join(sanitize_user(user_id))
}

/// The home directory a request should operate on.
///
/// With Linux-user binding the caller's real OS home (`os_home`) is used;
/// otherwise the account keeps its virtual `~/.shiny/home/<id>`.
pub fn home_for(user_id: &str, os_home: Option<&str>) -> PathBuf {
    match os_home.map(str::trim).filter(|h| !h.is_empty()) {
        Some(home) => PathBuf::from(home),
        None => user_home(user_id),
    }
}

/// Display form of the home path (used by the window's breadcrumb root).
/// Virtual homes read as `~/.shiny/home/<id>`; a real OS home is shown by its
/// absolute path.
pub fn home_display_for(home: &Path) -> String {
    let root = shiny_root();
    if let Ok(rel) = home.strip_prefix(&root) {
        let rel = rel.to_string_lossy();
        if rel.is_empty() {
            return "~/.shiny/home".into();
        }
        return format!("~/.shiny/home/{rel}");
    }
    home.to_string_lossy().into_owned()
}

/// Thumbnail cache. Namespaced under `shiny/` so a real `~/.cache` is never
/// clobbered by the desktop's own thumbnails.
pub fn thumbs_dir(home: &Path) -> PathBuf {
    home.join(".cache").join("shiny").join("thumbnails")
}

/// Create any missing classic home folders (Desktop, Documents, …). Idempotent
/// and never clobbers an existing directory — used for both the virtual home
/// and a real OS home that predates Shiny.
async fn provision_classic_dirs(home: &Path) -> Result<(), AppError> {
    for dir in CLASSIC_DIRS {
        tokio::fs::create_dir_all(home.join(dir)).await?;
    }
    Ok(())
}

/// Homes already provisioned in this process. Every route used to run eight
/// `create_dir_all` calls (plus the home/cache dirs) before doing its actual
/// work; after the first success they are skipped.
fn provisioned_homes() -> &'static Mutex<HashSet<PathBuf>> {
    static HOMES: OnceLock<Mutex<HashSet<PathBuf>>> = OnceLock::new();
    HOMES.get_or_init(|| Mutex::new(HashSet::new()))
}

async fn provision_once(home: &Path) -> Result<(), AppError> {
    let already = provisioned_homes()
        .lock()
        .map(|guard| guard.contains(home))
        .unwrap_or(false);
    if already {
        return Ok(());
    }
    provision_classic_dirs(home).await?;
    if let Ok(mut guard) = provisioned_homes().lock() {
        guard.insert(home.to_path_buf());
    }
    Ok(())
}

/// Create the user's virtual home plus the classic folders. Idempotent; called
/// for a brand-new account by `on_user_registered` and lazily by every
/// route/tool so existing accounts are backfilled on first use.
pub async fn ensure_home(user_id: &str) -> Result<PathBuf, AppError> {
    let home = user_home(user_id);
    tokio::fs::create_dir_all(&home).await?;
    provision_once(&home).await?;
    tokio::fs::create_dir_all(home.join(CACHE_DIR)).await?;
    Ok(home)
}

/// Resolve the home for a request and make sure it exists. With an `os_home`
/// the real directory must already exist (it belongs to a Linux account); only
/// missing classic folders are added.
pub async fn ensure_home_for(user_id: &str, os_home: Option<&str>) -> Result<PathBuf, AppError> {
    match os_home.map(str::trim).filter(|h| !h.is_empty()) {
        Some(h) => {
            let home = PathBuf::from(h);
            let meta = tokio::fs::metadata(&home).await.map_err(|_| {
                AppError::Internal(format!("home folder {h} is unavailable"))
            })?;
            if !meta.is_dir() {
                return Err(AppError::Internal(format!("home path {h} is not a folder")));
            }
            provision_once(&home).await?;
            Ok(home)
        }
        None => ensure_home(user_id).await,
    }
}

/// Validate a user-supplied relative path and return its cleaned form.
fn clean_rel(rel: &str) -> Result<PathBuf, AppError> {
    if rel.contains('\0') {
        return Err(AppError::BadRequest("invalid path".into()));
    }
    let rel = rel.trim();
    let rel = rel.strip_prefix("./").unwrap_or(rel);
    let p = Path::new(rel);
    if p.is_absolute() {
        return Err(AppError::BadRequest("absolute paths are not allowed".into()));
    }
    let mut out = PathBuf::new();
    for comp in p.components() {
        match comp {
            Component::Normal(seg) => out.push(seg),
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(AppError::BadRequest("'..' is not allowed".into()))
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(AppError::BadRequest("absolute paths are not allowed".into()))
            }
        }
    }
    Ok(out)
}

/// Resolve `rel` inside `home`, refusing anything that escapes the sandbox.
/// Existing symlinks are canonicalized and checked; for not-yet-existing
/// targets the nearest existing ancestor is checked instead.
///
/// `@volumes/<id>/…` names a mounted removable drive instead (see
/// `volumes.rs`): the same checks then keep the path inside that drive.
pub async fn resolve(home: &Path, rel: &str) -> Result<PathBuf, AppError> {
    if let Some((id, rest)) = crate::volumes::split(rel) {
        let root = crate::volumes::mount_root(&id)
            .ok_or_else(|| AppError::NotFound("the drive is not mounted".into()))?;
        return resolve_in(&root, &rest, "drive").await;
    }
    resolve_in(home, rel, "home folder").await
}

async fn resolve_in(home: &Path, rel: &str, what: &str) -> Result<PathBuf, AppError> {
    let rel = clean_rel(rel)?;
    let canon_home = tokio::fs::canonicalize(home)
        .await
        .map_err(|_| AppError::Internal(format!("{what} is unavailable")))?;

    if rel.as_os_str().is_empty() {
        return Ok(canon_home);
    }
    let target = canon_home.join(&rel);

    if let Ok(canon) = tokio::fs::canonicalize(&target).await {
        if !canon.starts_with(&canon_home) {
            return Err(AppError::BadRequest(format!("path escapes the {what}")));
        }
        return Ok(canon);
    }

    // Target does not exist yet — walk up to the nearest existing ancestor and
    // confirm that is still inside the home sandbox (guards symlinked dirs).
    let mut ancestor = target
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| canon_home.clone());
    loop {
        if tokio::fs::symlink_metadata(&ancestor).await.is_ok() {
            break;
        }
        match ancestor.parent() {
            Some(p) => ancestor = p.to_path_buf(),
            None => break,
        }
    }
    let canon_ancestor = tokio::fs::canonicalize(&ancestor)
        .await
        .map_err(|_| AppError::BadRequest("invalid path".into()))?;
    if !canon_ancestor.starts_with(&canon_home) {
        return Err(AppError::BadRequest(format!("path escapes the {what}")));
    }
    Ok(target)
}

/// Home-relative path with `/` separators, for the API surface.
/// A path on a mounted drive reads as `@volumes/<id>/…`.
pub fn rel_display(home: &Path, path: &Path) -> String {
    if !path.starts_with(home) {
        if let Some((id, root)) = crate::volumes::root_containing(path) {
            let rest = rel_display(&root, path);
            return if rest.is_empty() {
                format!("{}/{id}", crate::volumes::PREFIX)
            } else {
                format!("{}/{id}/{rest}", crate::volumes::PREFIX)
            };
        }
    }
    let rel = path.strip_prefix(home).unwrap_or(path);
    let mut out = String::new();
    for comp in rel.components() {
        if let Component::Normal(seg) = comp {
            if !out.is_empty() {
                out.push('/');
            }
            out.push_str(&seg.to_string_lossy());
        }
    }
    out
}

fn kind_str(ft: &std::fs::FileType) -> &'static str {
    if ft.is_dir() {
        "dir"
    } else if ft.is_symlink() {
        "symlink"
    } else {
        "file"
    }
}

/// One directory entry as the JSON the window consumes.
pub async fn entry_json(home: &Path, path: &Path) -> Option<Value> {
    let meta = tokio::fs::symlink_metadata(path).await.ok()?;
    let ft = meta.file_type();
    let kind = kind_str(&ft);
    let size = if ft.is_file() { meta.len() } else { 0 };
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    Some(json!({
        "name": name,
        "path": rel_display(home, path),
        "kind": kind,
        "ext": preview::ext_of(path),
        "size": size,
        "modified": modified,
        "hidden": name.starts_with('.'),
        "is_image": preview::is_image(path),
        "is_text": preview::is_text(path),
        "is_pdf": preview::is_pdf(path),
        "is_office": preview::is_office(path),
        "is_video": preview::is_video(path),
        "is_audio": preview::is_audio(path),
        "is_archive": preview::is_archive(path),
    }))
}

/// The cache file name of a thumbnail: the path, the file's size and mtime
/// and the asked size, so an edited file never shows a stale picture. `j`
/// marks the JPEG generation (older PNG thumbnails are simply not reused).
pub fn thumb_cache_name(rel: &str, len: u64, mtime: u64, size: u32) -> String {
    format!("{:016x}-{len}-{mtime}-{size}-j", fnv1a(rel.as_bytes()))
}

/// Stable 64-bit FNV-1a (used only for cache keys).
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// The thumbnail sizes the window asks for; a video's shape is read from
/// whichever of them is already cached.
const THUMB_SIZES: [u32; 2] = [512, 320];

/// How many pictures of one listing get their size read. Past this the
/// window falls back to a default shape (a folder of tens of thousands of
/// photos still opens at once).
const MAX_MEDIA_DIMS: usize = 4000;

/// Picture sizes already read, by path, size and mtime: opening a folder
/// again reads no headers.
fn dims_cache() -> &'static Mutex<HashMap<(PathBuf, u64, i64), (u32, u32)>> {
    static CACHE: OnceLock<Mutex<HashMap<(PathBuf, u64, i64), (u32, u32)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// One picture of a listing: its index, file, size, mtime and, for a video,
/// the path its thumbnail is cached under.
type DimsJob = (usize, PathBuf, u64, i64, Option<String>);

fn read_dims(chunk: Vec<DimsJob>, thumbs: &Path) -> Vec<(usize, (u32, u32))> {
    let mut out = Vec::with_capacity(chunk.len());
    for (idx, path, len, mtime, video_rel) in chunk {
        let key = (path.clone(), len, mtime);
        let cached = dims_cache().lock().ok().and_then(|c| c.get(&key).copied());
        let dims = cached.or_else(|| match &video_rel {
            None => preview::image_dimensions(&path),
            Some(rel) => THUMB_SIZES.iter().find_map(|&size| {
                let name = thumb_cache_name(rel, len, mtime.max(0) as u64, size);
                preview::image_dimensions(&thumbs.join(name))
            }),
        });
        let Some(d) = dims else { continue };
        if cached.is_none() {
            if let Ok(mut c) = dims_cache().lock() {
                if c.len() > 200_000 {
                    c.clear();
                }
                c.insert(key, d);
            }
        }
        out.push((idx, d));
    }
    out
}

/// Add `w` and `h` (pixels) to the pictures of a listing, so the gallery lays
/// out justified rows before a single thumbnail has loaded. A photo's size
/// comes from its header (no decode); a video's from its cached thumbnail,
/// once there is one (an ffprobe per clip would slow the listing down).
/// `paths[i]` is the file of `entries[i]`.
pub async fn add_media_dims(home: &Path, entries: &mut [Value], paths: &[PathBuf]) {
    let thumbs = thumbs_dir(home);
    let mut jobs: Vec<DimsJob> = Vec::new();
    for (idx, (e, path)) in entries.iter().zip(paths).enumerate() {
        if jobs.len() >= MAX_MEDIA_DIMS {
            break;
        }
        let flag = |k: &str| e.get(k).and_then(Value::as_bool).unwrap_or(false);
        let (image, video) = (flag("is_image"), flag("is_video"));
        if !image && !video {
            continue;
        }
        let Some(rel) = e.get("path").and_then(Value::as_str) else { continue };
        if image && !preview::is_thumbnailable_image(path) {
            continue;
        }
        let len = e.get("size").and_then(Value::as_u64).unwrap_or(0);
        let mtime = e.get("modified").and_then(Value::as_i64).unwrap_or(0);
        jobs.push((idx, path.clone(), len, mtime, video.then(|| rel.to_string())));
    }
    if jobs.is_empty() {
        return;
    }
    // A few blocking workers, 64 files each: header reads are small and many.
    let mut chunks = jobs.chunks(64).map(<[DimsJob]>::to_vec).collect::<Vec<_>>().into_iter();
    let mut set = tokio::task::JoinSet::new();
    for chunk in chunks.by_ref().take(4) {
        let thumbs = thumbs.clone();
        set.spawn_blocking(move || read_dims(chunk, &thumbs));
    }
    let mut found = Vec::new();
    while let Some(res) = set.join_next().await {
        if let Ok(part) = res {
            found.extend(part);
        }
        if let Some(chunk) = chunks.next() {
            let thumbs = thumbs.clone();
            set.spawn_blocking(move || read_dims(chunk, &thumbs));
        }
    }
    for (idx, (w, h)) in found {
        if let Some(obj) = entries.get_mut(idx).and_then(Value::as_object_mut) {
            obj.insert("w".into(), json!(w));
            obj.insert("h".into(), json!(h));
        }
    }
}

/// Immediate child count for a directory (capped). Powers GNOME's "N items".
pub async fn dir_count(path: &Path) -> u64 {
    let mut n = 0u64;
    if let Ok(mut rd) = tokio::fs::read_dir(path).await {
        while let Ok(Some(_)) = rd.next_entry().await {
            n += 1;
            if n >= 9999 {
                break;
            }
        }
    }
    n
}

/// How many subdirectory counts one listing will compute. Counting every
/// child directory scans the whole subtree; capping and running the survivors
/// concurrently keeps a 150-folder open from doing 150 serial readdir walks.
const MAX_DIR_COUNTS: usize = 24;

/// List a directory, folders first then case-insensitive by name.
pub async fn list_dir(home: &Path, dir: &Path) -> Result<Vec<Value>, AppError> {
    let mut entries: Vec<Value> = Vec::new();
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut dirs: Vec<(usize, PathBuf)> = Vec::new();
    let mut rd = tokio::fs::read_dir(dir).await?;
    while let Some(entry) = rd.next_entry().await? {
        let path = entry.path();
        let is_dir = entry.file_type().await.map(|t| t.is_dir()).unwrap_or(false);
        if let Some(v) = entry_json(home, &path).await {
            if is_dir {
                dirs.push((entries.len(), path.clone()));
            }
            entries.push(v);
            paths.push(path);
        }
    }

    let counts: Vec<(usize, u64)> = futures::stream::iter(
        dirs.into_iter()
            .take(MAX_DIR_COUNTS)
            .map(|(idx, path)| async move { (idx, dir_count(&path).await) }),
    )
    .buffer_unordered(8)
    .collect()
    .await;
    for (idx, count) in counts {
        if let Some(obj) = entries.get_mut(idx).and_then(Value::as_object_mut) {
            obj.insert("count".into(), json!(count));
        }
    }

    add_media_dims(home, &mut entries, &paths).await;

    entries.sort_by(|a, b| {
        let ad = a.get("kind").and_then(|k| k.as_str()) == Some("dir");
        let bd = b.get("kind").and_then(|k| k.as_str()) == Some("dir");
        bd.cmp(&ad).then_with(|| {
            let an = a.get("name").and_then(|n| n.as_str()).unwrap_or("");
            let bn = b.get("name").and_then(|n| n.as_str()).unwrap_or("");
            an.to_lowercase().cmp(&bn.to_lowercase())
        })
    });
    Ok(entries)
}

fn split_ext(name: &str) -> (String, String) {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => (stem.to_string(), ext.to_string()),
        _ => (name.to_string(), String::new()),
    }
}

async fn exists(path: &Path) -> bool {
    tokio::fs::symlink_metadata(path).await.is_ok()
}

/// Pick a non-colliding destination inside `dir` for `name`.
async fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !exists(&first).await {
        return first;
    }
    let (stem, ext) = split_ext(name);
    for n in 1..10_000u32 {
        let fname = if ext.is_empty() {
            format!("{stem}.{n}")
        } else {
            format!("{stem}.{n}.{ext}")
        };
        let candidate = dir.join(&fname);
        if !exists(&candidate).await {
            return candidate;
        }
    }
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    dir.join(format!("{stem}-{ts}"))
}

/// Move or rename an entry. Across filesystems (home ↔ a USB drive) a rename
/// cannot work, so the entry is copied and the original removed.
pub async fn move_entry(from: &Path, to: &Path) -> Result<(), AppError> {
    match tokio::fs::rename(from, to).await {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {
            copy_entry(from, to).await?;
            delete_permanent(from).await
        }
        Err(e) => Err(e.into()),
    }
}

/// Move an entry into the user's `.Trash`, returning its new home-relative path.
pub async fn move_to_trash(home: &Path, path: &Path) -> Result<String, AppError> {
    let trash = home.join(TRASH_DIR);
    tokio::fs::create_dir_all(&trash).await?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "item".into());
    let dest = unique_path(&trash, &name).await;
    tokio::fs::rename(path, &dest).await?;
    Ok(rel_display(home, &dest))
}

/// Whether a user-supplied home-relative path names `.Trash` or something
/// inside it. The path is normalised first, so `./.Trash/x` and `.Trash//x`
/// count too.
pub fn is_in_trash(rel: &str) -> bool {
    clean_rel(rel)
        .ok()
        .and_then(|p| p.components().next().map(|c| c.as_os_str() == TRASH_DIR))
        .unwrap_or(false)
}

/// The path of a trashed entry relative to `.Trash`. Accepts the bare entry
/// name (`x`) and the home-relative path `file_delete` returns (`.Trash/x`,
/// `./.Trash/x`). Refuses an empty result (that would be the Trash itself).
pub fn trash_entry_rel(name: &str) -> Result<String, AppError> {
    let clean = clean_rel(name)?;
    let inner = clean.strip_prefix(TRASH_DIR).unwrap_or(&clean);
    let out = inner.to_string_lossy().into_owned();
    if out.is_empty() {
        return Err(AppError::BadRequest("name of a trashed entry required".into()));
    }
    Ok(out)
}

/// Restore a trashed entry back to the home root. `name` is the entry name
/// inside `.Trash` or its `.Trash/`-prefixed home-relative path.
pub async fn restore_from_trash(home: &Path, name: &str) -> Result<String, AppError> {
    let trash = home.join(TRASH_DIR);
    let src = resolve(&trash, &trash_entry_rel(name)?).await?;
    if !exists(&src).await {
        return Err(AppError::NotFound("not in trash".into()));
    }
    let file_name = src
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "restored".into());
    let dest = unique_path(home, &file_name).await;
    tokio::fs::rename(&src, &dest).await?;
    Ok(rel_display(home, &dest))
}

/// Permanently remove a file or directory (used when deleting from Trash).
pub async fn delete_permanent(path: &Path) -> Result<(), AppError> {
    let meta = tokio::fs::symlink_metadata(path).await?;
    if meta.is_dir() {
        tokio::fs::remove_dir_all(path).await?;
    } else {
        tokio::fs::remove_file(path).await?;
    }
    Ok(())
}

/// Empty the trash. Idempotent.
pub async fn empty_trash(home: &Path) -> Result<(), AppError> {
    let trash = home.join(TRASH_DIR);
    if exists(&trash).await {
        tokio::fs::remove_dir_all(&trash).await?;
    }
    tokio::fs::create_dir_all(&trash).await?;
    Ok(())
}

/// Recursively copy a file or directory tree.
pub async fn copy_entry(src: &Path, dest: &Path) -> Result<(), AppError> {
    let meta = tokio::fs::symlink_metadata(src).await?;
    if meta.is_dir() {
        tokio::fs::create_dir_all(dest).await?;
        let mut rd = tokio::fs::read_dir(src).await?;
        while let Some(entry) = rd.next_entry().await? {
            let child = dest.join(entry.file_name());
            Box::pin(copy_entry(&entry.path(), &child)).await?;
        }
    } else {
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::copy(src, dest).await?;
    }
    Ok(())
}

/// Recursively search `start` for names containing `query` (case-insensitive).
/// Bounded by depth and node count; skips `.Trash` and `.cache`.
pub async fn search(
    home: &Path,
    start: &Path,
    query: &str,
    limit: usize,
) -> Result<Vec<Value>, AppError> {
    const MAX_DEPTH: usize = 8;
    const MAX_NODES: usize = 50_000;
    let needle = query.to_lowercase();
    let mut out: Vec<Value> = Vec::new();
    let mut paths: Vec<PathBuf> = Vec::new();
    // Breadth first, so `~/Documents/x` is found before the walk spends its
    // node budget inside a source tree; a depth-first walk of a real home ran
    // out in `~/.cache` or a repo and missed a document one level down.
    let mut queue: std::collections::VecDeque<(PathBuf, usize)> =
        std::collections::VecDeque::from([(start.to_path_buf(), 0)]);
    let mut visited = 0usize;

    while let Some((dir, depth)) = queue.pop_front() {
        if depth > MAX_DEPTH || out.len() >= limit || visited >= MAX_NODES {
            break;
        }
        let mut rd = match tokio::fs::read_dir(&dir).await {
            Ok(rd) => rd,
            Err(_) => continue,
        };
        while let Some(entry) = rd.next_entry().await.ok().flatten() {
            visited += 1;
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == TRASH_DIR || name == CACHE_DIR {
                continue;
            }
            if name.to_lowercase().contains(&needle) {
                if let Some(v) = entry_json(home, &path).await {
                    out.push(v);
                    paths.push(path.clone());
                }
                if out.len() >= limit {
                    break;
                }
            }
            let is_dir = entry
                .file_type()
                .await
                .map(|t| t.is_dir())
                .unwrap_or(false);
            // Hidden folders and build output are matched by name but not
            // walked: they hold most of a home's entries and none of its documents.
            if is_dir && !search_skips(&name) {
                queue.push_back((path, depth + 1));
            }
        }
    }
    add_media_dims(home, &mut out, &paths).await;
    Ok(out)
}

fn search_skips(dir_name: &str) -> bool {
    dir_name.starts_with('.')
        || matches!(dir_name, "node_modules" | "target" | "__pycache__")
}

/// The most recently modified files under the classic home folders (Desktop,
/// Documents, …), newest first — the Files window's "Recent" place and the
/// launcher's recent files.
///
/// Only the classic folders are walked, never the whole home: a real OS home
/// holds source trees and build output whose churn is not "recent work".
/// Hidden entries are skipped, and the walk is bounded by depth and node count
/// so a huge Downloads folder cannot stall the request.
/// Total and available bytes of the filesystem holding `path` (statvfs;
/// "available" is what an unprivileged user may still write).
pub fn disk_space(path: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: a valid C string and a zeroed out-struct of the right type.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let frsize = if st.f_frsize > 0 { st.f_frsize } else { st.f_bsize } as u64;
    Some((st.f_blocks as u64 * frsize, st.f_bavail as u64 * frsize))
}

pub async fn recent(home: &Path, limit: usize) -> Result<Vec<Value>, AppError> {
    const MAX_DEPTH: usize = 6;
    const MAX_NODES: usize = 20_000;
    let mut found: Vec<(SystemTime, PathBuf)> = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> =
        CLASSIC_DIRS.iter().map(|dir| (home.join(dir), 0)).collect();
    let mut visited = 0usize;

    while let Some((dir, depth)) = stack.pop() {
        if visited >= MAX_NODES {
            break;
        }
        let mut rd = match tokio::fs::read_dir(&dir).await {
            Ok(rd) => rd,
            Err(_) => continue,
        };
        while let Some(entry) = rd.next_entry().await.ok().flatten() {
            visited += 1;
            if visited >= MAX_NODES {
                break;
            }
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            // `file_type` does not follow symlinks: a link is neither walked
            // (no escaping the classic folders) nor listed.
            let Ok(ft) = entry.file_type().await else {
                continue;
            };
            if ft.is_dir() {
                if depth < MAX_DEPTH {
                    stack.push((entry.path(), depth + 1));
                }
            } else if ft.is_file() {
                if let Ok(modified) = entry.metadata().await.and_then(|m| m.modified()) {
                    found.push((modified, entry.path()));
                }
            }
        }
    }

    found.sort_by(|a, b| b.0.cmp(&a.0));
    let mut out = Vec::with_capacity(limit.min(found.len()));
    let mut paths = Vec::with_capacity(out.capacity());
    for (_, path) in found.into_iter().take(limit) {
        if let Some(v) = entry_json(home, &path).await {
            out.push(v);
            paths.push(path);
        }
    }
    add_media_dims(home, &mut out, &paths).await;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_space_reads_the_filesystem() {
        let (total, free) = disk_space(&std::env::temp_dir()).expect("statvfs on the temp dir");
        assert!(total > 0 && free <= total);
        assert!(disk_space(Path::new("/no/such/place/at/all")).is_none());
    }

    #[test]
    fn trash_paths_are_normalised() {
        assert!(is_in_trash(".Trash"));
        assert!(is_in_trash(".Trash/x"));
        assert!(is_in_trash("./.Trash/x"));
        assert!(is_in_trash(".Trash//x"));
        assert!(!is_in_trash("Documents/.Trash/x"));
        assert!(!is_in_trash(".Trashy"));
        assert_eq!(trash_entry_rel("x").unwrap(), "x");
        assert_eq!(trash_entry_rel(".Trash/x").unwrap(), "x");
        assert_eq!(trash_entry_rel("./.Trash/x").unwrap(), "x");
        assert!(trash_entry_rel(".Trash").is_err());
        assert!(trash_entry_rel(".Trash/../y").is_err());
    }

    #[tokio::test]
    async fn search_finds_a_shallow_document_past_a_huge_hidden_tree() {
        let home = std::env::temp_dir().join(format!("shiny-files-search-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("Documents")).unwrap();
        std::fs::write(home.join("Documents/Scacchi: la partita infinita.odp"), b"x").unwrap();
        // More entries than the node budget, where a depth-first walk went first.
        for tree in [".local/share/big", "repo/target/debug"] {
            let dir = home.join(tree);
            std::fs::create_dir_all(&dir).unwrap();
            for i in 0..30_000 {
                std::fs::write(dir.join(format!("f{i}")), b"").unwrap();
            }
        }
        let hits = search(&home, &home, "scacchi", 100).await.unwrap();
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert!(hits[0].to_string().contains("partita infinita"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[tokio::test]
    async fn restore_accepts_the_path_move_to_trash_returns() {
        let home = std::env::temp_dir().join(format!("shiny-files-trash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        for name in ["a.txt", "b.txt"] {
            std::fs::write(home.join(name), b"x").unwrap();
        }
        let ta = move_to_trash(&home, &home.join("a.txt")).await.unwrap();
        assert_eq!(ta, ".Trash/a.txt");
        assert_eq!(restore_from_trash(&home, &ta).await.unwrap(), "a.txt");
        move_to_trash(&home, &home.join("b.txt")).await.unwrap();
        assert_eq!(restore_from_trash(&home, "b.txt").await.unwrap(), "b.txt");
        assert!(home.join("a.txt").exists() && home.join("b.txt").exists());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[tokio::test]
    async fn recent_lists_newest_first_and_skips_hidden_and_outside_files() {
        let home = std::env::temp_dir().join(format!("shiny-files-recent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("Documents/Notes")).unwrap();
        std::fs::create_dir_all(home.join("Pictures/.hidden")).unwrap();
        std::fs::create_dir_all(home.join("src")).unwrap();

        let older = home.join("Documents/old.odt");
        let newer = home.join("Documents/Notes/new.txt");
        std::fs::write(&older, b"old").unwrap();
        std::fs::write(&newer, b"new").unwrap();
        std::fs::write(home.join("Pictures/.hidden/secret.png"), b"x").unwrap();
        std::fs::write(home.join("Documents/.dotfile"), b"x").unwrap();
        // Outside the classic folders: never listed.
        std::fs::write(home.join("src/main.rs"), b"fn main() {}").unwrap();

        let past = SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options()
            .write(true)
            .open(&older)
            .unwrap()
            .set_modified(past)
            .unwrap();

        let list = recent(&home, 10).await.unwrap();
        let paths: Vec<&str> = list.iter().filter_map(|v| v["path"].as_str()).collect();
        assert_eq!(paths, vec!["Documents/Notes/new.txt", "Documents/old.odt"]);

        let one = recent(&home, 1).await.unwrap();
        assert_eq!(one.len(), 1);

        let _ = std::fs::remove_dir_all(&home);
    }
}
