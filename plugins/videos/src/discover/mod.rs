//! Discover: free, legal videos to stream next to the library.
//!
//! Seven sources, none needing a key:
//!
//! - **Internet Archive** (`archive.rs`): public-domain feature films,
//!   cartoons, the Prelinger archive, classic TV, silent films.
//! - **PeerTube** (`peertube.rs`): videos their makers publish on the
//!   federated PeerTube instances, found through Sepia Search; each video
//!   plays from its own instance.
//! - **Wikimedia Commons** (`commons.rs`): freely licensed videos (nature,
//!   space, history), played from Wikimedia's own WebM transcodes.
//! - **NASA** (`nasa.rs`): the NASA Image and Video Library, public domain.
//! - **TED** (`ted.rs`): TED's video podcast feeds (MP4, CC BY-NC-ND 4.0).
//! - **Video podcasts** (`podcast.rs`, feeds read by `feed.rs`): shows found
//!   through the iTunes Search API, a starter list, the user's subscriptions.
//! - **YouTube** (`youtube.rs`, ranked by `youtube_suggest.rs`): search,
//!   "up next" and a personal home; it plays in YouTube's embed player, so
//!   its videos carry `kind: "youtube"` and it is not in [`SOURCES`] (the
//!   window reaches it through `/api/videos/youtube/...`).
//!
//! Results are [`DVideo`]s with ids `<source>:<source id>` (`archive:night_of_the_living_dead`,
//! `peertube:video.blender.org/<uuid>`, `commons:<page id>`, `nasa:<nasa id>`).
//! A browse page may not know a video's stream URL yet (the Archive and
//! PeerTube list items, the file is picked from the item's own record):
//! [`resolve`] asks the source for it and turns the video into a
//! `videos_items` row, so the player, the history, favourites and lists take
//! it like a file. The stream itself never passes through the plugin: the
//! player loads it from the source.

pub mod archive;
pub mod commons;
pub mod feed;
pub mod nasa;
pub mod peertube;
pub mod podcast;
pub mod ted;
pub mod youtube;
pub mod youtube_suggest;

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value as Json};

use shiny_plugin_sdk::db::{Db, Value};
use shiny_plugin_sdk::errors::AppError;
use shiny_plugin_sdk::util::as_text;

use crate::library::{self, Item};

pub const USER_AGENT: &str = "LiteAura-Videos/0.1 (https://github.com/askscience/liteaura)";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    Archive,
    Peertube,
    Commons,
    Nasa,
    Ted,
    Podcast,
    Youtube,
}

/// The sources the window browses alike (all play in a `<video>`).
pub const SOURCES: &[Source] = &[Source::Archive, Source::Peertube, Source::Commons, Source::Nasa, Source::Ted, Source::Podcast];

impl Source {
    pub fn parse(s: &str) -> Option<Source> {
        match s.trim().to_ascii_lowercase().as_str() {
            "archive" | "internet archive" | "internetarchive" | "ia" => Some(Source::Archive),
            "peertube" | "sepia" => Some(Source::Peertube),
            "commons" | "wikimedia" | "wikimedia commons" | "wikipedia" => Some(Source::Commons),
            "nasa" => Some(Source::Nasa),
            "ted" => Some(Source::Ted),
            "podcast" | "podcasts" => Some(Source::Podcast),
            "youtube" | "yt" => Some(Source::Youtube),
            _ => None,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Source::Archive => "archive",
            Source::Peertube => "peertube",
            Source::Commons => "commons",
            Source::Nasa => "nasa",
            Source::Ted => "ted",
            Source::Podcast => "podcast",
            Source::Youtube => "youtube",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Source::Archive => "Internet Archive",
            Source::Peertube => "PeerTube",
            Source::Commons => "Wikimedia Commons",
            Source::Nasa => "NASA",
            Source::Ted => "TED",
            Source::Podcast => "Video podcasts",
            Source::Youtube => "YouTube",
        }
    }

