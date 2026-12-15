//! Editing operations beyond the basic ones in `project.rs`: linked clips,
//! ripple / roll / slip / slide, the razor, insert and overwrite, freeze
//! frames, tracks, transitions, keyframes and effects. Every operation is
//! plain data (the same JSON the window and the AI send) and leaves the
//! project sanitized by [`super::project::apply`].

use serde_json::Value;
use std::collections::{HashMap, HashSet};

use super::project::{
    new_id, xfade_name, Clip, Fx, Key, Project, Track, Transition, KEY_PROPS, MIN_PIECE,
};

/// Operations this module answers.
pub const OPS: &[&str] = &[
    "move_clip",
    "trim_clip",
    "split_clip",
    "delete_clip",
    "ripple_delete",
    "close_gaps",
    "ripple_trim",
    "roll",
    "slip",
    "slide",
    "razor",
    "duplicate",
    "lift_range",
    "insert_media",
    "freeze_frame",
    "link",
    "unlink",
    "add_track",
    "delete_track",
    "move_track",
    "set_fx",
    "set_keys",
    "add_key",
    "delete_key",
    "add_transition",
    "set_transition",
    "delete_transition",
];

const EPS: f64 = 0.02;

fn num(op: &Value, k: &str) -> Option<f64> {
    op.get(k).and_then(|v| v.as_f64()).filter(|v| v.is_finite())
}

fn s<'a>(op: &'a Value, k: &str) -> Option<&'a str> {
    op.get(k).and_then(|v| v.as_str())
}

fn flag(op: &Value, k: &str) -> bool {
    op.get(k).and_then(|v| v.as_bool()).unwrap_or(false)
}

/// `clips: [..]`, or `clip` / `id`.
fn clip_ids(op: &Value) -> Vec<String> {
    if let Some(a) = op.get("clips").and_then(|v| v.as_array()) {
        return a.iter().filter_map(|v| v.as_str().map(String::from)).collect();
    }
    s(op, "clip")
        .or_else(|| s(op, "id"))
        .map(|x| vec![x.to_string()])
        .unwrap_or_default()
}

fn idx(p: &Project, id: &str) -> Result<usize, String> {
    p.clips
        .iter()
        .position(|c| c.id == id)
        .ok_or_else(|| format!("no clip {id}"))
}

fn main_idx(p: &Project, op: &Value) -> Result<usize, String> {
    let id = clip_ids(op).into_iter().next().ok_or("missing \"clip\"")?;
    idx(p, &id)
}

/// The clip and the clips linked to it (just the clip when `alone`).
pub fn group(p: &Project, i: usize, alone: bool) -> Vec<usize> {
    let link = &p.clips[i].link;
    if alone || link.is_empty() {
        return vec![i];
    }
    let mut g: Vec<usize> = (0..p.clips.len()).filter(|&j| p.clips[j].link == *link).collect();
    // The named clip first.
    g.sort_by_key(|&j| j != i);
    g
}

fn ensure_unlocked(p: &Project, idxs: &[usize]) -> Result<(), String> {
    for &i in idxs {
        let t = &p.clips[i].track;
        if p.track(t).is_some_and(|t| t.locked) {
            return Err(format!("track {t} is locked"));
        }
    }
    Ok(())
}

fn locked(p: &Project, track: &str) -> bool {
    p.track(track).is_some_and(|t| t.locked)
}

/// Keys of `c` inside clip-local `[u0, u1]`, shifted to start at 0, with a
/// key on each cut so every keyed property keeps its value there.
fn slice_keys(c: &Clip, u0: f64, u1: f64) -> Vec<Key> {
    let mut out = Vec::new();
    for prop in KEY_PROPS {
        let ks = c.keys_of(prop);
        if ks.is_empty() {
            continue;
        }
        out.push(Key { prop: prop.to_string(), t: 0.0, v: c.value_at(prop, u0, 0.0) });
        for (t, v) in ks {
            if t > u0 + 1e-4 && t < u1 - 1e-4 {
                out.push(Key { prop: prop.to_string(), t: t - u0, v });
            }
        }
        out.push(Key { prop: prop.to_string(), t: u1 - u0, v: c.value_at(prop, u1, 0.0) });
    }
    out
}

/// The part of `c` that plays at clip-local `[u0, u1)`, as its own clip
/// placed at `c.at + u0`. Works for reversed clips and freeze frames.
pub fn piece(c: &Clip, u0: f64, u1: f64) -> Clip {
    let mut r = c.clone();
    let sp = c.speed;
    if c.hold > 0.0 {
        r.hold = u1 - u0;
    } else if c.reverse {
        r.out = c.out - u0 * sp;
        r.src_in = c.out - u1 * sp;
    } else {
        r.src_in = c.src_in + u0 * sp;
        r.out = c.src_in + u1 * sp;
    }
    r.at = c.at + u0;
    if u0 > 1e-6 {
        r.fade_in = 0.0;
    }
    if u1 < c.len() - 1e-6 {
        r.fade_out = 0.0;
    }
    let len = u1 - u0;
    r.fade_in = r.fade_in.min(len);
    r.fade_out = r.fade_out.min(len);
    r.keys = slice_keys(c, u0, u1);
    r
}

/// Move a clip's timeline edges to `[start, end)`, its source following
/// (the media slides under the clip like a trim in any editor).
pub fn set_edges(c: &mut Clip, start: f64, end: f64) {
    let d0 = start - c.at;
    let len = (end - start).max(MIN_PIECE);
    if c.hold > 0.0 {
        c.hold = len;
    } else if c.reverse {
        c.out -= d0 * c.speed;
        c.src_in = c.out - len * c.speed;
    } else {
        c.src_in += d0 * c.speed;
        c.out = c.src_in + len * c.speed;
    }
    if d0.abs() > 1e-9 {
        for k in &mut c.keys {
            k.t -= d0;
        }
    }
    c.at = start;
}

