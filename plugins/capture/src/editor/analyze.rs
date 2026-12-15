//! Operations that listen first: they measure the sound with ffmpeg and
//! turn into plain operations (`set_fx`, `set_keys`), so the result is
//! stored in the project and renders the same in the preview and the
//! export.
//!
//! - `normalize {clips, target?}`: each clip's gain so its loudness is
//!   `target` LUFS (default -16, EBU R128 integrated loudness of the part
//!   of the source the clip plays).
//! - `duck {clips | track, voice?, amount_db?, attack?, release?}`: the
//!   music clips get volume keys that dip by `amount_db` (default -12)
//!   while the voice speaks. The voice is every audio clip on the `voice`
//!   tracks (default: every other audio track), heard with
//!   `silencedetect`.

use serde_json::{json, Value};
use std::path::Path;
use std::process::Command;

use super::project::{Clip, Project};

pub const OPS: &[&str] = &["normalize", "duck"];

fn ids(op: &Value) -> Vec<String> {
    if let Some(a) = op.get("clips").and_then(|v| v.as_array()) {
        return a.iter().filter_map(|v| v.as_str().map(String::from)).collect();
    }
    op.get("clip").and_then(|v| v.as_str()).map(|s| vec![s.to_string()]).unwrap_or_default()
}

fn num(op: &Value, k: &str) -> Option<f64> {
    op.get(k).and_then(|v| v.as_f64()).filter(|v| v.is_finite())
}

/// The clip whose sound plays for `c`: itself on an audio track, else its
/// linked audio partner.
fn sound_clip<'a>(p: &'a Project, c: &'a Clip) -> Option<&'a Clip> {
    let audio = |x: &Clip| p.track(&x.track).is_some_and(|t| t.kind == "audio");
    if audio(c) {
        return Some(c);
    }
    if c.link.is_empty() {
        return None;
    }
    p.clips.iter().find(|x| x.link == c.link && x.id != c.id && audio(x))
}

fn run(args: &[String]) -> Result<String, String> {
    let out = Command::new("ffmpeg")
        .args(["-hide_banner", "-nostdin", "-nostats"])
        .args(args)
        .output()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    let err = String::from_utf8_lossy(&out.stderr).to_string();
    if !out.status.success() {
        return Err(err.lines().last().unwrap_or("ffmpeg failed").to_string());
    }
    Ok(err)
}

/// Integrated loudness (LUFS) of stream `stream` of `path` in `[from, to)`
/// of the source.
pub fn loudness(path: &Path, stream: u32, from: f64, to: f64) -> Result<f64, String> {
    let log = run(&[
        "-ss".into(),
        format!("{:.3}", from.max(0.0)),
        "-t".into(),
        format!("{:.3}", (to - from).max(0.05)),
        "-i".into(),
        path.display().to_string(),
        "-map".into(),
        format!("0:a:{stream}"),
        "-af".into(),
        "ebur128=framelog=quiet".into(),
        "-f".into(),
        "null".into(),
        "-".into(),
    ])?;
    // The summary: "Integrated loudness:\n    I:         -23.4 LUFS".
    let i = log.rfind("Integrated loudness").ok_or("no loudness measured")?;
    log[i..]
        .lines()
        .find_map(|l| l.trim().strip_prefix("I:").map(|v| v.trim().trim_end_matches("LUFS").trim().to_string()))
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > -70.0)
        .ok_or_else(|| "silent: nothing to normalize".to_string())
}

/// Spans of sound (not silence) in `[from, to)` of the source, in source
/// seconds.
pub fn speech(path: &Path, stream: u32, from: f64, to: f64, floor_db: f64) -> Result<Vec<(f64, f64)>, String> {
    let log = run(&[
        "-ss".into(),
        format!("{:.3}", from.max(0.0)),
        "-t".into(),
        format!("{:.3}", (to - from).max(0.05)),
        "-i".into(),
        path.display().to_string(),
        "-map".into(),
        format!("0:a:{stream}"),
        "-af".into(),
        format!("highpass=f=120,lowpass=f=5000,silencedetect=noise={floor_db:.0}dB:d=0.35"),
        "-f".into(),
        "null".into(),
        "-".into(),
    ])?;
    let mut silences: Vec<(f64, f64)> = Vec::new();
    let mut open: Option<f64> = None;
    for l in log.lines() {
        if let Some(i) = l.find("silence_start: ") {
            open = l[i + 15..].split_whitespace().next().and_then(|v| v.parse().ok());
        } else if let Some(i) = l.find("silence_end: ") {
            let end: Option<f64> = l[i + 13..].split_whitespace().next().and_then(|v| v.parse().ok());
            if let (Some(a), Some(b)) = (open.take(), end) {
                silences.push((a, b));
            }
        }
    }
    let len = to - from;
    if let Some(a) = open {
        silences.push((a, len));
    }
    // Sound is what is between the silences (times are relative to `from`).
    let mut out = Vec::new();
    let mut at = 0.0;
    for (a, b) in silences {
        if a > at + 0.05 {
            out.push((from + at, from + a.min(len)));
        }
        at = b.max(at);
    }
    if at < len - 0.05 {
        out.push((from + at, to));
    }
    Ok(out)
}

/// Source span `[a, b)` of clip `c` played on the timeline.
fn to_timeline(c: &Clip, a: f64, b: f64) -> (f64, f64) {
    let speed = c.speed.max(1e-6);
    if c.reverse {
        (c.at + (c.out - b) / speed, c.at + (c.out - a) / speed)
    } else {
        (c.at + (a - c.src_in) / speed, c.at + (b - c.src_in) / speed)
    }
}

