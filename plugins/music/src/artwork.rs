//! MusicBrainz and the Cover Art Archive: the radio's now-playing artwork and
//! the library's missing tags and covers. Done here rather than in the window
//! because MusicBrainz asks every client to identify itself with a
//! User-Agent, which a browser page cannot set, and to send at most one
//! request per second (`musicbrainz_turn`). Radio results are cached for the
//! session; library results are cached in the database and on disk by the
//! caller (`enrich.rs`).

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde_json::Value;
use shiny_plugin_sdk::services::percent_encode;

/// "Artist — Title" / "Artist - Title" → (artist, title); a title without
/// a separator has no artist.
pub fn split_track_title(raw: &str) -> (Option<String>, String) {
    let raw = raw.trim();
    for sep in [" — ", " – ", " - "] {
        if let Some((artist, title)) = raw.split_once(sep) {
            let (artist, title) = (artist.trim(), title.trim());
            if !artist.is_empty() && !title.is_empty() {
                return (Some(artist.to_string()), title.to_string());
            }
        }
    }
    (None, raw.to_string())
}

/// The MusicBrainz search for a recording, quoted as Lucene phrases.
pub fn recording_query(artist: Option<&str>, title: &str) -> String {
    let q = |s: &str| s.replace(['\\', '"'], " ");
    match artist {
        Some(a) => format!("recording:\"{}\" AND artist:\"{}\"", q(title), q(a)),
        None => format!("recording:\"{}\"", q(title)),
    }
}

/// The User-Agent MusicBrainz asks every client to send.
pub const USER_AGENT: &str = "LiteAura-Music/0.1 (https://github.com/askscience/liteaura)";

fn client() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .timeout(Duration::from_secs(8))
            .build()
            .unwrap_or_default()
    })
}

/// MusicBrainz allows one request per second per client: every call to
/// musicbrainz.org waits its turn here (the Cover Art Archive has no such
/// limit, but library lookups go one album at a time anyway).
async fn musicbrainz_turn() {
    static NEXT: OnceLock<tokio::sync::Mutex<Option<std::time::Instant>>> = OnceLock::new();
    let lock = NEXT.get_or_init(|| tokio::sync::Mutex::new(None));
    let mut next = lock.lock().await;
    if let Some(at) = *next {
        let now = std::time::Instant::now();
        if at > now {
            tokio::time::sleep(at - now).await;
        }
    }
    *next = Some(std::time::Instant::now() + Duration::from_millis(1100));
}

fn cache() -> &'static Mutex<HashMap<String, Option<String>>> {
    static C: OnceLock<Mutex<HashMap<String, Option<String>>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

async fn get_json(url: &str) -> Option<Value> {
    if url.starts_with("https://musicbrainz.org/") {
        musicbrainz_turn().await;
    }
    let resp = client().get(url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    resp.json().await.ok()
}

/// The front cover's URL for a track, or None (also remembered: a track
/// without a cover is not looked up again).
pub async fn cover_for(artist: Option<&str>, title: &str) -> Option<String> {
    let title = title.trim();
    if title.is_empty() {
        return None;
    }
    let key = format!("{}|{}", artist.unwrap_or("").to_lowercase(), title.to_lowercase());
    if let Some(hit) = cache().lock().ok().and_then(|c| c.get(&key).cloned()) {
        return hit;
    }
    let found = async {
        let q = recording_query(artist, title);
        let mb = get_json(&format!(
            "https://musicbrainz.org/ws/2/recording/?query={}&fmt=json&limit=1",
            percent_encode(&q)
        ))
        .await?;
        let release = mb["recordings"][0]["releases"][0]["id"].as_str()?.to_string();
        let caa = get_json(&format!("https://coverartarchive.org/release/{}", percent_encode(&release))).await?;
        let images = caa["images"].as_array()?;
        let front = images.iter().find(|i| i["front"].as_bool() == Some(true)).or(images.first())?;
        front["thumbnails"]["large"].as_str().or(front["image"].as_str()).map(str::to_string)
    }
    .await;
    if let Ok(mut c) = cache().lock() {
        if c.len() > 256 {
            c.clear();
        }
        c.insert(key, found.clone());
    }
    found
}

/// What MusicBrainz knows about a track or an album, for filling the gaps of
/// a local file's tags (shown beside them, never written to the file unless
/// the user asks).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Found {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub year: i64,
    pub release: String,
}

/// Lucene phrase quoting for a MusicBrainz query value.
fn phrase(s: &str) -> String {
    s.replace(['\\', '"'], " ")
}

fn year_of(date: Option<&str>) -> i64 {
    date.and_then(|d| d.get(..4)).and_then(|y| y.parse().ok()).unwrap_or(0)
}

