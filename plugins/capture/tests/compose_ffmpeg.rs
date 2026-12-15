//! Every composition feature through a real ffmpeg: the graphs must run and
//! give exactly the frames and samples the window asks for. Media are made
//! with lavfi, so nothing outside the test is needed but ffmpeg itself.

use serde_json::{json, Value};
use shiny_capture_plugin::editor::compose::{compose, Sources};
use shiny_capture_plugin::editor::export::{self, Preset};
use shiny_capture_plugin::editor::media;
use shiny_capture_plugin::editor::project::{apply_all, Project};
use shiny_capture_plugin::encoder::Backend;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

fn have_ffmpeg() -> bool {
    Command::new("ffmpeg").arg("-version").output().is_ok_and(|o| o.status.success())
}

/// Test media, made once: a 12 s 640×360 video with a 1 kHz tone, a green
/// screen video, and a picture.
fn media_dir() -> &'static PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let d = std::env::temp_dir().join(format!("capture-compose-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let run = |args: &[&str]| {
            let st = Command::new("ffmpeg").args(["-hide_banner", "-loglevel", "error", "-y"]).args(args).status().unwrap();
            assert!(st.success(), "{args:?}");
        };
        run(&["-f", "lavfi", "-i", "testsrc2=s=640x360:r=30:d=12", "-f", "lavfi", "-i", "sine=f=1000:d=12", "-c:v", "libx264", "-preset", "ultrafast", "-g", "15", "-c:a", "aac", "-shortest", d.join("a.mp4").to_str().unwrap()]);
        run(&["-f", "lavfi", "-i", "color=c=0x00ff00:s=320x240:r=30:d=6,drawbox=x=100:y=60:w=120:h=120:c=red:t=fill", "-c:v", "libx264", "-preset", "ultrafast", d.join("green.mp4").to_str().unwrap()]);
        run(&["-f", "lavfi", "-i", "testsrc=s=800x600:d=1", "-frames:v", "1", d.join("pic.png").to_str().unwrap()]);
        d
    })
}

fn project() -> Project {
    let d = media_dir();
    let mut p = Project { width: 640, height: 360, fps: 30, ..Project::default() };
    for (id, f) in [("m1", "a.mp4"), ("m2", "green.mp4"), ("m3", "pic.png")] {
        let path = d.join(f);
        let info = media::probe(&path).unwrap();
        let mid = p.add_media(&path, info, vec![]);
        // Stable ids for the ops below.
        p.media.iter_mut().find(|m| m.id == mid).unwrap().id = id.into();
    }
    p
}

fn ops(p: &mut Project, list: Value) -> Vec<String> {
    apply_all(p, list.as_array().unwrap()).unwrap()
}

fn probe_frames(path: &Path) -> (u64, f64) {
    let o = Command::new("ffprobe")
        .args(["-v", "error", "-count_frames", "-select_streams", "v:0", "-show_entries", "stream=nb_read_frames", "-show_entries", "format=duration", "-of", "default=nw=1:nk=1"])
        .arg(path)
        .output()
        .unwrap();
    let s = String::from_utf8_lossy(&o.stdout);
    let mut it = s.split_whitespace();
    let frames = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
    let dur = it.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    (frames, dur)
}

/// Render `[from, to)` through compose as a video file; the frame count.
fn render(p: &Project, from: f64, to: f64, name: &str) -> u64 {
    let work = media_dir().join(format!("w-{name}"));
    let c = compose(p, from, to, &Sources::default(), true, true);
    let script = c.materialize(&work).unwrap();
    let out = work.join("out.mkv");
    let o = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(c.input_args(&work))
        .arg("-filter_complex_script")
        .arg(&script)
        .args(["-map", &format!("[{}]", c.vout.clone().unwrap()), "-map", &format!("[{}]", c.aout.clone().unwrap())])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-c:a", "pcm_s16le"])
        .arg(&out)
        .output()
        .unwrap();
    assert!(o.status.success(), "{name}: {}\n{}", String::from_utf8_lossy(&o.stderr), std::fs::read_to_string(&script).unwrap());
    let (frames, _) = probe_frames(&out);
    let want = ((to - from) * p.fps as f64).round() as u64;
    assert!(frames.abs_diff(want) <= 1, "{name}: {frames} frames, want {want}");
    frames
}