/// The plain operations for one listening operation.
pub fn expand(p: &Project, op: &Value) -> Result<Vec<Value>, String> {
    match op.get("op").and_then(|v| v.as_str()).unwrap_or("") {
        "normalize" => normalize(p, op),
        "duck" => duck(p, op),
        k => Err(format!("{k} is not a listening operation")),
    }
}

fn normalize(p: &Project, op: &Value) -> Result<Vec<Value>, String> {
    let target = num(op, "target").unwrap_or(-16.0).clamp(-40.0, -5.0);
    let list = ids(op);
    if list.is_empty() {
        return Err("missing \"clips\"".into());
    }
    let mut out = Vec::new();
    let mut done = std::collections::HashSet::new();
    for id in list {
        let c = p.clips.iter().find(|c| c.id == id).ok_or_else(|| format!("no clip {id}"))?;
        let Some(s) = sound_clip(p, c) else { continue };
        if !done.insert(s.id.clone()) {
            continue;
        }
        let m = p.media(&s.media).ok_or("no media")?;
        if m.info.audio_tracks <= s.audio_track || s.hold > 0.0 {
            continue;
        }
        let i = loudness(&m.path, s.audio_track, s.src_in, s.out)?;
        let vol = if s.has_keys("volume") { 1.0 } else { s.volume.max(1e-3) };
        let gain = (target - i - 20.0 * vol.log10()).clamp(-30.0, 30.0);
        out.push(json!({ "op": "set_fx", "clip": s.id, "gain_db": (gain * 10.0).round() / 10.0 }));
    }
    if out.is_empty() {
        return Err("none of these clips has sound".into());
    }
    Ok(out)
}

fn duck(p: &Project, op: &Value) -> Result<Vec<Value>, String> {
    let amount = num(op, "amount_db").unwrap_or(-12.0).clamp(-40.0, -1.0);
    let attack = num(op, "attack").unwrap_or(0.25).clamp(0.02, 3.0);
    let release = num(op, "release").unwrap_or(0.6).clamp(0.02, 5.0);
    let audio = |c: &Clip| p.track(&c.track).is_some_and(|t| t.kind == "audio");
    let mut music: Vec<&Clip> = ids(op).iter().filter_map(|id| p.clips.iter().find(|c| &c.id == id)).collect();
    if let Some(tr) = op.get("track").and_then(|v| v.as_str()) {
        music.extend(p.clips.iter().filter(|c| c.track == tr && !c.ghost));
    }
    let music: Vec<&Clip> = music.into_iter().filter_map(|c| sound_clip(p, c)).collect();
    if music.is_empty() {
        return Err("missing the music: \"clips\" or \"track\"".into());
    }
    let music_tracks: std::collections::HashSet<&str> = music.iter().map(|c| c.track.as_str()).collect();
    let voice_tracks: Vec<String> = match op.get("voice").and_then(|v| v.as_str()) {
        Some(t) => vec![t.to_string()],
        None => p
            .tracks
            .iter()
            .filter(|t| t.kind == "audio" && !t.muted && !music_tracks.contains(t.id.as_str()))
            .map(|t| t.id.clone())
            .collect(),
    };
    // Where the voice speaks, on the timeline.
    let mut spans: Vec<(f64, f64)> = Vec::new();
    for c in p.clips.iter().filter(|c| !c.ghost && audio(c) && voice_tracks.contains(&c.track) && c.hold <= 0.0) {
        let Some(m) = p.media(&c.media) else { continue };
        if m.info.audio_tracks <= c.audio_track || c.volume <= 0.0 {
            continue;
        }
        for (a, b) in speech(&m.path, c.audio_track, c.src_in, c.out, -38.0)? {
            let (x, y) = to_timeline(c, a, b);
            spans.push((x.max(c.at), y.min(c.end())));
        }
    }
    if spans.is_empty() {
        return Err("no voice heard on the other audio tracks".into());
    }
    // Merge spans closer than the release (the music stays down between
    // words).
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut merged: Vec<(f64, f64)> = Vec::new();
    for s in spans {
        match merged.last_mut() {
            Some(l) if s.0 <= l.1 + attack + release + 0.4 => l.1 = l.1.max(s.1),
            _ => merged.push(s),
        }
    }
    let mut out = Vec::new();
    for c in music {
        let base = if c.has_keys("volume") { c.value_at("volume", 0.0, c.volume) } else { c.volume };
        let low = base * 10f64.powf(amount / 20.0);
        let len = c.len();
        let mut keys: Vec<(f64, f64)> = Vec::new();
        for (a, b) in &merged {
            let (u0, u1) = (a - c.at, b - c.at);
            if u1 <= 0.0 || u0 >= len {
                continue;
            }
            let down0 = (u0 - attack).max(0.0);
            let down1 = u0.max(0.0);
            let up0 = u1.min(len);
            let up1 = (u1 + release).min(len);
            if down0 > 0.0 {
                keys.push((down0, base));
            }
            keys.push((down1, low));
            keys.push((up0, low));
            if up1 < len {
                keys.push((up1, base));
            }
        }
        if keys.is_empty() {
            continue;
        }
        let r3 = |v: f64| (v * 1000.0).round() / 1000.0;
        keys.dedup_by(|b, a| (a.0 - b.0).abs() < 1e-3);
        let list: Vec<Value> = keys.iter().map(|(t, v)| json!([r3(*t), r3(*v)])).collect();
        out.push(json!({ "op": "set_keys", "clip": c.id, "prop": "volume", "keys": list }));
    }
    if out.is_empty() {
        return Err("the music does not play while the voice speaks".into());
    }
    Ok(out)
}