    /// The views (categories) each source offers, the first the default.
    pub fn views(self) -> &'static [&'static str] {
        match self {
            Source::Archive => archive::VIEWS,
            Source::Peertube => peertube::VIEWS,
            Source::Commons => commons::VIEWS,
            Source::Nasa => nasa::VIEWS,
            Source::Ted => ted::VIEWS,
            Source::Podcast => podcast::VIEWS,
            Source::Youtube => youtube::VIEWS,
        }
    }

    /// How its videos play: `video` (a `<video>`) or `youtube` (the embed).
    pub fn kind(self) -> &'static str {
        match self {
            Source::Youtube => "youtube",
            _ => "video",
        }
    }
}

/// One video from a source.
#[derive(Debug, Clone, Default, Serialize)]
pub struct DVideo {
    /// `<source>:<source id>`.
    pub id: String,
    pub source: String,
    pub source_id: String,
    pub title: String,
    /// The maker: a channel, an uploader, a NASA centre.
    pub author: String,
    pub year: i64,
    pub duration_s: i64,
    pub artwork: String,
    pub description: String,
    /// The licence's short name, empty when the source gives none.
    pub license: String,
    pub license_url: String,
    pub page_url: String,
    /// What the player loads; empty until [`resolve`] found it.
    pub stream_url: String,
    /// A subtitle file (SRT or WebVTT) the source offers, if any.
    pub captions_url: String,
    /// How it plays: `video` or `youtube` (then `stream_url` is the embed).
    pub kind: String,
    /// Unix seconds it was published, when the source dates it (podcasts).
    #[serde(skip_serializing_if = "is_zero")]
    pub published: i64,
    /// The show or feed it belongs to (podcasts, TED).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub show: String,
    /// Who to credit besides the author (TED).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub attribution: String,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// A page of results.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Page {
    pub source: String,
    pub view: String,
    pub videos: Vec<DVideo>,
    pub has_more: bool,
}

/// What to list.
#[derive(Debug, Clone, Default)]
pub struct Query {
    /// One of the source's [`Source::views`]; ignored while searching.
    pub view: String,
    pub query: String,
    pub limit: usize,
    pub offset: usize,
}

impl Query {
    pub fn limit(&self) -> usize {
        if self.limit == 0 { 24 } else { self.limit.clamp(1, 50) }
    }

    pub fn offset(&self) -> usize {
        self.offset.min(2000)
    }

