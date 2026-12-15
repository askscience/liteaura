//! The video project: one JSON document shared by the editor window, the
//! REST routes and the agent's tools.
//!
//! Media files are never modified: a clip points at a media item and says
//! which part of it plays, where on the timeline, how fast, how loud and
//! where on the canvas. Every change goes through [`apply`] (validated,
//! clamped) and every saved change can be undone from the version history.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub const MAX_CLIPS: usize = 2000;
pub const MAX_HTML: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rect01 {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Default for Rect01 {
    fn default() -> Self {
        Self {
            x: 0.0,
            y: 0.0,
            w: 1.0,
            h: 1.0,
        }
    }
}

impl Rect01 {
    fn clamped(self) -> Self {
        let w = self.w.clamp(0.01, 4.0);
        let h = self.h.clamp(0.01, 4.0);
        Self {
            x: self.x.clamp(-2.0, 2.0),
            y: self.y.clamp(-2.0, 2.0),
            w,
            h,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Media {
    pub id: String,
    pub path: PathBuf,
    pub label: String,
    #[serde(flatten)]
    pub info: super::media::Info,
    /// Names of the audio streams in order (`mix`, `mic`, `desktop`) when
    /// known: a Capture recording.
    pub tracks: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Track {
    pub id: String,
    /// `video`, `audio`, `overlay` or `captions`. Video tracks later in the
    /// list are drawn on top.
    pub kind: String,
    pub name: String,
    pub muted: bool,
    pub hidden: bool,
    pub locked: bool,
    /// Only soloed audio tracks are heard (preview and export alike).
    pub solo: bool,
    pub volume: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Clip {
    pub id: String,
    pub track: String,
    pub media: String,
    /// Timeline start, seconds.
    pub at: f64,
    /// Source in and out points, seconds.
    #[serde(rename = "in")]
    pub src_in: f64,
    pub out: f64,
    pub speed: f64,
    pub volume: f64,
    /// Which audio stream of the media plays (a recording has mix/mic/desktop).
    pub audio_track: u32,
    pub fade_in: f64,
    pub fade_out: f64,
    /// Placement on the canvas, as fractions of it.
    pub rect: Rect01,
    pub opacity: f64,
    /// Corner roundness 0..1 (the webcam bubble look).
    pub radius: f64,
    /// Proposed by the AI and not accepted yet.
    pub ghost: bool,
    /// Clips placed together (a video and its sound) share a link: they
    /// move, trim, split and delete together unless an operation says
    /// `alone`.
    pub link: String,
    /// Plays backwards: the timeline start shows the source's `out`.
    pub reverse: bool,
    /// A freeze frame: the source frame at `in` held for `hold` seconds.
    pub hold: f64,
    pub fx: Fx,
    /// Keyframes, clip-local timeline seconds. Linear between keys, held
    /// before the first and after the last.
    pub keys: Vec<Key>,
}

/// Effects of one clip. Every value is resolution-independent, so the
/// preview (a smaller canvas) and the export draw the same picture.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Fx {
    /// -1..1, 0 neutral.
    pub brightness: f64,
    /// 0..3, 1 neutral.
    pub contrast: f64,
    /// 0..3, 1 neutral.
    pub saturation: f64,
    /// 0.1..4, 1 neutral.
    pub gamma: f64,
    /// Kelvin 1000..40000, 6500 neutral.
    pub temperature: f64,
    /// A `.cube` LUT in the user's home (absolute path), or empty.
    pub lut: String,
    /// Gaussian blur, sigma in percent of the clip's height (0..10).
    pub blur: f64,
    /// Unsharp amount 0..3.
    pub sharpen: f64,
    /// Darkened corners 0..1.
    pub vignette: f64,
    /// Green screen: the key colour; empty = off.
    pub chroma: String,
    /// 0.01..1: how far from the key colour still counts as key.
    pub chroma_similarity: f64,
    /// 0..1: soft edge.
    pub chroma_blend: f64,
    /// Crop from each side, fractions of the source (0..0.45 each).
    pub crop_l: f64,
    pub crop_t: f64,
    pub crop_r: f64,
    pub crop_b: f64,
    pub flip_h: bool,
    pub flip_v: bool,
    /// Degrees, clockwise.
    pub rotate: f64,
    /// Smooth a shaky camera (analysed once per media, in the background).
    pub stabilize: bool,
    /// Audio gain in dB (-30..30), on top of `volume`.
    pub gain_db: f64,
    /// Noise reduction 0..1 (processed once per media, in the background).
    pub denoise: f64,
}

impl Default for Fx {
    fn default() -> Self {
        Self {
            brightness: 0.0,
            contrast: 1.0,
            saturation: 1.0,
            gamma: 1.0,
            temperature: 6500.0,
            lut: String::new(),
            blur: 0.0,
            sharpen: 0.0,
            vignette: 0.0,
            chroma: String::new(),
            chroma_similarity: 0.15,
            chroma_blend: 0.05,
            crop_l: 0.0,
            crop_t: 0.0,
            crop_r: 0.0,
            crop_b: 0.0,
            flip_h: false,
            flip_v: false,
            rotate: 0.0,
            stabilize: false,
            gain_db: 0.0,
            denoise: 0.0,
        }
    }
}

impl Fx {
    pub fn color_neutral(&self) -> bool {
        self.brightness == 0.0
            && self.contrast == 1.0
            && self.saturation == 1.0
            && self.gamma == 1.0
            && self.temperature == 6500.0
            && self.lut.is_empty()
    }

    fn sanitize(&mut self) {
        self.brightness = finite(self.brightness, 0.0).clamp(-1.0, 1.0);
        self.contrast = finite(self.contrast, 1.0).clamp(0.0, 3.0);
        self.saturation = finite(self.saturation, 1.0).clamp(0.0, 3.0);
        self.gamma = finite(self.gamma, 1.0).clamp(0.1, 4.0);
        self.temperature = finite(self.temperature, 6500.0).clamp(1000.0, 40000.0);
        if !self.lut.is_empty()
            && !(Path::new(&self.lut).is_absolute() && self.lut.to_ascii_lowercase().ends_with(".cube"))
        {
            self.lut.clear();
        }
        self.blur = finite(self.blur, 0.0).clamp(0.0, 10.0);
        self.sharpen = finite(self.sharpen, 0.0).clamp(0.0, 3.0);
        self.vignette = finite(self.vignette, 0.0).clamp(0.0, 1.0);
        if !self.chroma.is_empty() && !is_hex_color(&self.chroma) {
            self.chroma.clear();
        }
        self.chroma_similarity = finite(self.chroma_similarity, 0.15).clamp(0.01, 1.0);
        self.chroma_blend = finite(self.chroma_blend, 0.05).clamp(0.0, 1.0);
        for v in [&mut self.crop_l, &mut self.crop_t, &mut self.crop_r, &mut self.crop_b] {
            *v = finite(*v, 0.0).clamp(0.0, 0.45);
        }
        self.rotate = finite(self.rotate, 0.0).clamp(-360.0, 360.0);
        self.gain_db = finite(self.gain_db, 0.0).clamp(-30.0, 30.0);
        self.denoise = finite(self.denoise, 0.0).clamp(0.0, 1.0);
    }
}

/// One keyframe. `prop`: `x`, `y` (the rect's corner, canvas fractions),
/// `scale` (the rect's size, around its centre), `rotate` (degrees),
/// `opacity`, `volume`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Key {
    pub prop: String,
    pub t: f64,
    pub v: f64,
}

pub const KEY_PROPS: &[&str] = &["x", "y", "scale", "rotate", "opacity", "volume"];

/// A transition on the cut between clip `a` and the clip `b` right after
/// it on the same track. Centred on the cut: each clip lends `dur / 2` of
/// media past its edge (a frozen frame where the source has none), so the
/// timeline keeps its length.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Transition {
    pub id: String,
    pub a: String,
    pub b: String,
    /// One of [`TRANSITIONS`] (video) or `crossfade` (audio).
    pub kind: String,
    pub dur: f64,
}

impl Default for Transition {
    fn default() -> Self {
        Self {
            id: String::new(),
            a: String::new(),
            b: String::new(),
            kind: "dissolve".into(),
            dur: 1.0,
        }
    }
}

/// Video transitions and the ffmpeg `xfade` each one is.
pub const TRANSITIONS: &[(&str, &str)] = &[
    ("dissolve", "fade"),
    ("dip_black", "fadeblack"),
    ("dip_white", "fadewhite"),
    ("wipe_left", "wipeleft"),
    ("wipe_right", "wiperight"),
    ("wipe_up", "wipeup"),
    ("wipe_down", "wipedown"),
    ("slide_left", "slideleft"),
    ("slide_right", "slideright"),
    ("slide_up", "slideup"),
    ("slide_down", "slidedown"),
    ("push_left", "smoothleft"),
    ("push_right", "smoothright"),
    ("circle_open", "circleopen"),
    ("circle_close", "circleclose"),
    ("zoom_in", "zoomin"),
    ("radial", "radial"),
    ("pixelize", "pixelize"),
    ("blur", "hblur"),
];

pub fn xfade_name(kind: &str) -> Option<&'static str> {
    TRANSITIONS.iter().find(|(k, _)| *k == kind).map(|(_, x)| *x)
}

impl Default for Clip {
    fn default() -> Self {
        Self {
            id: String::new(),
            track: String::new(),
            media: String::new(),
            at: 0.0,
            src_in: 0.0,
            out: 0.0,
            speed: 1.0,
            volume: 1.0,
            audio_track: 0,
            fade_in: 0.0,
            fade_out: 0.0,
            rect: Rect01::default(),
            opacity: 1.0,
            radius: 0.0,
            ghost: false,
            link: String::new(),
            reverse: false,
            hold: 0.0,
            fx: Fx::default(),
            keys: Vec::new(),
        }
    }
}

impl Clip {
    /// Length on the timeline.
    pub fn len(&self) -> f64 {
        if self.hold > 0.0 {
            return self.hold;
        }
        ((self.out - self.src_in) / self.speed).max(0.0)
    }

    /// Source time shown at clip-local timeline time `u`.
    pub fn src_at(&self, u: f64) -> f64 {
        if self.hold > 0.0 {
            self.src_in
        } else if self.reverse {
            self.out - u * self.speed
        } else {
            self.src_in + u * self.speed
        }
    }

    pub fn keys_of(&self, prop: &str) -> Vec<(f64, f64)> {
        self.keys
            .iter()
            .filter(|k| k.prop == prop)
            .map(|k| (k.t, k.v))
            .collect()
    }

    pub fn has_keys(&self, prop: &str) -> bool {
        self.keys.iter().any(|k| k.prop == prop)
    }

    /// The value of a keyed property at clip-local time `u` (`base` when it
    /// has no keys).
    pub fn value_at(&self, prop: &str, u: f64, base: f64) -> f64 {
        interp(&self.keys_of(prop), u).unwrap_or(base)
    }

    pub fn end(&self) -> f64 {
        self.at + self.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() <= 0.0
    }
}

/// An HTML graphic: a whole document written by the AI (or the user), shown
/// over the video from `at` for `dur` seconds, inside `rect`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Overlay {
    pub id: String,
    pub track: String,
    pub name: String,
    pub at: f64,
    pub dur: f64,
    pub rect: Rect01,
    pub opacity: f64,
    pub html: String,
    pub ghost: bool,
}

impl Default for Overlay {
    fn default() -> Self {
        Self {
            id: String::new(),
            track: String::new(),
            name: String::new(),
            at: 0.0,
            dur: 4.0,
            rect: Rect01::default(),
            opacity: 1.0,
            html: String::new(),
            ghost: false,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Caption {
    pub id: String,
    pub at: f64,
    pub dur: f64,
    pub text: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Marker {
    pub t: f64,
    pub label: String,
}

/// The visual language the AI keeps across graphics (10.4 of the plan).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct StyleDoc {
    /// Short description: palette, type, motion, density.
    pub guide: String,
    /// CSS custom properties every graphic receives.
    pub css: String,
    /// The user's own guidelines, which win over the AI's.
    pub user: String,
    /// Locked: the AI must keep it.
    pub locked: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Proposal {
    pub id: String,
    pub summary: String,
    pub ops: Vec<Value>,
    /// `pending`, `accepted`, `rejected`.
    pub status: String,
    pub created: u64,
    /// The user's note when asking for changes.
    pub feedback: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Project {
    pub id: String,
    pub title: String,
    pub created: u64,
    pub updated: u64,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub background: String,
    pub media: Vec<Media>,
    pub tracks: Vec<Track>,
    pub clips: Vec<Clip>,
    pub overlays: Vec<Overlay>,
    pub captions: Vec<Caption>,
    pub markers: Vec<Marker>,
    pub transitions: Vec<Transition>,
    pub style: StyleDoc,
    pub proposals: Vec<Proposal>,
    /// Bumped on every saved change; the window sends it back to detect a
    /// concurrent edit by the agent.
    pub revision: u64,
}

impl Default for Project {
    fn default() -> Self {
        Self {
            id: String::new(),
            title: "Untitled".into(),
            created: 0,
            updated: 0,
            width: 1920,
            height: 1080,
            fps: 30,
            background: "#000000".into(),
            media: Vec::new(),
            tracks: default_tracks(),
            clips: Vec::new(),
            overlays: Vec::new(),
            captions: Vec::new(),
            markers: Vec::new(),
            transitions: Vec::new(),
            style: StyleDoc::default(),
            proposals: Vec::new(),
            revision: 0,
        }
    }
}

fn default_tracks() -> Vec<Track> {
    let t = |id: &str, kind: &str, name: &str| Track {
        id: id.into(),
        kind: kind.into(),
        name: name.into(),
        volume: 1.0,
        ..Track::default()
    };
    vec![
        t("v1", "video", "Video"),
        t("v2", "video", "Camera"),
        t("o1", "overlay", "Graphics"),
        t("a1", "audio", "Voice"),
        t("a2", "audio", "Sound"),
        t("c1", "captions", "Captions"),
    ]
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) fn new_id(prefix: &str) -> String {
    format!(
        "{prefix}{}",
        &uuid::Uuid::new_v4().simple().to_string()[..10]
    )
}

/// Linear interpolation through sorted `(t, v)` keys, held outside them.
pub fn interp(keys: &[(f64, f64)], t: f64) -> Option<f64> {
    let first = keys.first()?;
    if t <= first.0 {
        return Some(first.1);
    }
    for w in keys.windows(2) {
        let ((t0, v0), (t1, v1)) = (w[0], w[1]);
        if t < t1 {
            let f = if t1 > t0 { (t - t0) / (t1 - t0) } else { 1.0 };
            return Some(v0 + (v1 - v0) * f);
        }
    }
    keys.last().map(|k| k.1)
}

fn finite(v: f64, d: f64) -> f64 {
    if v.is_finite() {
        v
    } else {
        d
    }
}

impl Project {
    pub fn duration(&self) -> f64 {
        let c = self.clips.iter().map(Clip::end).fold(0.0, f64::max);
        let o = self
            .overlays
            .iter()
            .map(|o| o.at + o.dur)
            .fold(0.0, f64::max);
        let k = self
            .captions
            .iter()
            .map(|c| c.at + c.dur)
            .fold(0.0, f64::max);
        c.max(o).max(k)
    }

    pub fn media(&self, id: &str) -> Option<&Media> {
        self.media.iter().find(|m| m.id == id)
    }

    pub fn track(&self, id: &str) -> Option<&Track> {
        self.tracks.iter().find(|t| t.id == id)
    }

    /// Clamp everything into range and drop what points nowhere. Run on
    /// every document that comes in from outside.
    pub fn sanitize(&mut self) {
        self.title = self
            .title
            .chars()
            .filter(|c| !c.is_control())
            .take(120)
            .collect();
        self.width = (self.width.clamp(160, 3840)) & !1;
        self.height = (self.height.clamp(160, 3840)) & !1;
        self.fps = self.fps.clamp(10, 60);
        if !is_hex_color(&self.background) {
            self.background = "#000000".into();
        }
        if self.tracks.is_empty() {
            self.tracks = default_tracks();
        }
        let mut seen = std::collections::HashSet::new();
        self.tracks.retain(|t| {
            matches!(t.kind.as_str(), "video" | "audio" | "overlay" | "captions")
                && seen.insert(t.id.clone())
        });
        for t in &mut self.tracks {
            t.volume = finite(t.volume, 1.0).clamp(0.0, 4.0);
            t.name = t.name.chars().take(60).collect();
        }
        let media_ids: std::collections::HashSet<String> =
            self.media.iter().map(|m| m.id.clone()).collect();
        let track_ids: std::collections::HashSet<String> =
            self.tracks.iter().map(|t| t.id.clone()).collect();
        self.clips.truncate(MAX_CLIPS);
        self.clips
            .retain(|c| media_ids.contains(&c.media) && track_ids.contains(&c.track));
        // A clip with (almost) nothing to play is a leftover of an edit, not
        // something to stretch to the minimum length.
        self.clips.retain(|c| {
            !(c.src_in.is_finite() && c.out.is_finite() && c.out - c.src_in < MIN_PIECE / 2.0)
        });
        let durations: std::collections::HashMap<String, (f64, String)> = self
            .media
            .iter()
            .map(|m| (m.id.clone(), (m.info.duration, m.info.kind.clone())))
            .collect();
        for c in &mut self.clips {
            if c.id.is_empty() {
                c.id = new_id("c");
            }
            let (dur, kind) = durations
                .get(&c.media)
                .cloned()
                .unwrap_or((0.0, String::new()));
            c.speed = finite(c.speed, 1.0).clamp(0.1, 16.0);
            c.at = finite(c.at, 0.0).max(0.0);
            let max = if kind == "image" {
                24.0 * 3600.0
            } else {
                dur.max(0.04)
            };
            c.src_in = finite(c.src_in, 0.0).clamp(0.0, max);
            c.out = finite(c.out, max).clamp(c.src_in + 0.04, max.max(c.src_in + 0.04));
            c.volume = finite(c.volume, 1.0).clamp(0.0, 4.0);
            c.fade_in = finite(c.fade_in, 0.0).clamp(0.0, c.len());
            c.fade_out = finite(c.fade_out, 0.0).clamp(0.0, c.len());
            c.opacity = finite(c.opacity, 1.0).clamp(0.0, 1.0);
            c.radius = finite(c.radius, 0.0).clamp(0.0, 1.0);
            c.rect = c.rect.clamped();
            c.hold = finite(c.hold, 0.0).clamp(0.0, 3600.0);
            if c.hold > 0.0 {
                c.hold = c.hold.max(0.04);
                c.reverse = false;
            }
            c.fx.sanitize();
            c.link = c.link.chars().filter(|ch| ch.is_ascii_alphanumeric()).take(24).collect();
            let len = c.len();
            c.keys.retain(|k| KEY_PROPS.contains(&k.prop.as_str()) && k.t.is_finite() && k.v.is_finite());
            for k in &mut c.keys {
                k.t = k.t.clamp(0.0, len);
                k.v = match k.prop.as_str() {
                    "x" | "y" => k.v.clamp(-2.0, 2.0),
                    "scale" => k.v.clamp(0.01, 8.0),
                    "rotate" => k.v.clamp(-3600.0, 3600.0),
                    "opacity" => k.v.clamp(0.0, 1.0),
                    _ => k.v.clamp(0.0, 4.0),
                };
            }
            c.keys.sort_by(|a, b| a.prop.cmp(&b.prop).then(a.t.total_cmp(&b.t)));
            c.keys.dedup_by(|a, b| a.prop == b.prop && (a.t - b.t).abs() < 1e-4);
            c.keys.truncate(400);
        }
        // A link with one clip left links nothing.
        let mut counts = std::collections::HashMap::<String, usize>::new();
        for c in &self.clips {
            if !c.link.is_empty() {
                *counts.entry(c.link.clone()).or_default() += 1;
            }
        }
        for c in &mut self.clips {
            if counts.get(&c.link).copied().unwrap_or(0) < 2 {
                c.link.clear();
            }
        }
        self.sanitize_transitions();
        for o in &mut self.overlays {
            if o.id.is_empty() {
                o.id = new_id("h");
            }
            if !track_ids.contains(&o.track) {
                o.track = self
                    .tracks
                    .iter()
                    .find(|t| t.kind == "overlay")
                    .map(|t| t.id.clone())
                    .unwrap_or_default();
            }
            o.at = finite(o.at, 0.0).max(0.0);
            o.dur = finite(o.dur, 4.0).clamp(0.1, 3600.0);
            o.opacity = finite(o.opacity, 1.0).clamp(0.0, 1.0);
            o.rect = o.rect.clamped();
            o.name = o.name.chars().take(80).collect();
            if o.html.len() > MAX_HTML {
                o.html.truncate(MAX_HTML);
            }
        }
        for c in &mut self.captions {
            if c.id.is_empty() {
                c.id = new_id("t");
            }
            c.at = finite(c.at, 0.0).max(0.0);
            c.dur = finite(c.dur, 2.0).clamp(0.1, 60.0);
            c.text = c.text.chars().take(400).collect();
        }
        self.captions.sort_by(|a, b| a.at.total_cmp(&b.at));
        for m in &mut self.markers {
            m.t = finite(m.t, 0.0).max(0.0);
            m.label = m.label.chars().take(120).collect();
        }
        self.style.guide = self.style.guide.chars().take(4000).collect();
        self.style.css = self.style.css.chars().take(8000).collect();
        self.style.user = self.style.user.chars().take(4000).collect();
        self.proposals.retain(|p| p.status == "pending");
    }

    /// Keep transitions that still sit on a cut: `b` starts where `a`
    /// ends, on the same track, and the duration fits both clips.
    fn sanitize_transitions(&mut self) {
        let clips = &self.clips;
        let tracks = &self.tracks;
        let mut seen = std::collections::HashSet::new();
        self.transitions.retain_mut(|x| {
            let (Some(a), Some(b)) = (
                clips.iter().find(|c| c.id == x.a),
                clips.iter().find(|c| c.id == x.b),
            ) else {
                return false;
            };
            let audio = tracks
                .iter()
                .find(|t| t.id == a.track)
                .is_some_and(|t| t.kind == "audio");
            if audio {
                x.kind = "crossfade".into();
            } else if xfade_name(&x.kind).is_none() {
                x.kind = "dissolve".into();
            }
            if x.id.is_empty() {
                x.id = new_id("x");
            }
            x.dur = finite(x.dur, 1.0).clamp(0.1, a.len().min(b.len()).max(0.1));
            a.track == b.track
                && (b.at - a.end()).abs() < 0.02
                && !a.ghost
                && !b.ghost
                && seen.insert((x.a.clone(), x.b.clone()))
        });
    }

    /// The transition on the cut after (`after = true`) or before clip `id`.
    pub fn transition_at(&self, id: &str, after: bool) -> Option<&Transition> {
        self.transitions
            .iter()
            .find(|x| if after { x.a == id } else { x.b == id })
    }

    pub fn first_track(&self, kind: &str) -> Option<String> {
        self.tracks
            .iter()
            .find(|t| t.kind == kind)
            .map(|t| t.id.clone())
    }

    /// Add a media file (probed), returning its id; the same file twice is
    /// one item.
    pub fn add_media(
        &mut self,
        path: &Path,
        info: super::media::Info,
        tracks: Vec<String>,
    ) -> String {
        if let Some(m) = self.media.iter().find(|m| m.path == path) {
            return m.id.clone();
        }
        let id = new_id("m");
        self.media.push(Media {
            id: id.clone(),
            path: path.to_path_buf(),
            label: path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default(),
            info,
            tracks,
        });
        id
    }

    /// Put a whole media item on the timeline at `at`: its picture on a
    /// video track, and each of its audio streams (a recording's mic and
    /// desktop sound, else the first stream) on an audio track.
    pub fn place_media(&mut self, media: &str, at: f64) -> Vec<String> {
        self.place_media_on(media, at, None).unwrap_or_default()
    }

    /// [`Self::place_media`] aimed at a track, as a drop on the timeline
    /// does. `track` is where the drop landed: a video track takes the
    /// picture (the sound goes from the first audio track down), an audio
    /// track takes the first stream (the picture goes on the first video
    /// track), and `"new"` makes fresh tracks for both, like a drop below
    /// the last track. Missing audio tracks are created, so two streams
    /// never share one.
    pub fn place_media_on(
        &mut self,
        media: &str,
        at: f64,
        track: Option<&str>,
    ) -> Result<Vec<String>, String> {
        let m = self
            .media(media)
            .cloned()
            .ok_or_else(|| format!("no media {media}"))?;
        let visual = m.info.has_video || m.info.kind == "image";
        let new = track == Some("new");
        let target = match track {
            Some(t) if !new => Some(self.track(t).ok_or_else(|| format!("no track {t}"))?.clone()),
            _ => None,
        };
        if let Some(t) = &target {
            if t.locked {
                return Err(format!("track {} is locked", t.id));
            }
            match t.kind.as_str() {
                "video" if !visual => return Err("a sound goes on an audio track".into()),
                "video" | "audio" => {}
                _ => return Err(format!("track {} does not take media", t.id)),
            }
        }
        let mut ids = Vec::new();
        let dur = if m.info.kind == "image" { 5.0 } else { m.info.duration };
        if visual {
            let t = match &target {
                Some(t) if t.kind == "video" => t.id.clone(),
                _ if new => super::edit::add_track(self, "video", None),
                _ => match self.first_track("video") {
                    Some(t) => t,
                    None => super::edit::add_track(self, "video", None),
                },
            };
            let id = new_id("c");
            self.clips.push(Clip {
                id: id.clone(),
                track: t,
                media: m.id.clone(),
                at,
                out: dur,
                volume: 0.0,
                ..Clip::default()
            });
            ids.push(id);
        }
        // A recording's separate sources come after its mix: put each on
        // its own track, so levels can be fixed afterwards.
        let streams: Vec<u32> =
            if m.tracks.first().is_some_and(|t| t == "mix") && m.info.audio_tracks > 1 {
                (1..m.info.audio_tracks).collect()
            } else if m.info.audio_tracks > 0 {
                vec![0]
            } else {
                Vec::new()
            };
        let audio = |p: &Project| -> Vec<String> {
            p.tracks.iter().filter(|t| t.kind == "audio").map(|t| t.id.clone()).collect()
        };
        let first = match &target {
            Some(t) if t.kind == "audio" => audio(self).iter().position(|x| *x == t.id).unwrap_or(0),
            _ if new => audio(self).len(),
            _ => 0,
        };
        for (i, s) in streams.iter().enumerate() {
            let mut have = audio(self);
            while have.len() <= first + i {
                super::edit::add_track(self, "audio", None);
                have = audio(self);
            }
            let t = have[first + i].clone();
            if self.track(&t).is_some_and(|x| x.locked) {
                continue;
            }
            let id = new_id("c");
            self.clips.push(Clip {
                id: id.clone(),
                track: t,
                media: m.id.clone(),
                at,
                out: dur,
                audio_track: *s,
                ..Clip::default()
            });
            ids.push(id);
        }
        // The picture and its sound move together (Premiere's linked clips).
        if ids.len() > 1 {
            let link = new_id("l");
            for c in &mut self.clips {
                if ids.contains(&c.id) {
                    c.link = link.clone();
                }
            }
        }
        Ok(ids)
    }
}

pub(crate) fn is_hex_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

/* ── operations ──────────────────────────────────────────────── */

fn num(op: &Value, k: &str) -> Option<f64> {
    op.get(k).and_then(|v| v.as_f64()).filter(|v| v.is_finite())
}

fn s<'a>(op: &'a Value, k: &str) -> Option<&'a str> {
    op.get(k).and_then(|v| v.as_str())
}

fn rect(op: &Value) -> Option<Rect01> {
    serde_json::from_value(op.get("rect")?.clone()).ok()
}

/// Remove `[a, b)` of timeline time from every clip (and overlay and
/// caption) on the given tracks, closing the gap: what "cut the part where I
/// look for the file" means.
/// The shortest piece of a clip worth keeping (about one frame at 25 fps).
pub(crate) const MIN_PIECE: f64 = 0.04;

pub fn cut_range(p: &mut Project, a: f64, b: f64, tracks: Option<&[String]>) {
    if b <= a {
        return;
    }
    let gap = b - a;
    let on = |t: &str| tracks.is_none_or(|ts| ts.iter().any(|x| x == t));
    let mut out = Vec::with_capacity(p.clips.len() + 4);
    for c in p.clips.drain(..) {
        if !on(&c.track) {
            out.push(c);
            continue;
        }
        let (s, e) = (c.at, c.end());
        if e <= a {
            out.push(c);
        } else if s >= b {
            let mut c = c;
            c.at -= gap;
            out.push(c);
        } else {
            // Keep what lies before a and after b, unless it is shorter
            // than a frame (a sliver would flash on screen).
            if a - s > MIN_PIECE {
                out.push(super::edit::piece(&c, 0.0, a - s));
            }
            if e - b > MIN_PIECE {
                let mut r = super::edit::piece(&c, b - s, e - s);
                r.id = new_id("c");
                r.at = a;
                out.push(r);
            }
        }
    }
    p.clips = out;
    let shift = |at: &mut f64, dur: &mut f64| -> bool {
        let e = *at + *dur;
        if e <= a {
            true
        } else if *at >= b {
            *at -= gap;
            true
        } else {
            let keep = (a - *at).max(0.0) + (e - b).max(0.0);
            *at = at.min(a);
            *dur = keep;
            keep > 0.05
        }
    };
    if tracks.is_none() {
        p.overlays.retain_mut(|o| shift(&mut o.at, &mut o.dur));
        p.captions.retain_mut(|c| shift(&mut c.at, &mut c.dur));
        for m in &mut p.markers {
            if m.t >= b {
                m.t -= gap;
            } else if m.t > a {
                m.t = a;
            }
        }
    }
}

/// Apply one operation. Returns the ids it created, or an error that
/// names what was wrong (the agent reads it and corrects itself).
pub fn apply(p: &mut Project, op: &Value) -> Result<Vec<String>, String> {
    let kind = s(op, "op").ok_or("each operation needs \"op\"")?;
    let clip_idx = |p: &Project, op: &Value| -> Result<usize, String> {
        let id = s(op, "clip")
            .or_else(|| s(op, "id"))
            .ok_or("missing \"clip\"")?;
        p.clips
            .iter()
            .position(|c| c.id == id)
            .ok_or_else(|| format!("no clip {id}"))
    };
    if super::analyze::OPS.contains(&kind) {
        // Measure first, then store the result as plain operations.
        let mut created = Vec::new();
        for o in super::analyze::expand(p, op)? {
            created.extend(apply(p, &o)?);
        }
        return Ok(created);
    }
    if super::edit::OPS.contains(&kind) {
        let created = super::edit::apply(p, kind, op)?;
        p.sanitize();
        return Ok(created);
    }
    let mut created = Vec::new();
    match kind {
        "add_clip" => {
            let media = s(op, "media").ok_or("missing \"media\"")?;
            let m = p
                .media(media)
                .ok_or_else(|| format!("no media {media}"))?
                .clone();
            let track = match s(op, "track") {
                Some(t) => p
                    .track(t)
                    .ok_or_else(|| format!("no track {t}"))?
                    .id
                    .clone(),
                None => p
                    .first_track(if m.info.has_video || m.info.kind == "image" {
                        "video"
                    } else {
                        "audio"
                    })
                    .ok_or("no track for it")?,
            };
            let dur = if m.info.kind == "image" {
                5.0
            } else {
                m.info.duration
            };
            let id = new_id("c");
            let mut c = Clip {
                id: id.clone(),
                track,
                media: m.id.clone(),
                at: num(op, "at").unwrap_or_else(|| p.duration()),
                src_in: num(op, "in").unwrap_or(0.0),
                out: num(op, "out").unwrap_or(dur),
                speed: num(op, "speed").unwrap_or(1.0),
                volume: num(op, "volume").unwrap_or(1.0),
                audio_track: num(op, "audio_track").unwrap_or(0.0) as u32,
                ghost: op.get("ghost").and_then(|v| v.as_bool()).unwrap_or(false),
                ..Clip::default()
            };
            if let Some(r) = rect(op) {
                c.rect = r;
            }
            if let Some(r) = num(op, "radius") {
                c.radius = r;
            }
            p.clips.push(c);
            created.push(id);
        }
        "place_media" => {
            let media = s(op, "media").ok_or("missing \"media\"")?;
            if p.media(media).is_none() {
                return Err(format!("no media {media}"));
            }
            let at = num(op, "at").unwrap_or_else(|| p.duration()).max(0.0);
            created = p.place_media_on(media, at, s(op, "track"))?;
        }
        "remove_media" => {
            // Out of the project, with every clip that uses it.
            let media = s(op, "media").ok_or("missing \"media\"")?;
            if p.media(media).is_none() {
                return Err(format!("no media {media}"));
            }
            if let Some(c) = p.clips.iter().find(|c| c.media == media && p.track(&c.track).is_some_and(|t| t.locked)) {
                return Err(format!("track {} is locked", c.track));
            }
            p.clips.retain(|c| c.media != media);
            p.media.retain(|m| m.id != media);
        }
        "set_clip" => {
            let i = clip_idx(p, op)?;
            if p.track(&p.clips[i].track).is_some_and(|t| t.locked) {
                return Err(format!("track {} is locked", p.clips[i].track));
            }
            let c = &mut p.clips[i];
            for (k, f) in [
                ("speed", &mut c.speed as &mut f64),
                ("volume", &mut c.volume),
                ("fade_in", &mut c.fade_in),
                ("fade_out", &mut c.fade_out),
                ("opacity", &mut c.opacity),
                ("radius", &mut c.radius),
            ] {
                if let Some(v) = num(op, k) {
                    *f = v;
                }
            }
            if let Some(r) = rect(op) {
                c.rect = r;
            }
            if let Some(a) = num(op, "audio_track") {
                c.audio_track = a as u32;
            }
            if let Some(r) = op.get("reverse").and_then(|v| v.as_bool()) {
                c.reverse = r;
            }
            if let Some(h) = num(op, "hold") {
                c.hold = h;
            }
        }
        "cut_ranges" => {
            let ranges = op
                .get("ranges")
                .and_then(|v| v.as_array())
                .ok_or("missing \"ranges\": [[from, to], …]")?;
            let mut rs: Vec<(f64, f64)> = ranges
                .iter()
                .filter_map(|r| Some((r.get(0)?.as_f64()?, r.get(1)?.as_f64()?)))
                .filter(|(a, b)| b > a)
                .collect();
            // Latest first, so earlier ranges keep their times.
            rs.sort_by(|a, b| b.0.total_cmp(&a.0));
            for (a, b) in rs {
                cut_range(p, a, b, None);
            }
        }
        "add_overlay" | "update_overlay" => {
            let existing = s(op, "id").and_then(|id| p.overlays.iter().position(|o| o.id == id));
            if kind == "update_overlay" && existing.is_none() {
                return Err("no such overlay".into());
            }
            let mut o = existing
                .map(|i| p.overlays[i].clone())
                .unwrap_or_else(|| Overlay {
                    id: new_id("h"),
                    track: p.first_track("overlay").unwrap_or_default(),
                    at: 0.0,
                    ..Overlay::default()
                });
            if let Some(h) = s(op, "html") {
                if h.len() > MAX_HTML {
                    return Err(format!("the HTML is larger than {} KB", MAX_HTML / 1024));
                }
                o.html = h.to_string();
            }
            if let Some(v) = num(op, "at") {
                o.at = v;
            }
            if let Some(v) = num(op, "dur") {
                o.dur = v;
            }
            if let Some(v) = num(op, "opacity") {
                o.opacity = v;
            }
            if let Some(r) = rect(op) {
                o.rect = r;
            }
            if let Some(n) = s(op, "name") {
                o.name = n.to_string();
            }
            if let Some(g) = op.get("ghost").and_then(|v| v.as_bool()) {
                o.ghost = g;
            }
            if o.html.trim().is_empty() {
                return Err("an overlay needs \"html\"".into());
            }
            created.push(o.id.clone());
            match existing {
                Some(i) => p.overlays[i] = o,
                None => p.overlays.push(o),
            }
        }
        "delete_overlay" => {
            let id = s(op, "id").ok_or("missing \"id\"")?;
            let n = p.overlays.len();
            p.overlays.retain(|o| o.id != id);
            if p.overlays.len() == n {
                return Err(format!("no overlay {id}"));
            }
        }
        "add_caption" => {
            let id = new_id("t");
            p.captions.push(Caption {
                id: id.clone(),
                at: num(op, "at").ok_or("missing \"at\"")?,
                dur: num(op, "dur").unwrap_or(2.5),
                text: s(op, "text").ok_or("missing \"text\"")?.to_string(),
            });
            created.push(id);
        }
        "set_captions" => {
            let list = op
                .get("captions")
                .and_then(|v| v.as_array())
                .ok_or("missing \"captions\"")?;
            p.captions = list
                .iter()
                .filter_map(|c| {
                    Some(Caption {
                        id: new_id("t"),
                        at: c.get("at")?.as_f64()?,
                        dur: c.get("dur").and_then(|v| v.as_f64()).unwrap_or(2.5),
                        text: c.get("text")?.as_str()?.to_string(),
                    })
                })
                .collect();
        }
        "delete_caption" => {
            let id = s(op, "id").ok_or("missing \"id\"")?;
            p.captions.retain(|c| c.id != id);
        }
        "update_caption" => {
            let id = s(op, "id").ok_or("missing \"id\"")?;
            let c = p.captions.iter_mut().find(|c| c.id == id).ok_or("no such caption")?;
            if let Some(v) = num(op, "at") {
                c.at = v.max(0.0);
            }
            if let Some(v) = num(op, "dur") {
                c.dur = v.max(0.1);
            }
            if let Some(t) = s(op, "text") {
                c.text = t.to_string();
            }
        }
        "add_marker" => p.markers.push(Marker {
            t: num(op, "t").ok_or("missing \"t\"")?,
            label: s(op, "label").unwrap_or("").to_string(),
        }),
        // The user's own side of the style: their guidelines and the lock.
        // Only the window sends it (`apply_all_ai` refuses it from the AI).
        "set_style_user" => {
            if let Some(u) = op.get("user").and_then(|v| v.as_str()) {
                p.style.user = u.to_string();
            }
            if let Some(l) = op.get("locked").and_then(|v| v.as_bool()) {
                p.style.locked = l;
            }
        }
        "set_style" => {
            if p.style.locked && op.get("force").and_then(|v| v.as_bool()) != Some(true) {
                return Err("the style is locked by the user; ask before changing it".into());
            }
            if let Some(g) = s(op, "guide") {
                p.style.guide = g.to_string();
            }
            if let Some(c) = s(op, "css") {
                p.style.css = c.to_string();
            }
        }
        "set_track" => {
            let id = s(op, "track").ok_or("missing \"track\"")?;
            let t = p
                .tracks
                .iter_mut()
                .find(|t| t.id == id)
                .ok_or_else(|| format!("no track {id}"))?;
            if let Some(v) = num(op, "volume") {
                t.volume = v;
            }
            if let Some(v) = op.get("muted").and_then(|v| v.as_bool()) {
                t.muted = v;
            }
            if let Some(v) = op.get("hidden").and_then(|v| v.as_bool()) {
                t.hidden = v;
            }
            if let Some(v) = op.get("locked").and_then(|v| v.as_bool()) {
                t.locked = v;
            }
            if let Some(v) = op.get("solo").and_then(|v| v.as_bool()) {
                t.solo = v;
            }
            if let Some(n) = s(op, "name") {
                t.name = n.to_string();
            }
        }
        "set_project" => {
            if let Some(t) = s(op, "title") {
                p.title = t.to_string();
            }
            if let (Some(w), Some(h)) = (num(op, "width"), num(op, "height")) {
                p.width = w as u32;
                p.height = h as u32;
            }
            if let Some(b) = s(op, "background") {
                p.background = b.to_string();
            }
        }
        other => return Err(format!("unknown op {other}")),
    }
    p.sanitize();
    Ok(created)
}

/// Apply a list atomically: all or nothing.
/// Operations only the person may send: the AI never unlocks a style or
/// rewrites the user's own guidelines.
pub const USER_ONLY_OPS: &[&str] = &["set_style_user"];

/// `apply_all` for the AI tools: the user-only operations are refused.
pub fn apply_all_ai(p: &mut Project, ops: &[Value]) -> Result<Vec<String>, String> {
    for (i, op) in ops.iter().enumerate() {
        let kind = op.get("op").and_then(|v| v.as_str()).unwrap_or("");
        if USER_ONLY_OPS.contains(&kind) {
            return Err(format!("operation {}: {kind} is the user's own setting", i + 1));
        }
    }
    apply_all(p, ops)
}

pub fn apply_all(p: &mut Project, ops: &[Value]) -> Result<Vec<String>, String> {
    let mut work = p.clone();
    let mut ids = Vec::new();
    for (i, op) in ops.iter().enumerate() {
        ids.extend(apply(&mut work, op).map_err(|e| format!("operation {}: {e}", i + 1))?);
    }
    *p = work;
    Ok(ids)
}

/* ── storage ─────────────────────────────────────────────────── */

pub fn projects_dir(home: &Path) -> PathBuf {
    crate::library::capture_dir(home).join("Projects")
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

pub fn path_of(home: &Path, id: &str) -> Option<PathBuf> {
    valid_id(id).then(|| projects_dir(home).join(format!("{id}.json")))
}

pub fn load(home: &Path, id: &str) -> Option<Project> {
    let b = std::fs::read(path_of(home, id)?).ok()?;
    let mut p: Project = serde_json::from_slice(&b).ok()?;
    p.id = id.to_string();
    Some(p)
}

/// Save, keeping the previous copy in the version history (last 50).
pub fn save(home: &Path, p: &mut Project) -> Result<(), String> {
    write(home, p, true)
}

/// Save a project restored from version `ts` as one step of Undo: the
/// current state is not pushed on the history and `ts` is taken off it, so
/// the next Undo goes one step further back instead of redoing this one.
pub fn save_undone(home: &Path, p: &mut Project, ts: u64) -> Result<(), String> {
    write(home, p, false)?;
    if valid_id(&p.id) {
        let _ = std::fs::remove_file(
            projects_dir(home)
                .join(".versions")
                .join(&p.id)
                .join(format!("{ts}.json")),
        );
    }
    Ok(())
}

fn write(home: &Path, p: &mut Project, snapshot: bool) -> Result<(), String> {
    let path = path_of(home, &p.id).ok_or("bad project id")?;
    let dir = projects_dir(home);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    if snapshot && path.exists() {
        let vdir = dir.join(".versions").join(&p.id);
        let _ = std::fs::create_dir_all(&vdir);
        let _ = std::fs::copy(&path, vdir.join(format!("{}.json", now_ms())));
        prune_versions(&vdir, 50);
    }
    p.updated = now_ms();
    p.revision += 1;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(
        &tmp,
        serde_json::to_vec_pretty(p).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

fn prune_versions(dir: &Path, keep: usize) {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|d| d.filter_map(|e| e.ok()).map(|e| e.path()).collect())
        .unwrap_or_default();
    v.sort();
    while v.len() > keep {
        let _ = std::fs::remove_file(v.remove(0));
    }
}

/// Version timestamps, newest first.
pub fn versions(home: &Path, id: &str) -> Vec<u64> {
    if !valid_id(id) {
        return Vec::new();
    }
    let mut v: Vec<u64> = std::fs::read_dir(projects_dir(home).join(".versions").join(id))
        .map(|d| {
            d.filter_map(|e| e.ok())
                .filter_map(|e| e.path().file_stem()?.to_str()?.parse().ok())
                .collect()
        })
        .unwrap_or_default();
    v.sort_unstable_by(|a, b| b.cmp(a));
    v
}

pub fn load_version(home: &Path, id: &str, ts: u64) -> Option<Project> {
    if !valid_id(id) {
        return None;
    }
    let b = std::fs::read(
        projects_dir(home)
            .join(".versions")
            .join(id)
            .join(format!("{ts}.json")),
    )
    .ok()?;
    serde_json::from_slice(&b).ok()
}

pub fn list(home: &Path) -> Vec<Value> {
    let mut out: Vec<(u64, Value)> = std::fs::read_dir(projects_dir(home))
        .map(|d| {
            d.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e == "json"))
                .filter_map(|p| {
                    let id = p.file_stem()?.to_str()?.to_string();
                    let pr = load(home, &id)?;
                    Some((
                        pr.updated,
                        serde_json::json!({
                            "id": id,
                            "title": pr.title,
                            "updated": pr.updated,
                            "duration": pr.duration(),
                            "width": pr.width,
                            "height": pr.height,
                            "clips": pr.clips.len(),
                        }),
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by_key(|a| std::cmp::Reverse(a.0));
    out.into_iter().map(|(_, v)| v).collect()
}

pub fn create(home: &Path, title: Option<&str>) -> Result<Project, String> {
    let mut p = Project {
        id: uuid::Uuid::new_v4().to_string(),
        title: title.unwrap_or("Untitled").to_string(),
        created: now_ms(),
        ..Project::default()
    };
    p.sanitize();
    save(home, &mut p)?;
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captions_update_in_place() {
        let mut p = Project::default();
        apply(&mut p, &json!({"op": "add_caption", "at": 1.0, "dur": 2.0, "text": "Ciao"})).unwrap();
        let id = p.captions[0].id.clone();
        apply(&mut p, &json!({"op": "update_caption", "id": id, "at": 3.0, "text": "Salve"})).unwrap();
        assert_eq!((p.captions[0].at, p.captions[0].dur, p.captions[0].text.as_str()), (3.0, 2.0, "Salve"));
        apply(&mut p, &json!({"op": "update_caption", "id": id, "dur": 0.0, "at": -2.0})).unwrap();
        assert_eq!((p.captions[0].at, p.captions[0].dur), (0.0, 0.1));
        assert!(apply(&mut p, &json!({"op": "update_caption", "id": "nope"})).is_err());
    }

    #[test]
    fn the_style_lock_is_the_users() {
        let mut p = Project::default();
        apply_all(&mut p, &[json!({"op": "set_style_user", "user": "warm colours", "locked": true})]).unwrap();
        assert!(p.style.locked);
        assert_eq!(p.style.user, "warm colours");
        // The AI can neither change a locked style nor unlock it.
        assert!(apply_all_ai(&mut p, &[json!({"op": "set_style", "guide": "neon"})]).is_err());
        assert!(apply_all_ai(&mut p, &[json!({"op": "set_style_user", "locked": false})]).is_err());
        assert!(p.style.locked);
        // The person can.
        apply_all(&mut p, &[json!({"op": "set_style_user", "locked": false})]).unwrap();
        assert!(!p.style.locked);
    }
    use serde_json::json;

    fn proj() -> Project {
        let mut p = Project::default();
        p.media.push(Media {
            id: "m1".into(),
            path: "/v/a.mp4".into(),
            info: super::super::media::Info {
                kind: "video".into(),
                duration: 60.0,
                width: 1920,
                height: 1080,
                fps: 30.0,
                audio_tracks: 3,
                has_video: true,
            },
            tracks: vec!["mix".into(), "mic".into(), "desktop".into()],
            ..Media::default()
        });
        p
    }

    #[test]
    fn undo_steps_back_one_change_at_a_time() {
        let home = std::env::temp_dir().join(format!("capture-undo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let mut p = Project {
            id: "undo-test".into(),
            ..Project::default()
        };
        let pause = || std::thread::sleep(std::time::Duration::from_millis(3));
        for title in ["a", "b", "c"] {
            p.title = title.into();
            save(&home, &mut p).unwrap();
            pause();
        }
        let undo = |home: &Path| {
            let cur = load(home, "undo-test").unwrap();
            let ts = versions(home, "undo-test")[0];
            let mut old = load_version(home, "undo-test", ts).unwrap();
            old.revision = cur.revision;
            save_undone(home, &mut old, ts).unwrap();
            pause();
            load(home, "undo-test").unwrap().title
        };
        assert_eq!(undo(&home), "b");
        assert_eq!(
            undo(&home),
            "a",
            "a second undo goes further back, not forward"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn placing_a_recording_splits_its_sources() {
        let mut p = proj();
        let ids = p.place_media("m1", 0.0);
        assert_eq!(ids.len(), 3);
        let audio: Vec<u32> = p
            .clips
            .iter()
            .filter(|c| c.track.starts_with('a'))
            .map(|c| c.audio_track)
            .collect();
        assert_eq!(audio, vec![1, 2]);
        assert_eq!(p.clips[0].volume, 0.0, "the picture clip is silent");
    }

    #[test]
    fn edits_leave_no_empty_slivers() {
        let mut p = proj();
        p.place_media("m1", 0.0);
        // A cut ending a hair after a clip's start would leave 1 ms of it.
        cut_range(&mut p, 0.0, 59.999, None);
        assert!(p.clips.iter().all(|c| c.len() >= MIN_PIECE / 2.0));
        // A clip trimmed to nothing is dropped, not stretched to 40 ms.
        let mut p = proj();
        p.place_media("m1", 0.0);
        let id = p.clips[0].id.clone();
        p.clips[0].out = p.clips[0].src_in;
        p.sanitize();
        assert!(p.clips.iter().all(|c| c.id != id));
    }

    #[test]
    fn cut_closes_the_gap_on_every_track() {
        let mut p = proj();
        p.place_media("m1", 0.0);
        apply(
            &mut p,
            &json!({"op": "cut_ranges", "ranges": [[10, 20], [30, 35]]}),
        )
        .unwrap();
        let v: Vec<&Clip> = p.clips.iter().filter(|c| c.track == "v1").collect();
        assert_eq!(v.len(), 3);
        assert!((p.duration() - 45.0).abs() < 1e-9);
        assert!((v[1].src_in - 20.0).abs() < 1e-9 && (v[1].at - 10.0).abs() < 1e-9);
    }

    #[test]
    fn split_and_speed() {
        let mut p = proj();
        let ids = apply(
            &mut p,
            &json!({"op": "add_clip", "media": "m1", "at": 0, "out": 10}),
        )
        .unwrap();
        let new = apply(&mut p, &json!({"op": "split_clip", "clip": ids[0], "t": 4})).unwrap();
        apply(
            &mut p,
            &json!({"op": "set_clip", "clip": new[0], "speed": 2}),
        )
        .unwrap();
        let c = p.clips.iter().find(|c| c.id == new[0]).unwrap();
        assert!((c.len() - 3.0).abs() < 1e-9);
    }

    #[test]
    fn bad_ops_are_explained_and_atomic() {
        let mut p = proj();
        let before = p.clone();
        let e = apply_all(
            &mut p,
            &[
                json!({"op": "add_clip", "media": "m1"}),
                json!({"op": "nope"}),
            ],
        )
        .unwrap_err();
        assert!(e.contains("operation 2"));
        assert_eq!(p, before);
    }

    #[test]
    fn sanitize_clamps_hostile_values() {
        let mut p = proj();
        p.width = 99_999;
        p.clips.push(Clip {
            id: "x".into(),
            track: "v1".into(),
            media: "m1".into(),
            speed: f64::NAN,
            out: 1e9,
            ..Clip::default()
        });
        p.clips.push(Clip {
            id: "y".into(),
            track: "v1".into(),
            media: "ghost".into(),
            ..Clip::default()
        });
        p.sanitize();
        assert_eq!(p.width, 3840);
        assert_eq!(p.clips.len(), 1);
        assert_eq!(p.clips[0].speed, 1.0);
        assert_eq!(p.clips[0].out, 60.0);
    }

    #[test]
    fn locked_style_is_kept() {
        let mut p = proj();
        p.style.locked = true;
        assert!(apply(&mut p, &json!({"op": "set_style", "guide": "neon"})).is_err());
    }
}