/// Split clip `i` at timeline `t`; the right piece is a new clip (its id
/// returned). A transition leaving the clip now leaves the right piece.
fn split_at(p: &mut Project, i: usize, t: f64) -> Option<String> {
    let c = p.clips[i].clone();
    let u = t - c.at;
    if u <= MIN_PIECE || u >= c.len() - MIN_PIECE {
        return None;
    }
    let left = piece(&c, 0.0, u);
    let mut right = piece(&c, u, c.len());
    right.id = new_id("c");
    for x in &mut p.transitions {
        if x.a == c.id {
            x.a = right.id.clone();
        }
    }
    let id = right.id.clone();
    p.clips[i] = left;
    p.clips.push(right);
    Some(id)
}

/// Split every clip of `idxs` at `t`; the right pieces get one new link
/// when the clips were linked.
fn split_many(p: &mut Project, idxs: &[usize], t: f64) -> Vec<String> {
    let mut made = Vec::new();
    let mut links: HashMap<String, String> = HashMap::new();
    for &i in idxs {
        let link = p.clips[i].link.clone();
        if let Some(id) = split_at(p, i, t) {
            if !link.is_empty() {
                let nl = links.entry(link).or_insert_with(|| new_id("l")).clone();
                if let Some(c) = p.clips.iter_mut().find(|c| c.id == id) {
                    c.link = nl;
                }
            }
            made.push(id);
        }
    }
    made
}

/// Shift by `delta` everything starting at or after `t` (on `tracks`, or
/// everywhere including graphics, captions and markers), except `skip`.
fn shift_after(p: &mut Project, t: f64, delta: f64, tracks: Option<&HashSet<String>>, skip: &HashSet<String>) {
    for c in &mut p.clips {
        if skip.contains(&c.id) || c.at < t - 1e-6 {
            continue;
        }
        if tracks.is_none_or(|ts| ts.contains(&c.track)) {
            c.at = (c.at + delta).max(0.0);
        }
    }
    if tracks.is_none() {
        for o in &mut p.overlays {
            if o.at >= t - 1e-6 {
                o.at = (o.at + delta).max(0.0);
            }
        }
        for c in &mut p.captions {
            if c.at >= t - 1e-6 {
                c.at = (c.at + delta).max(0.0);
            }
        }
        for m in &mut p.markers {
            if m.t >= t - 1e-6 {
                m.t = (m.t + delta).max(0.0);
            }
        }
    }
}

fn delete_idxs(p: &mut Project, idxs: &HashSet<usize>) {
    let mut i = 0;
    p.clips.retain(|_| {
        let keep = !idxs.contains(&i);
        i += 1;
        keep
    });
}