    pub fn view_or(&self, views: &[&'static str]) -> &'static str {
        views.iter().copied().find(|v| *v == self.view).unwrap_or(views[0])
    }
}

/// What a discover id names: the source and its own id.
pub fn parse_id(id: &str) -> Option<(Source, String)> {
    let (src, rest) = id.trim().split_once(':')?;
    let source = Source::parse(src)?;
    let rest = rest.trim();
    if rest.is_empty() || rest.len() > 400 || rest.chars().any(|c| c.is_control()) {
        return None;
    }
    let ok = match source {
        Source::Archive => archive::valid_identifier(rest),
        Source::Peertube => peertube::split_id(rest).is_some(),
        Source::Commons => rest.chars().all(|c| c.is_ascii_digit()) && rest.len() <= 12,
        Source::Nasa => nasa::valid_id(rest),
        Source::Ted => ted::valid_id(rest),
        Source::Podcast => podcast::split_id(rest).is_some(),
        Source::Youtube => youtube::valid_id(rest),
    };
    ok.then(|| (source, rest.to_string()))
}

/// An `https://` URL as it is, anything else `None` (the window loads these
/// into `<img>` and `<video>`).
pub fn safe_https(url: &str) -> Option<String> {
    let u = url.trim();
    (u.starts_with("https://") && u.len() < 2048 && !u.chars().any(|c| c.is_control() || c == ' ')).then(|| u.to_string())
}

/// Licence pages are often `http://creativecommons.org/...`: links only.
pub fn safe_link(url: &str) -> Option<String> {
    let u = url.trim();
    if u.starts_with("http://") && u.len() < 2048 && !u.chars().any(|c| c.is_control() || c == ' ') {
        return Some(u.to_string());
    }
    safe_https(u)
}

/// A Creative Commons or public-domain URL → a short name
/// (`CC BY-SA 4.0`, `CC0`, `Public domain`); `None` for anything else.
pub fn license_name(url: &str) -> Option<String> {
    let u = url.trim().to_ascii_lowercase();
    let rest = u.split("creativecommons.org/").nth(1)?;
    let parts: Vec<&str> = rest.split('/').filter(|p| !p.is_empty()).collect();
    match parts.as_slice() {
        ["publicdomain", "zero", ver, ..] => Some(format!("CC0 {ver}")),
        ["publicdomain", "zero"] => Some("CC0".into()),
        ["publicdomain", ..] | ["licenses", "publicdomain", ..] => Some("Public domain".into()),
        ["licenses", kind, ver, ..] => Some(format!("CC {} {ver}", kind.to_ascii_uppercase())),
        ["licenses", kind] => Some(format!("CC {}", kind.to_ascii_uppercase())),
        _ => None,
    }
}

/// Plain text out of a bit of HTML (Commons and the Archive describe in HTML).
pub fn strip_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                out.push(' ');
            }
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    let decoded = out
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ");
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn clip(s: &str, n: usize) -> String {
    let t = s.trim();
    if t.chars().count() <= n {
        t.to_string()
    } else {
        let mut c: String = t.chars().take(n).collect();
        c.push('…');
        c
    }
}

/// The shared HTTP client: the plugin's User-Agent, short timeouts.
pub fn http() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(Duration::from_secs(15))
            .connect_timeout(Duration::from_secs(8))
            .build()
            .unwrap_or_default()
    })
}

pub async fn get_json(url: &str) -> Result<Json, AppError> {
    let resp = http().get(url).send().await.map_err(AppError::Http)?;
    let status = resp.status();
    if !status.is_success() {
        return Err(AppError::Internal(format!("the source answered {status}")));
    }
    resp.json::<Json>().await.map_err(|e| AppError::Internal(format!("unreadable answer: {e}")))
}

/// Browse results kept briefly, so resolving one does not lose what the
/// list already knew (a title, an artwork, a licence).
fn seen() -> &'static Mutex<HashMap<String, DVideo>> {
    static S: OnceLock<Mutex<HashMap<String, DVideo>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

pub(crate) fn remember(videos: &[DVideo]) {
    if let Ok(mut s) = seen().lock() {
        if s.len() > 4000 {
            s.clear();
        }
        for v in videos {
            s.insert(v.id.clone(), v.clone());
        }
    }
}

fn recall(id: &str) -> Option<DVideo> {
    seen().lock().ok()?.get(id).cloned()
}

/// List videos from one source.
pub async fn browse(source: Source, q: &Query) -> Result<Page, AppError> {
    let page = match source {
        Source::Archive => archive::browse(q).await?,
        Source::Peertube => peertube::browse(q).await?,
        Source::Commons => commons::browse(q).await?,
        Source::Nasa => nasa::browse(q).await?,
        Source::Ted => ted::browse(q).await?,
        Source::Podcast => podcast::browse(q).await?,
        Source::Youtube => youtube::browse(q).await?,
    };
    let mut page = page;
    for v in &mut page.videos {
        if v.kind.is_empty() {
            v.kind = source.kind().into();
        }
    }
    remember(&page.videos);
    Ok(page)
}