fn credit(v: &Value) -> String {
    v["artist-credit"]
        .as_array()
        .map(|parts| {
            parts
                .iter()
                .map(|p| format!("{}{}", p["name"].as_str().unwrap_or(""), p["joinphrase"].as_str().unwrap_or("")))
                .collect::<String>()
        })
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// Parse a `/ws/2/release` search answer: the first release scoring 90+.
pub fn parse_release_search(v: &Value) -> Option<Found> {
    let r = v["releases"].as_array()?.iter().find(|r| r["score"].as_i64().unwrap_or(100) >= 90)?;
    Some(Found {
        title: String::new(),
        artist: credit(r),
        album: r["title"].as_str().unwrap_or("").to_string(),
        year: year_of(r["date"].as_str()),
        release: r["id"].as_str()?.to_string(),
    })
}

/// Parse a `/ws/2/recording` search answer: the first recording scoring 90+,
/// on its earliest release that has an id.
pub fn parse_recording_search(v: &Value) -> Option<Found> {
    let r = v["recordings"].as_array()?.iter().find(|r| r["score"].as_i64().unwrap_or(100) >= 90)?;
    let releases = r["releases"].as_array();
    let release = releases.and_then(|rs| {
        let mut rs: Vec<&Value> = rs.iter().filter(|x| x["id"].is_string()).collect();
        rs.sort_by_key(|x| {
            let y = year_of(x["date"].as_str());
            if y == 0 { i64::MAX } else { y }
        });
        rs.first().copied()
    });
    Some(Found {
        title: r["title"].as_str().unwrap_or("").to_string(),
        artist: credit(r),
        album: release.and_then(|x| x["title"].as_str()).unwrap_or("").to_string(),
        year: match year_of(r["first-release-date"].as_str()) {
            0 => release.map(|x| year_of(x["date"].as_str())).unwrap_or(0),
            y => y,
        },
        release: release.and_then(|x| x["id"].as_str()).unwrap_or("").to_string(),
    })
}

/// The album on MusicBrainz for `album` by `artist`.
pub async fn lookup_release(artist: Option<&str>, album: &str) -> Option<Found> {
    let album = album.trim();
    if album.is_empty() {
        return None;
    }
    let q = match artist.map(str::trim).filter(|a| !a.is_empty()) {
        Some(a) => format!("release:\"{}\" AND artist:\"{}\"", phrase(album), phrase(a)),
        None => format!("release:\"{}\"", phrase(album)),
    };
    let v = get_json(&format!(
        "https://musicbrainz.org/ws/2/release/?query={}&fmt=json&limit=3",
        percent_encode(&q)
    ))
    .await?;
    parse_release_search(&v)
}

/// The recording on MusicBrainz for `title` by `artist`, with its album.
pub async fn lookup_recording(artist: Option<&str>, title: &str) -> Option<Found> {
    if title.trim().is_empty() {
        return None;
    }
    let v = get_json(&format!(
        "https://musicbrainz.org/ws/2/recording/?query={}&fmt=json&limit=3",
        percent_encode(&recording_query(artist, title))
    ))
    .await?;
    parse_recording_search(&v)
}

/// The front cover of a release from the Cover Art Archive (500 px), as
/// image bytes, or None when the release has none.
pub async fn release_cover(release: &str) -> Option<Vec<u8>> {
    if release.is_empty() || !release.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        return None;
    }
    let resp = client()
        .get(format!("https://coverartarchive.org/release/{release}/front-500"))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    if resp.content_length().is_some_and(|n| n > 8 * 1024 * 1024) {
        return None;
    }
    let bytes = resp.bytes().await.ok()?;
    if bytes.len() > 8 * 1024 * 1024 {
        return None;
    }
    crate::tags::sniff_image(&bytes)?;
    Some(bytes.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_split_into_artist_and_track() {
        assert_eq!(split_track_title("Daft Punk — One More Time"), (Some("Daft Punk".into()), "One More Time".into()));
        assert_eq!(split_track_title("Daft Punk - One More Time"), (Some("Daft Punk".into()), "One More Time".into()));
        assert_eq!(split_track_title("A-ha – Take On Me"), (Some("A-ha".into()), "Take On Me".into()));
        assert_eq!(split_track_title("Station jingle"), (None, "Station jingle".into()));
        assert_eq!(split_track_title(" - "), (None, "-".into()));
    }

    #[test]
    fn musicbrainz_answers_are_parsed() {
        let rel: Value = serde_json::from_str(r#"{"releases":[{"id":"abc-1","score":100,"title":"Kind of Blue",
            "date":"1959-08-17","artist-credit":[{"name":"Miles Davis"}]}]}"#).unwrap();
        let f = parse_release_search(&rel).unwrap();
        assert_eq!((f.album.as_str(), f.artist.as_str(), f.year, f.release.as_str()), ("Kind of Blue", "Miles Davis", 1959, "abc-1"));
        let low: Value = serde_json::from_str(r#"{"releases":[{"id":"x","score":40,"title":"Nope"}]}"#).unwrap();
        assert_eq!(parse_release_search(&low), None);
        let rec: Value = serde_json::from_str(r#"{"recordings":[{"score":95,"title":"So What",
            "artist-credit":[{"name":"Miles Davis","joinphrase":" & "},{"name":"Coltrane"}],
            "first-release-date":"1959",
            "releases":[{"id":"r2","title":"Best Of","date":"1990"},{"id":"r1","title":"Kind of Blue","date":"1959-08-17"}]}]}"#).unwrap();
        let f = parse_recording_search(&rec).unwrap();
        assert_eq!(f.title, "So What");
        assert_eq!(f.artist, "Miles Davis & Coltrane");
        assert_eq!(f.album, "Kind of Blue");
        assert_eq!(f.release, "r1");
    }

    #[test]
    fn queries_are_quoted_safely() {
        assert_eq!(recording_query(Some("AC/DC"), "T.N.T."), "recording:\"T.N.T.\" AND artist:\"AC/DC\"");
        assert_eq!(recording_query(None, "Say \"hi\""), "recording:\"Say  hi \"");
    }
}