/// Merge `[a, b)` spans.
fn merge(mut v: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (a, b) in v {
        match out.last_mut() {
            Some(l) if a <= l.1 + 1e-6 => l.1 = l.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

fn next_on_track(p: &Project, i: usize) -> Option<usize> {
    let c = &p.clips[i];
    p.clips
        .iter()
        .position(|o| o.track == c.track && o.id != c.id && (o.at - c.end()).abs() < EPS)
}

fn prev_on_track(p: &Project, i: usize) -> Option<usize> {
    let c = &p.clips[i];
    p.clips
        .iter()
        .position(|o| o.track == c.track && o.id != c.id && (o.end() - c.at).abs() < EPS)
}

fn media_len(p: &Project, c: &Clip) -> f64 {
    p.media(&c.media)
        .map(|m| if m.info.kind == "image" { 24.0 * 3600.0 } else { m.info.duration })
        .unwrap_or(0.0)
}

/// A new track of `kind` after the others of its kind (a video track there
/// is drawn on top), named "Video 2", "Audio 3"... unless `name` is given.
pub(crate) fn add_track(p: &mut Project, kind: &str, name: Option<&str>) -> String {
    let id = next_track_id(p, kind);
    let name = name.map(String::from).unwrap_or_else(|| {
        let n = p.tracks.iter().filter(|t| t.kind == kind).count() + 1;
        match kind {
            "video" => format!("Video {n}"),
            "audio" => format!("Audio {n}"),
            _ => format!("Graphics {n}"),
        }
    });
    let track = Track { id: id.clone(), kind: kind.into(), name, volume: 1.0, ..Track::default() };
    let pos = p.tracks.iter().rposition(|t| t.kind == kind).map(|i| i + 1).unwrap_or(p.tracks.len());
    p.tracks.insert(pos, track);
    id
}

fn next_track_id(p: &Project, kind: &str) -> String {
    let prefix = match kind {
        "video" => "v",
        "audio" => "a",
        "overlay" => "o",
        _ => "c",
    };
    (1..)
        .map(|n| format!("{prefix}{n}"))
        .find(|id| p.track(id).is_none())
        .unwrap()
}

pub fn apply(p: &mut Project, kind: &str, op: &Value) -> Result<Vec<String>, String> {
    let alone = flag(op, "alone");
    let mut created = Vec::new();
    match kind {
        "move_clip" => {
            let i = main_idx(p, op)?;
            let g = group(p, i, alone);
            ensure_unlocked(p, &g)?;
            if let Some(at) = num(op, "at") {
                let delta = at.max(0.0) - p.clips[i].at;
                // The group keeps its shape; it stops at zero as one piece.
                let min_at = g.iter().map(|&j| p.clips[j].at).fold(f64::INFINITY, f64::min);
                let delta = delta.max(-min_at);
                for &j in &g {
                    p.clips[j].at += delta;
                }
            }
            if let Some(t) = s(op, "track") {
                let tr = p.track(t).ok_or_else(|| format!("no track {t}"))?;
                if tr.kind != p.track(&p.clips[i].track).map(|t| t.kind.clone()).unwrap_or_default() {
                    return Err(format!("track {t} is a {} track", tr.kind));
                }
                if tr.locked {
                    return Err(format!("track {t} is locked"));
                }
                let t = tr.id.clone();
                p.clips[i].track = t;
            }
        }
        "trim_clip" => {
            let i = main_idx(p, op)?;
            let g = group(p, i, alone);
            ensure_unlocked(p, &g)?;
            let before = p.clips[i].clone();
            {
                let c = &mut p.clips[i];
                if let Some(v) = num(op, "in") {
                    c.src_in = v;
                }
                if let Some(v) = num(op, "out") {
                    c.out = v;
                }
                if let Some(v) = num(op, "hold") {
                    c.hold = v.max(MIN_PIECE);
                }
                if let Some(v) = num(op, "at") {
                    c.at = v.max(0.0);
                }
            }
            let after = p.clips[i].clone();
            let (ns, ne) = (after.at, after.end());
            // A new in point at the same place is a slip of the source: the
            // linked sound slips with the picture so they stay in sync.
            let slip = if before.hold > 0.0 || before.reverse {
                0.0
            } else {
                after.src_in - (before.src_in + (after.at - before.at) * before.speed)
            };
            for &j in g.iter().skip(1) {
                let o = p.clips[j].clone();
                let start = if (o.at - before.at).abs() < EPS { ns } else { o.at };
                let end = if (o.end() - before.end()).abs() < EPS { ne } else { o.end() };
                if (start, end) != (o.at, o.end()) && end - start > MIN_PIECE {
                    set_edges(&mut p.clips[j], start, end);
                }
                if slip != 0.0 && !o.reverse && o.hold == 0.0 {
                    let c = &mut p.clips[j];
                    c.src_in += slip;
                    c.out += slip;
                }
            }
        }
        "split_clip" => {
            let i = main_idx(p, op)?;
            let t = num(op, "t").ok_or("missing \"t\" (timeline seconds)")?;
            let c = &p.clips[i];
            if t <= c.at + MIN_PIECE || t >= c.end() - MIN_PIECE {
                return Err("the split point must be inside the clip".into());
            }
            let g = group(p, i, alone);
            ensure_unlocked(p, &g)?;
            created = split_many(p, &g, t);
        }
        "delete_clip" => {
            let mut del = HashSet::new();
            for id in clip_ids(op) {
                let i = idx(p, &id)?;
                let g = group(p, i, alone);
                ensure_unlocked(p, &g)?;
                del.extend(g);
            }
            if del.is_empty() {
                return Err("missing \"clip\"".into());
            }
            delete_idxs(p, &del);
        }
        "ripple_delete" => {
            let mut del = HashSet::new();
            for id in clip_ids(op) {
                let i = idx(p, &id)?;
                let g = group(p, i, alone);
                ensure_unlocked(p, &g)?;
                del.extend(g);
            }
            if del.is_empty() {
                return Err("missing \"clips\"".into());
            }
            let spans = merge(del.iter().map(|&i| (p.clips[i].at, p.clips[i].end())).collect());
            let tracks: HashSet<String> = del.iter().map(|&i| p.clips[i].track.clone()).collect();
            delete_idxs(p, &del);
            for (a, b) in spans.into_iter().rev() {
                let busy = p.clips.iter().any(|c| !c.ghost && c.at < b - EPS && c.end() > a + EPS)
                    || p.overlays.iter().any(|o| o.at < b - EPS && o.at + o.dur > a + EPS);
                if busy {
                    // Something else plays there: only the deleted clips'
                    // tracks close up.
                    let ts: Vec<String> = tracks.iter().cloned().collect();
                    super::project::cut_range(p, a, b, Some(&ts));
                } else {
                    super::project::cut_range(p, a, b, None);
                }
            }
        }
        "close_gaps" => {
            let mut spans: Vec<(f64, f64)> = p
                .clips
                .iter()
                .filter(|c| !c.ghost)
                .map(|c| (c.at, c.end()))
                .collect();
            spans.extend(p.overlays.iter().filter(|o| !o.ghost).map(|o| (o.at, o.at + o.dur)));
            let spans = merge(spans);
            let mut gaps = Vec::new();
            let mut t = 0.0;
            for (a, b) in spans {
                if a > t + EPS {
                    gaps.push((t, a));
                }
                t = t.max(b);
            }
            for (a, b) in gaps.into_iter().rev() {
                super::project::cut_range(p, a, b, None);
            }
        }
        "ripple_trim" => {
            let i = main_idx(p, op)?;
            let t = num(op, "t").ok_or("missing \"t\" (where the edge goes, timeline seconds)")?;
            let edge = s(op, "edge").unwrap_or("out");
            let g = group(p, i, alone);
            ensure_unlocked(p, &g)?;
            let c = p.clips[i].clone();
            let skip: HashSet<String> = g.iter().map(|&j| p.clips[j].id.clone()).collect();
            if edge == "out" {
                let end = t.max(c.at + MIN_PIECE);
                let end = end.min(c.at + max_len(p, &c));
                let delta = end - c.end();
                for &j in &g {
                    let o = p.clips[j].clone();
                    if (o.end() - c.end()).abs() < EPS {
                        set_edges(&mut p.clips[j], o.at, o.end() + delta);
                    }
                }
                shift_after(p, c.end() - EPS, delta, None, &skip);
            } else {
                // The head moves, the clip stays where it is and gets shorter
                // (or longer); everything after it follows.
                let d = (t - c.at).min(c.len() - MIN_PIECE).max(-head_room(&c));
                for &j in &g {
                    let o = p.clips[j].clone();
                    if (o.at - c.at).abs() < EPS {
                        set_edges(&mut p.clips[j], o.at + d, o.end());
                        p.clips[j].at = o.at;
                        for k in &mut p.clips[j].keys {
                            k.t = k.t.max(0.0);
                        }
                    }
                }
                shift_after(p, c.end() - EPS, -d, None, &skip);
            }
        }
        "roll" => {
            let i = main_idx(p, op)?;
            let t = num(op, "t").ok_or("missing \"t\" (the new cut, timeline seconds)")?;
            let j = next_on_track(p, i).ok_or("no clip right after this one on its track")?;
            let (a, b) = (p.clips[i].clone(), p.clips[j].clone());
            let t = t
                .max(a.at + MIN_PIECE)
                .min(b.end() - MIN_PIECE)
                .min(a.at + max_len(p, &a))
                .max(b.end() - max_len(p, &b))
                .max(b.at - head_room(&b));
            let ga = group(p, i, alone);
            let gb = group(p, j, alone);
            ensure_unlocked(p, &ga)?;
            ensure_unlocked(p, &gb)?;
            for k in ga {
                let o = p.clips[k].clone();
                if (o.end() - a.end()).abs() < EPS {
                    set_edges(&mut p.clips[k], o.at, t);
                }
            }
            for k in gb {
                let o = p.clips[k].clone();
                if (o.at - b.at).abs() < EPS {
                    set_edges(&mut p.clips[k], t, o.end());
                }
            }
        }
        "slip" => {
            let i = main_idx(p, op)?;
            let delta = num(op, "delta").ok_or("missing \"delta\" (source seconds)")?;
            let g = group(p, i, alone);
            ensure_unlocked(p, &g)?;
            for j in g {
                let c = &p.clips[j];
                if c.hold > 0.0 {
                    let d = delta.clamp(-c.src_in, media_len(p, c) - c.src_in);
                    p.clips[j].src_in += d;
                    continue;
                }
                let d = delta.clamp(-c.src_in, (media_len(p, c) - c.out).max(0.0));
                let c = &mut p.clips[j];
                c.src_in += d;
                c.out += d;
            }
        }
        "slide" => {
            let i = main_idx(p, op)?;
            let delta = num(op, "delta").ok_or("missing \"delta\" (timeline seconds)")?;
            let g = group(p, i, alone);
            ensure_unlocked(p, &g)?;
            for j in g {
                let prev = prev_on_track(p, j);
                let next = next_on_track(p, j);
                let c = p.clips[j].clone();
                let mut d = delta;
                if let Some(pi) = prev {
                    let pc = &p.clips[pi];
                    d = d.max(-(pc.len() - MIN_PIECE)).min(max_len(p, pc) - pc.len());
                } else {
                    d = d.max(-c.at);
                }
                if let Some(ni) = next {
                    let nc = &p.clips[ni];
                    d = d.min(nc.len() - MIN_PIECE).max(-head_room(nc));
                }
                if let Some(pi) = prev {
                    let pc = p.clips[pi].clone();
                    set_edges(&mut p.clips[pi], pc.at, pc.end() + d);
                }
                if let Some(ni) = next {
                    let nc = p.clips[ni].clone();
                    set_edges(&mut p.clips[ni], nc.at + d, nc.end());
                }
                p.clips[j].at = c.at + d;
            }
        }
        "razor" => {
            let t = num(op, "t").ok_or("missing \"t\"")?;
            let only: Option<HashSet<String>> = op.get("tracks").and_then(|v| v.as_array()).map(|a| {
                a.iter().filter_map(|v| v.as_str().map(String::from)).collect()
            });
            let idxs: Vec<usize> = (0..p.clips.len())
                .filter(|&i| {
                    let c = &p.clips[i];
                    !c.ghost
                        && !locked(p, &c.track)
                        && only.as_ref().is_none_or(|o| o.contains(&c.track))
                        && t > c.at + MIN_PIECE
                        && t < c.end() - MIN_PIECE
                })
                .collect();
            created = split_many(p, &idxs, t);
        }
        "duplicate" => {
            let mut set: Vec<usize> = Vec::new();
            for id in clip_ids(op) {
                let i = idx(p, &id)?;
                for j in group(p, i, alone) {
                    if !set.contains(&j) {
                        set.push(j);
                    }
                }
            }
            if set.is_empty() {
                return Err("missing \"clips\"".into());
            }
            let first = set.iter().map(|&i| p.clips[i].at).fold(f64::INFINITY, f64::min);
            let at = num(op, "at").unwrap_or_else(|| set.iter().map(|&i| p.clips[i].end()).fold(0.0, f64::max));
            let mut links: HashMap<String, String> = HashMap::new();
            let copies: Vec<Clip> = set
                .iter()
                .map(|&i| {
                    let mut c = p.clips[i].clone();
                    c.id = new_id("c");
                    c.at = at + (c.at - first);
                    c.ghost = false;
                    if !c.link.is_empty() {
                        c.link = links.entry(c.link.clone()).or_insert_with(|| new_id("l")).clone();
                    }
                    c
                })
                .collect();
            for c in copies {
                if locked(p, &c.track) {
                    return Err(format!("track {} is locked", c.track));
                }
                created.push(c.id.clone());
                p.clips.push(c);
            }
        }
        "lift_range" => {
            let a = num(op, "from").ok_or("missing \"from\"")?;
            let b = num(op, "to").ok_or("missing \"to\"")?;
            let tracks: Option<Vec<String>> = op
                .get("tracks")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect());
            lift(p, a, b, tracks.as_deref());
        }
        "insert_media" => {
            let media = s(op, "media").ok_or("missing \"media\"")?;
            let m = p.media(media).ok_or_else(|| format!("no media {media}"))?.clone();
            let full = if m.info.kind == "image" { 5.0 } else { m.info.duration };
            let src_in = num(op, "in").unwrap_or(0.0).clamp(0.0, full);
            let out = num(op, "out").unwrap_or(full).clamp(src_in + MIN_PIECE, full.max(src_in + MIN_PIECE));
            let len = out - src_in;
            let at = num(op, "at").unwrap_or_else(|| p.duration()).max(0.0);
            let mode = s(op, "mode").unwrap_or("insert");
            if mode != "overwrite" {
                let idxs: Vec<usize> = (0..p.clips.len())
                    .filter(|&i| !locked(p, &p.clips[i].track))
                    .collect();
                split_many(p, &idxs, at);
                shift_after(p, at - 1e-6, len, None, &HashSet::new());
            }
            created = p.place_media_on(&m.id, at, s(op, "track"))?;
            if mode == "overwrite" {
                // Clear the span on the tracks the new clips landed on.
                let (mine, rest): (Vec<Clip>, Vec<Clip>) =
                    std::mem::take(&mut p.clips).into_iter().partition(|c| created.contains(&c.id));
                p.clips = rest;
                let ts: Vec<String> = mine.iter().map(|c| c.track.clone()).collect();
                lift(p, at, at + len, Some(&ts));
                p.clips.extend(mine);
            }
            for c in p.clips.iter_mut().filter(|c| created.contains(&c.id)) {
                if m.info.kind == "image" {
                    c.src_in = 0.0;
                    c.out = len;
                } else {
                    c.src_in = src_in;
                    c.out = out;
                }
            }
        }
        "freeze_frame" => {
            let i = main_idx(p, op)?;
            let t = num(op, "t").ok_or("missing \"t\"")?;
            let dur = num(op, "dur").unwrap_or(2.0).clamp(0.1, 600.0);
            let c = p.clips[i].clone();
            if t < c.at - 1e-6 || t > c.end() + 1e-6 {
                return Err("the frame must be inside the clip".into());
            }
            let g = group(p, i, alone);
            ensure_unlocked(p, &g)?;
            split_many(p, &g, t);
            shift_after(p, t - 1e-6, dur, None, &HashSet::new());
            let u = (t - c.at).clamp(0.0, c.len());
            let id = new_id("c");
            p.clips.push(Clip {
                id: id.clone(),
                at: t,
                src_in: c.src_at(u).min(media_len(p, &c) - 0.001).max(0.0),
                out: c.src_at(u).min(media_len(p, &c)).max(0.0) + MIN_PIECE,
                hold: dur,
                speed: 1.0,
                volume: 0.0,
                fade_in: 0.0,
                fade_out: 0.0,
                keys: Vec::new(),
                link: String::new(),
                reverse: false,
                ghost: false,
                ..c
            });
            created.push(id);
        }
        "link" => {
            let ids = clip_ids(op);
            if ids.len() < 2 {
                return Err("link needs two clips or more".into());
            }
            let l = new_id("l");
            for id in ids {
                let i = idx(p, &id)?;
                p.clips[i].link = l.clone();
            }
        }
        "unlink" => {
            for id in clip_ids(op) {
                let i = idx(p, &id)?;
                p.clips[i].link.clear();
            }
        }
        "add_track" => {
            let kind = s(op, "kind").unwrap_or("video");
            if !matches!(kind, "video" | "audio" | "overlay") {
                return Err("kind is video, audio or overlay".into());
            }
            created.push(add_track(p, kind, s(op, "name")));
        }
        "delete_track" => {
            let id = s(op, "track").ok_or("missing \"track\"")?;
            let t = p.track(id).ok_or_else(|| format!("no track {id}"))?.clone();
            if t.kind == "captions" {
                return Err("the captions track stays".into());
            }
            if t.locked {
                return Err(format!("track {id} is locked"));
            }
            p.tracks.retain(|x| x.id != id);
            p.clips.retain(|c| c.track != id);
            p.overlays.retain(|o| o.track != id);
        }
        "move_track" => {
            let id = s(op, "track").ok_or("missing \"track\"")?;
            let to = num(op, "index").ok_or("missing \"index\"")? as usize;
            let i = p.tracks.iter().position(|t| t.id == id).ok_or_else(|| format!("no track {id}"))?;
            let t = p.tracks.remove(i);
            let to = to.min(p.tracks.len());
            p.tracks.insert(to, t);
        }
        "set_fx" => {
            let ids = clip_ids(op);
            if ids.is_empty() {
                return Err("missing \"clip\"".into());
            }
            let known = serde_json::to_value(Fx::default()).unwrap();
            let fields = known.as_object().unwrap();
            let unknown: Vec<&String> = op
                .as_object()
                .map(|o| o.keys().filter(|k| !fields.contains_key(*k) && !matches!(k.as_str(), "op" | "clip" | "clips" | "id" | "ghost" | "_ghost_id")).collect())
                .unwrap_or_default();
            if let Some(k) = unknown.first() {
                return Err(format!("unknown effect {k}; known: {}", fields.keys().cloned().collect::<Vec<_>>().join(", ")));
            }
            for id in ids {
                let i = idx(p, &id)?;
                ensure_unlocked(p, &[i])?;
                let mut v = serde_json::to_value(&p.clips[i].fx).unwrap();
                for (k, _) in fields {
                    if let Some(x) = op.get(k) {
                        v[k] = x.clone();
                    }
                }
                p.clips[i].fx = serde_json::from_value(v).map_err(|e| format!("effects: {e}"))?;
            }
        }
        "set_keys" | "add_key" | "delete_key" => {
            let i = main_idx(p, op)?;
            ensure_unlocked(p, &[i])?;
            let prop = s(op, "prop").ok_or("missing \"prop\"")?.to_string();
            if !KEY_PROPS.contains(&prop.as_str()) {
                return Err(format!("prop is one of {}", KEY_PROPS.join(", ")));
            }
            let c = &mut p.clips[i];
            match kind {
                "set_keys" => {
                    let list = op.get("keys").and_then(|v| v.as_array()).ok_or("missing \"keys\": [[t, v], …]")?;
                    c.keys.retain(|k| k.prop != prop);
                    for k in list {
                        let (Some(t), Some(v)) = (k.get(0).and_then(|v| v.as_f64()), k.get(1).and_then(|v| v.as_f64())) else {
                            return Err("each key is [t, v]".into());
                        };
                        c.keys.push(Key { prop: prop.clone(), t, v });
                    }
                }
                "add_key" => {
                    let t = num(op, "t").ok_or("missing \"t\" (clip-local seconds)")?;
                    let v = num(op, "v").ok_or("missing \"v\"")?;
                    c.keys.retain(|k| !(k.prop == prop && (k.t - t).abs() < 1e-3));
                    c.keys.push(Key { prop, t, v });
                }
                _ => {
                    let t = num(op, "t").ok_or("missing \"t\"")?;
                    c.keys.retain(|k| !(k.prop == prop && (k.t - t).abs() < 0.02));
                }
            }
        }
        "add_transition" => {
            let i = main_idx(p, op)?;
            let edge = s(op, "edge").unwrap_or("out");
            let (a, b) = if edge == "in" {
                let j = prev_on_track(p, i).ok_or("no clip right before this one on its track")?;
                (j, i)
            } else {
                let j = next_on_track(p, i).ok_or("no clip right after this one on its track")?;
                (i, j)
            };
            ensure_unlocked(p, &[a, b])?;
            let audio_track = p.track(&p.clips[a].track).is_some_and(|t| t.kind == "audio");
            let kind = if audio_track {
                "crossfade".to_string()
            } else {
                let k = s(op, "kind").unwrap_or("dissolve");
                if xfade_name(k).is_none() {
                    return Err(format!("unknown transition {k}"));
                }
                k.to_string()
            };
            let dur = num(op, "dur").unwrap_or(1.0);
            let (ida, idb) = (p.clips[a].id.clone(), p.clips[b].id.clone());
            p.transitions.retain(|x| !(x.a == ida && x.b == idb));
            let id = new_id("x");
            p.transitions.push(Transition { id: id.clone(), a: ida, b: idb, kind, dur });
            created.push(id);
            // The linked sound crossfades on the same cut.
            if !audio_track && op.get("audio").and_then(|v| v.as_bool()).unwrap_or(true) {
                let ga = group(p, a, false);
                let gb = group(p, b, false);
                for &x in &ga[1..] {
                    for &y in &gb[1..] {
                        let (cx, cy) = (&p.clips[x], &p.clips[y]);
                        if cx.track == cy.track
                            && (cy.at - cx.end()).abs() < EPS
                            && p.track(&cx.track).is_some_and(|t| t.kind == "audio")
                        {
                            let (ix, iy) = (cx.id.clone(), cy.id.clone());
                            p.transitions.retain(|t| !(t.a == ix && t.b == iy));
                            let id = new_id("x");
                            p.transitions.push(Transition { id: id.clone(), a: ix, b: iy, kind: "crossfade".into(), dur });
                            created.push(id);
                        }
                    }
                }
            }
        }
        "set_transition" => {
            let id = s(op, "id").ok_or("missing \"id\"")?;
            let x = p.transitions.iter_mut().find(|x| x.id == id).ok_or_else(|| format!("no transition {id}"))?;
            if let Some(k) = s(op, "kind") {
                if x.kind != "crossfade" {
                    if xfade_name(k).is_none() {
                        return Err(format!("unknown transition {k}"));
                    }
                    x.kind = k.to_string();
                }
            }
            if let Some(d) = num(op, "dur") {
                x.dur = d;
            }
        }
        "delete_transition" => {
            let id = s(op, "id").ok_or("missing \"id\"")?;
            let n = p.transitions.len();
            p.transitions.retain(|x| x.id != id);
            if n == p.transitions.len() {
                return Err(format!("no transition {id}"));
            }
        }
        other => return Err(format!("unknown op {other}")),
    }
    Ok(created)
}

/// The longest a clip can play from its current start (media length).
fn max_len(p: &Project, c: &Clip) -> f64 {
    if c.hold > 0.0 {
        return 3600.0;
    }
    let ml = media_len(p, c);
    if c.reverse {
        (c.out / c.speed).max(c.len())
    } else {
        ((ml - c.src_in) / c.speed).max(c.len())
    }
}

/// How far the head can move back (media before the in point).
fn head_room(c: &Clip) -> f64 {
    if c.hold > 0.0 {
        return 3600.0;
    }
    if c.reverse {
        // Moving the head back shows more of the source's end, which is
        // limited by the media; the caller clamps through sanitize.
        3600.0
    } else {
        c.src_in / c.speed
    }
}

/// Remove `[a, b)` from the given tracks (all by default) without closing
/// the gap.
pub fn lift(p: &mut Project, a: f64, b: f64, tracks: Option<&[String]>) {
    if b <= a {
        return;
    }
    let on = |t: &str| tracks.is_none_or(|ts| ts.iter().any(|x| x == t));
    let mut out = Vec::with_capacity(p.clips.len() + 4);
    for c in std::mem::take(&mut p.clips) {
        if !on(&c.track) || c.end() <= a || c.at >= b {
            out.push(c);
            continue;
        }
        let (s0, len) = (c.at, c.len());
        if a - s0 > MIN_PIECE {
            out.push(piece(&c, 0.0, a - s0));
        }
        if s0 + len - b > MIN_PIECE {
            let mut r = piece(&c, b - s0, len);
            r.id = new_id("c");
            out.push(r);
        }
    }
    p.clips = out;
    if tracks.is_none() {
        p.overlays.retain(|o| o.at + o.dur <= a || o.at >= b);
        p.captions.retain(|c| c.at + c.dur <= a || c.at >= b);
    }
}

#[cfg(test)]
mod tests {
    use super::super::project::{apply, Media};
    use super::*;
    use serde_json::json;

    fn proj() -> Project {
        let mut p = Project::default();
        p.media.push(Media {
            id: "m1".into(),
            path: "/v/a.mp4".into(),
            info: crate::editor::media::Info {
                kind: "video".into(),
                duration: 30.0,
                width: 1920,
                height: 1080,
                fps: 30.0,
                audio_tracks: 1,
                has_video: true,
            },
            ..Media::default()
        });
        p
    }

    fn placed() -> (Project, String, String) {
        let mut p = proj();
        let ids = apply(&mut p, &json!({"op": "place_media", "media": "m1", "at": 0})).unwrap();
        (p, ids[0].clone(), ids[1].clone())
    }

    fn clip<'a>(p: &'a Project, id: &str) -> &'a Clip {
        p.clips.iter().find(|c| c.id == id).unwrap()
    }

    #[test]
    fn placed_video_and_sound_are_linked_and_move_together() {
        let (mut p, v, a) = placed();
        assert!(!clip(&p, &v).link.is_empty());
        assert_eq!(clip(&p, &v).link, clip(&p, &a).link);
        apply(&mut p, &json!({"op": "move_clip", "clip": v, "at": 4})).unwrap();
        assert_eq!(clip(&p, &a).at, 4.0);
        apply(&mut p, &json!({"op": "move_clip", "clip": v, "at": 6, "alone": true})).unwrap();
        assert_eq!(clip(&p, &v).at, 6.0);
        assert_eq!(clip(&p, &a).at, 4.0);
    }

    #[test]
    fn unlink_separates_the_sound() {
        let (mut p, v, a) = placed();
        apply(&mut p, &json!({"op": "unlink", "clips": [v.clone()]})).unwrap();
        // One clip left in the link: it links nothing any more.
        assert!(clip(&p, &a).link.is_empty());
        apply(&mut p, &json!({"op": "delete_clip", "clip": v})).unwrap();
        assert_eq!(p.clips.len(), 1);
        apply(&mut p, &json!({"op": "link", "clips": [a.clone()]})).unwrap_err();
    }

    #[test]
    fn split_and_trim_follow_the_link() {
        let (mut p, v, a) = placed();
        let made = apply(&mut p, &json!({"op": "split_clip", "clip": v, "t": 10})).unwrap();
        assert_eq!(made.len(), 2);
        assert_eq!(p.clips.len(), 4);
        let rights: Vec<&Clip> = p.clips.iter().filter(|c| made.contains(&c.id)).collect();
        assert_eq!(rights[0].link, rights[1].link);
        assert_ne!(rights[0].link, clip(&p, &v).link);
        apply(&mut p, &json!({"op": "trim_clip", "clip": v, "out": 8})).unwrap();
        assert!((clip(&p, &a).end() - 8.0).abs() < 1e-9);
    }

    #[test]
    fn ripple_delete_closes_the_gap_everywhere() {
        let (mut p, v, _) = placed();
        apply(&mut p, &json!({"op": "razor", "t": 10})).unwrap();
        apply(&mut p, &json!({"op": "razor", "t": 20})).unwrap();
        apply(&mut p, &json!({"op": "add_caption", "at": 25, "dur": 1, "text": "x"})).unwrap();
        let mid = p.clips.iter().find(|c| (c.at - 10.0).abs() < 1e-9 && c.track == "v1").unwrap().id.clone();
        apply(&mut p, &json!({"op": "ripple_delete", "clips": [mid]})).unwrap();
        assert_eq!(p.clips.len(), 4);
        assert!((p.duration() - 20.0).abs() < 1e-6, "{}", p.duration());
        assert!((p.captions[0].at - 15.0).abs() < 1e-9);
        let _ = v;
    }

    #[test]
    fn close_gaps_pulls_everything_together() {
        let (mut p, v, _) = placed();
        apply(&mut p, &json!({"op": "move_clip", "clip": v, "at": 5})).unwrap();
        apply(&mut p, &json!({"op": "close_gaps"})).unwrap();
        assert!(p.clips.iter().all(|c| c.at.abs() < 1e-9));
    }

    #[test]
    fn ripple_trim_moves_what_follows() {
        let (mut p, v, _) = placed();
        apply(&mut p, &json!({"op": "razor", "t": 10})).unwrap();
        apply(&mut p, &json!({"op": "ripple_trim", "clip": v, "edge": "out", "t": 7})).unwrap();
        let right = p.clips.iter().find(|c| c.track == "v1" && c.id != v).unwrap();
        assert!((right.at - 7.0).abs() < 1e-9);
        assert!((right.src_in - 10.0).abs() < 1e-9);
        // Head: the clip stays at 0 and starts later in its source.
        apply(&mut p, &json!({"op": "ripple_trim", "clip": v, "edge": "in", "t": 2})).unwrap();
        let c = clip(&p, &v);
        assert!(c.at.abs() < 1e-9 && (c.src_in - 2.0).abs() < 1e-9 && (c.len() - 5.0).abs() < 1e-9);
    }

    #[test]
    fn roll_slip_and_slide_keep_the_length() {
        let (mut p, v, _) = placed();
        apply(&mut p, &json!({"op": "trim_clip", "clip": v, "in": 5, "out": 25})).unwrap();
        apply(&mut p, &json!({"op": "razor", "t": 10})).unwrap();
        let before = p.duration();
        apply(&mut p, &json!({"op": "roll", "clip": v, "t": 12})).unwrap();
        assert!((clip(&p, &v).end() - 12.0).abs() < 1e-9);
        assert!((p.duration() - before).abs() < 1e-9);
        apply(&mut p, &json!({"op": "slip", "clip": v, "delta": 2})).unwrap();
        assert!((clip(&p, &v).src_in - 7.0).abs() < 1e-9);
        assert!((clip(&p, &v).len() - 12.0).abs() < 1e-9);
        let right = p.clips.iter().find(|c| c.track == "v1" && c.id != v).unwrap().id.clone();
        apply(&mut p, &json!({"op": "razor", "t": 16})).unwrap();
        apply(&mut p, &json!({"op": "slide", "clip": right, "delta": 1})).unwrap();
        assert!((clip(&p, &right).at - 13.0).abs() < 1e-9);
        assert!((clip(&p, &v).end() - 13.0).abs() < 1e-9);
        assert!((p.duration() - before).abs() < 1e-9);
    }

    #[test]
    fn reversed_and_frozen_clips_split_correctly() {
        let (mut p, v, _) = placed();
        apply(&mut p, &json!({"op": "unlink", "clips": [v.clone()]})).unwrap();
        apply(&mut p, &json!({"op": "set_clip", "clip": v, "reverse": true})).unwrap();
        apply(&mut p, &json!({"op": "split_clip", "clip": v, "t": 10})).unwrap();
        let l = clip(&p, &v);
        // The first ten seconds of a reversed clip are the source's last ten.
        assert!((l.src_in - 20.0).abs() < 1e-9 && (l.out - 30.0).abs() < 1e-9);
        let made = apply(&mut p, &json!({"op": "freeze_frame", "clip": v, "t": 3, "dur": 2})).unwrap();
        let f = clip(&p, &made[0]);
        assert_eq!(f.hold, 2.0);
        assert!((f.src_in - 27.0).abs() < 1e-9);
        assert!((p.duration() - 32.0).abs() < 1e-6);
    }

    #[test]
    fn insert_pushes_and_overwrite_replaces() {
        let (mut p, _, _) = placed();
        apply(&mut p, &json!({"op": "insert_media", "media": "m1", "at": 10, "in": 0, "out": 4})).unwrap();
        assert!((p.duration() - 34.0).abs() < 1e-6);
        apply(&mut p, &json!({"op": "insert_media", "media": "m1", "at": 0, "in": 0, "out": 2, "mode": "overwrite"})).unwrap();
        assert!((p.duration() - 34.0).abs() < 1e-6);
        let at_zero = p.clips.iter().filter(|c| c.at.abs() < 1e-9 && c.track == "v1").count();
        assert_eq!(at_zero, 1);
    }

    #[test]
    fn drops_land_on_the_chosen_track() {
        let (mut p, _, _) = placed();
        let v2 = apply(&mut p, &json!({"op": "add_track", "kind": "video"})).unwrap()[0].clone();
        let audio_before = p.tracks.iter().filter(|t| t.kind == "audio").count();
        // Overwrite on V2 leaves V1 and the first audio track alone below it.
        let made = apply(&mut p, &json!({"op": "insert_media", "media": "m1", "at": 5, "in": 0, "out": 3, "mode": "overwrite", "track": v2})).unwrap();
        assert_eq!(clip(&p, &made[0]).track, v2);
        assert!(p.clips.iter().any(|c| c.track == "v1" && c.at.abs() < 1e-9 && (c.len() - 30.0).abs() < 1e-6));
        // A drop below the last track makes new ones, picture and sound.
        let made = apply(&mut p, &json!({"op": "place_media", "media": "m1", "at": 2, "track": "new"})).unwrap();
        assert_eq!(made.len(), 2);
        let tv = p.track(&clip(&p, &made[0]).track).unwrap();
        assert!(tv.kind == "video" && tv.id != "v1" && tv.id != v2);
        assert_eq!(p.tracks.iter().filter(|t| t.kind == "audio").count(), audio_before + 1);
        // Dropped on an audio track, the sound goes there.
        let a_last = p.tracks.iter().filter(|t| t.kind == "audio").last().unwrap().id.clone();
        let made = apply(&mut p, &json!({"op": "place_media", "media": "m1", "at": 40, "track": a_last})).unwrap();
        assert_eq!(clip(&p, &made[1]).track, a_last);
        assert_eq!(clip(&p, &made[0]).track, "v1");
        // Graphics tracks take no media; removing a media takes its clips.
        let o = apply(&mut p, &json!({"op": "add_track", "kind": "overlay"})).unwrap()[0].clone();
        assert!(apply(&mut p, &json!({"op": "place_media", "media": "m1", "at": 0, "track": o})).is_err());
        apply(&mut p, &json!({"op": "remove_media", "media": "m1"})).unwrap();
        assert!(p.clips.is_empty() && p.media.is_empty());
    }

    #[test]
    fn transitions_sit_on_cuts_and_bring_the_sound() {
        let (mut p, v, _) = placed();
        apply(&mut p, &json!({"op": "razor", "t": 10})).unwrap();
        let made = apply(&mut p, &json!({"op": "add_transition", "clip": v, "kind": "wipe_left", "dur": 1})).unwrap();
        assert_eq!(made.len(), 2);
        assert!(p.transitions.iter().any(|x| x.kind == "crossfade"));
        assert!(apply(&mut p, &json!({"op": "add_transition", "clip": v, "kind": "nope"})).is_err());
        // Moving a clip off the cut drops its transitions.
        apply(&mut p, &json!({"op": "move_clip", "clip": v, "at": 40})).unwrap();
        assert!(p.transitions.is_empty());
    }

    #[test]
    fn keys_and_effects() {
        let (mut p, v, _) = placed();
        apply(&mut p, &json!({"op": "set_keys", "clip": v, "prop": "opacity", "keys": [[0, 0], [2, 1]]})).unwrap();
        assert!((clip(&p, &v).value_at("opacity", 1.0, 1.0) - 0.5).abs() < 1e-9);
        apply(&mut p, &json!({"op": "set_fx", "clip": v, "saturation": 0, "chroma": "#00ff00"})).unwrap();
        assert_eq!(clip(&p, &v).fx.saturation, 0.0);
        assert!(apply(&mut p, &json!({"op": "set_fx", "clip": v, "sparkle": 1})).is_err());
        // Splitting keeps the value on both sides of the cut.
        apply(&mut p, &json!({"op": "split_clip", "clip": v, "t": 1, "alone": true})).unwrap();
        let right = p.clips.iter().find(|c| c.track == "v1" && c.id != v).unwrap();
        assert!((right.value_at("opacity", 0.0, 1.0) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn locked_tracks_refuse_edits() {
        let (mut p, v, _) = placed();
        apply(&mut p, &json!({"op": "set_track", "track": "v1", "locked": true})).unwrap();
        assert!(apply(&mut p, &json!({"op": "move_clip", "clip": v, "at": 3})).is_err());
        let made = apply(&mut p, &json!({"op": "razor", "t": 5})).unwrap();
        assert_eq!(made.len(), 1, "only the unlocked sound is cut");
    }

    #[test]
    fn tracks_can_be_added_and_removed() {
        let mut p = proj();
        let made = apply(&mut p, &json!({"op": "add_track", "kind": "video"})).unwrap();
        assert_eq!(made[0], "v3");
        apply(&mut p, &json!({"op": "delete_track", "track": "v3"})).unwrap();
        assert!(p.track("v3").is_none());
        assert!(apply(&mut p, &json!({"op": "delete_track", "track": "c1"})).is_err());
    }
}