/// A video with its stream URL, from the source.
pub async fn detail(id: &str) -> Result<DVideo, AppError> {
    let (source, sid) = parse_id(id).ok_or_else(|| AppError::BadRequest("unknown video id".into()))?;
    let known = recall(id);
    let mut v = match source {
        Source::Archive => archive::detail(&sid).await?,
        Source::Peertube => peertube::detail(&sid).await?,
        Source::Commons => commons::detail(&sid).await?,
        Source::Nasa => nasa::detail(&sid, known.as_ref()).await?,
        // A podcast episode or a talk the list already had needs no fetch.
        Source::Ted | Source::Podcast if known.as_ref().is_some_and(|k| safe_https(&k.stream_url).is_some()) => {
            known.clone().unwrap_or_default()
        }
        Source::Ted => ted::detail(&sid).await?,
        Source::Podcast => podcast::detail(&sid).await?,
        Source::Youtube => match known.clone() {
            Some(k) => k,
            None => youtube::detail(&sid).await?,
        },
    };
    if v.kind.is_empty() {
        v.kind = source.kind().into();
    }
    if let Some(k) = known {
        if v.artwork.is_empty() {
            v.artwork = k.artwork;
        }
        if v.author.is_empty() {
            v.author = k.author;
        }
        if v.duration_s == 0 {
            v.duration_s = k.duration_s;
        }
        if v.license.is_empty() {
            v.license = k.license;
            v.license_url = k.license_url;
        }
    }
    if safe_https(&v.stream_url).is_none() {
        return Err(AppError::NotFound("this video has no stream the player can open".into()));
    }
    remember(std::slice::from_ref(&v));
    Ok(v)
}

/// The pseudo path a stored Discover video has.
pub fn row_path(id: &str) -> String {
    format!("discover:{id}")
}

/// Store a video as the user's row (or refresh the row it already has).
pub fn store(db: &Db, uid: &str, v: &DVideo) -> Result<String, AppError> {
    let path = row_path(&v.id);
    let rows = db.query("SELECT id FROM videos_items WHERE user_id = ?1 AND path = ?2", &[Value::text(uid), Value::text(&path)])?;
    let id = rows.first().map(|r| as_text(&r[0])).unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    db.execute(
        "INSERT INTO videos_items (id, user_id, path, ext, title, year, duration_ms, external, source, source_id, \
           remote_url, artwork_url, author, description, license, license_url, page_url, captions_url, probed) \
         VALUES (?1, ?2, ?3, 'mp4', ?4, ?5, ?6, 1, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, 1) \
         ON CONFLICT(user_id, path) DO UPDATE SET title = excluded.title, year = excluded.year, \
           duration_ms = CASE WHEN excluded.duration_ms > 0 THEN excluded.duration_ms ELSE videos_items.duration_ms END, \
           remote_url = excluded.remote_url, artwork_url = excluded.artwork_url, author = excluded.author, \
           description = excluded.description, license = excluded.license, license_url = excluded.license_url, \
           page_url = excluded.page_url, captions_url = excluded.captions_url",
        &[
            Value::text(&id),
            Value::text(uid),
            Value::text(&path),
            Value::text(clip(&v.title, 300)),
            Value::Int(v.year),
            Value::Int(v.duration_s * 1000),
            Value::text(&v.source),
            Value::text(&v.source_id),
            Value::text(&v.stream_url),
            Value::text(safe_https(&v.artwork).unwrap_or_default()),
            Value::text(clip(&v.author, 200)),
            Value::text(clip(&v.description, 4000)),
            Value::text(&v.license),
            Value::text(safe_link(&v.license_url).unwrap_or_default()),
            Value::text(safe_link(&v.page_url).unwrap_or_default()),
            Value::text(safe_https(&v.captions_url).unwrap_or_default()),
        ],
    )?;
    Ok(id)
}