#[test]
fn every_feature_renders_the_right_number_of_frames() {
    if !have_ffmpeg() {
        eprintln!("ffmpeg missing: skipped");
        return;
    }
    let mut p = project();
    let placed = ops(&mut p, json!([{"op": "place_media", "media": "m1", "at": 0}]));
    let v = placed[0].clone();
    // Cuts, a transition with its crossfade, a reversed piece, a freeze.
    ops(&mut p, json!([
        {"op": "razor", "t": 4},
        {"op": "add_transition", "clip": v, "kind": "wipe_left", "dur": 1},
    ]));
    let right = p.clips.iter().find(|c| c.track == "v1" && (c.at - 4.0).abs() < 1e-9).unwrap().id.clone();
    ops(&mut p, json!([
        {"op": "razor", "t": 8},
        {"op": "set_clip", "clip": right, "reverse": true},
        {"op": "freeze_frame", "clip": right, "t": 6, "dur": 1},
    ]));
    // Effects and keys on the picture, a picture-in-picture with a key and
    // rounded corners, an image with a Ken Burns move, captions.
    ops(&mut p, json!([
        {"op": "set_fx", "clip": v, "brightness": 0.1, "contrast": 1.2, "saturation": 0.5, "gamma": 1.1, "temperature": 4000, "blur": 1, "sharpen": 1, "vignette": 0.5, "crop_l": 0.1, "flip_h": true, "rotate": 5},
        {"op": "set_keys", "clip": v, "prop": "opacity", "keys": [[0, 0.2], [2, 1]]},
        // A Ken Burns move with colour on a clip that ends in a transition
        // (the keyed scale changes the frame size: it must come last).
        {"op": "set_keys", "clip": v, "prop": "scale", "keys": [[0, 1], [4, 1.2]]},
        {"op": "set_keys", "clip": v, "prop": "volume", "keys": [[0, 0], [1, 1]]},
        {"op": "add_clip", "media": "m2", "track": "v2", "at": 1, "in": 0, "out": 5, "rect": {"x": 0.6, "y": 0.5, "w": 0.35, "h": 0.4}, "radius": 1, "volume": 0},
        {"op": "add_clip", "media": "m3", "track": "v2", "at": 7, "out": 3},
        {"op": "add_caption", "at": 0.5, "dur": 3, "text": "Hello"},
        {"op": "add_track", "kind": "audio"},
    ]));
    let pip = p.clips.iter().find(|c| c.media == "m2").unwrap().id.clone();
    let pic = p.clips.iter().find(|c| c.media == "m3").unwrap().id.clone();
    ops(&mut p, json!([
        {"op": "set_fx", "clip": pip, "chroma": "#00ff00"},
        {"op": "set_keys", "clip": pip, "prop": "x", "keys": [[0, 0.6], [4, 0.1]]},
        {"op": "set_keys", "clip": pip, "prop": "rotate", "keys": [[0, 0], [4, 90]]},
        {"op": "set_keys", "clip": pic, "prop": "scale", "keys": [[0, 1], [3, 1.4]]},
    ]));
    assert!(!p.transitions.is_empty());
    let total = p.duration();
    assert!((total - 13.0).abs() < 1e-6, "{total}");
    // Chunks the preview would ask for, including one that starts inside
    // the transition, and the whole thing.
    for (a, b) in [(0.0, 2.0), (2.0, 4.0), (4.0, 6.0), (3.6, 4.2), (6.0, 8.0), (8.0, 10.0), (10.0, 13.0)] {
        render(&p, a, b, &format!("c{a}"));
    }
    render(&p, 0.0, total, "all");
}

#[test]
fn the_export_stage_runs_on_a_composition() {
    if !have_ffmpeg() {
        return;
    }
    let mut p = project();
    ops(&mut p, json!([{"op": "place_media", "media": "m1", "at": 0}, {"op": "add_caption", "at": 0, "dur": 1, "text": "x"}]));
    let work = media_dir().join("w-export");
    std::fs::create_dir_all(&work).unwrap();
    let out = work.join("e.mp4");
    let preset = Preset { width: 320, height: 0, fit: "contain".into(), from: Some(2.0), to: Some(4.0), ..Preset::default() };
    let g = export::build(&p, &preset, &Default::default(), &work, &out, &Backend::X264 { preset: "ultrafast".into() }).unwrap();
    let o = Command::new("ffmpeg").args(&g.args).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let (frames, _) = probe_frames(&out);
    assert!(frames.abs_diff(60) <= 1, "{frames}");
}