/// Turn discover ids into playable rows, in order (ids that fail are left
/// out; the count of failures comes back too).
pub async fn resolve(db: &Db, uid: &str, ids: &[String]) -> Result<(Vec<Item>, usize), AppError> {
    let mut out = Vec::new();
    let mut failed = 0;
    for id in ids.iter().take(50) {
        // A row stored earlier plays again without asking the source.
        let rows = db.query(
            "SELECT id FROM videos_items WHERE user_id = ?1 AND path = ?2 AND remote_url <> ''",
            &[Value::text(uid), Value::text(row_path(id))],
        )?;
        if let Some(r) = rows.first() {
            if let Some(it) = library::item(db, uid, &as_text(&r[0]))? {
                out.push(it);
                continue;
            }
        }
        // An episode's feed URL may only be in the table (after a restart).
        if let Some((Source::Podcast, sid)) = parse_id(id) {
            if let Some((fkey, _)) = podcast::split_id(&sid) {
                podcast::url_from_db(db, fkey);
            }
        }
        match detail(id).await {
            Ok(v) => {
                let row = store(db, uid, &v)?;
                if let Some(it) = library::item(db, uid, &row)? {
                    out.push(it);
                }
            }
            Err(_) => failed += 1,
        }
    }
    Ok((out, failed))
}

/// The short form the assistant reads.
pub fn brief(v: &DVideo) -> Json {
    let mut out = json!({ "id": v.id, "title": v.title, "source": v.source });
    if !v.author.is_empty() {
        out["by"] = json!(v.author);
    }
    if v.year > 0 {
        out["year"] = json!(v.year);
    }
    if v.duration_s > 0 {
        out["minutes"] = json!((v.duration_s + 30) / 60);
    }
    if !v.license.is_empty() {
        out["license"] = json!(v.license);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_parse_per_source() {
        assert_eq!(parse_id("archive:night_of_the_living_dead"), Some((Source::Archive, "night_of_the_living_dead".into())));
        assert!(parse_id("archive:../etc").is_none());
        assert!(parse_id("peertube:video.blender.org/b29290cc-dc51-4a12-bcb2-2aa5fece7605").is_some());
        assert!(parse_id("peertube:localhost/abc").is_none());
        assert!(parse_id("peertube:10.0.0.1/b29290cc-dc51-4a12-bcb2-2aa5fece7605").is_none());
        assert_eq!(parse_id("commons:12345"), Some((Source::Commons, "12345".into())));
        assert!(parse_id("commons:File:x.webm").is_none());
        assert!(parse_id("nasa:NDTV000908_Apollo Digest").is_some());
        assert!(parse_id("youtube:abc").is_none());
        assert_eq!(parse_id("youtube:dQw4w9WgXcQ"), Some((Source::Youtube, "dQw4w9WgXcQ".into())));
        assert_eq!(parse_id("ted:126384"), Some((Source::Ted, "126384".into())));
        assert!(parse_id("ted:../x").is_none());
        assert!(parse_id("podcast:0123456789abcdef/fedcba9876543210").is_some());
        assert!(parse_id("podcast:https://x.org/feed").is_none());
        assert!(parse_id("nasa:").is_none());
    }

    #[test]
    fn licences_get_short_names() {
        assert_eq!(license_name("http://creativecommons.org/licenses/by-sa/4.0/").as_deref(), Some("CC BY-SA 4.0"));
        assert_eq!(license_name("https://creativecommons.org/publicdomain/zero/1.0/deed.en").as_deref(), Some("CC0 1.0"));
        assert_eq!(license_name("http://creativecommons.org/publicdomain/mark/1.0/").as_deref(), Some("Public domain"));
        assert_eq!(license_name("http://creativecommons.org/licenses/publicdomain/").as_deref(), Some("Public domain"));
        assert_eq!(license_name("https://example.org/terms"), None);
    }

    #[test]
    fn html_becomes_text() {
        assert_eq!(strip_html("<a href=\"x\">NASA</a> &amp; <b>ESA</b>"), "NASA & ESA");
        assert_eq!(clip("abcdef", 3), "abc…");
        assert!(safe_https("http://x").is_none());
        assert!(safe_link("http://creativecommons.org/x").is_some());
    }
}
