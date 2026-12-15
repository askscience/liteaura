//! The preview engine end to end: pieces rendered by the workers from the
//! export's graph, the cache keys an edit changes, proxies, a denoised copy
//! and an exact frame. Media are made with lavfi; the caches live in a
//! temporary XDG_CACHE_HOME.

use serde_json::json;
use shiny_capture_plugin::editor::media;
use shiny_capture_plugin::editor::preview::{self, Codec, Plan};
use shiny_capture_plugin::editor::project::{apply_all, Project};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

fn have_ffmpeg() -> bool {
    Command::new("ffmpeg").arg("-version").output().is_ok_and(|o| o.status.success())
}

fn setup() -> PathBuf {
    let d = std::env::temp_dir().join(format!("capture-preview-test-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    // SAFETY: set once, before any thread of this test binary reads it.
    unsafe { std::env::set_var("XDG_CACHE_HOME", d.join("cache")) };
    let st = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "lavfi", "-i", "testsrc2=s=1280x720:r=30:d=7"])
        .args(["-f", "lavfi", "-i", "anoisesrc=d=7:a=0.05,volume=1[n];sine=f=440:d=7[s];[n][s]amix=inputs=2"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-g", "60", "-c:a", "aac", "-shortest"])
        .arg(d.join("v.mp4"))
        .status()
        .unwrap();
    assert!(st.success());
    d
}

fn project(d: &Path) -> Project {
    let mut p = Project { id: "pv".into(), width: 1280, height: 720, fps: 30, ..Project::default() };
    let path = d.join("v.mp4");
    let info = media::probe(&path).unwrap();
    let mid = p.add_media(&path, info, vec![]);
    p.media.iter_mut().find(|m| m.id == mid).unwrap().id = "m1".into();
    apply_all(&mut p, json!([{"op": "place_media", "media": "m1", "at": 0}]).as_array().unwrap()).unwrap();
    p
}

/// Ask for the plan until every piece is ready and nothing is being
/// prepared.
fn settle(p: &Project, w: u32) -> Plan {
    let t0 = Instant::now();
    loop {
        let plan = preview::plan(p, 0.0, w, 600.0, Codec::H264, true);
        assert!(plan.error.is_none(), "{:?}", plan.error);
        let done = plan.preparing == 0
            && plan.video.iter().chain(&plan.audio).all(|x| x.state == "ready");
        if done {
            return plan;
        }
        assert!(t0.elapsed() < Duration::from_secs(120), "preview did not settle: {plan:?}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn probe(path: &Path, what: &str) -> String {
    let o = Command::new("ffprobe")
        .args(["-v", "error", "-count_frames", "-show_entries", what, "-of", "default=nw=1:nk=1"])
        .arg(path)
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

#[test]
fn the_preview_renders_pieces_proxies_and_frames() {
    if !have_ffmpeg() {
        eprintln!("ffmpeg missing: skipped");
        return;
    }
    let d = setup();
    let mut p = project(&d);
    let cache = d.join("cache/liteaura/capture");

    // 7 s: four pieces of picture, one of sound, at the preview's size.
    let first = settle(&p, 640);
    assert_eq!((first.width, first.height), (640, 360));
    assert_eq!(first.video.len(), 4);
    assert_eq!(first.audio.len(), 1);
    // The 1280×720 source got a proxy, and the pieces made before it was
    // ready were made again from it (their keys changed).
    let proxy = preview::proxy_path(&d.join("v.mp4")).unwrap();
    assert!(proxy.is_file());
    assert_eq!(probe(&proxy, "stream=width"), "960");

    for (i, v) in first.video.iter().enumerate() {
        let f = preview::piece_file(&v.key, "mp4").expect("piece on disk");
        let bytes = std::fs::read(&f).unwrap();
        assert!(bytes.windows(4).any(|w| w == b"moof"), "fragmented MP4");
        assert_eq!(probe(&f, "stream=width"), "640");
        let frames: u64 = probe(&f, "stream=nb_read_frames").parse().unwrap();
        let want = if i < 3 { 60 } else { 30 };
        assert!(frames.abs_diff(want) <= 1, "piece {i}: {frames} frames");
    }
    let wav = preview::piece_file(&first.audio[0].key, "wav").unwrap();
    let dur: f64 = probe(&wav, "format=duration").parse().unwrap();
    assert!((dur - 7.0).abs() < 0.03, "{dur}");

    // A volume change leaves every picture piece alone.
    let v = p.clips.iter().find(|c| c.track == "v1").unwrap().id.clone();
    let a = p.clips.iter().find(|c| c.link == p.clips.iter().find(|c| c.id == v).unwrap().link && c.id != v).unwrap().id.clone();
    apply_all(&mut p, json!([{"op": "set_clip", "clip": a, "volume": 0.5}]).as_array().unwrap()).unwrap();
    let plan = preview::plan(&p, 0.0, 640, 600.0, Codec::H264, false);
    assert_eq!(
        plan.video.iter().map(|x| &x.key).collect::<Vec<_>>(),
        first.video.iter().map(|x| &x.key).collect::<Vec<_>>()
    );
    assert_ne!(plan.audio[0].key, first.audio[0].key);

    // A colour change from 4.5 s on touches only the pieces after the cut.
    apply_all(&mut p, json!([{"op": "razor", "t": 4.5}]).as_array().unwrap()).unwrap();
    let right = p.clips.iter().find(|c| c.track == "v1" && c.at > 4.0).unwrap().id.clone();
    apply_all(&mut p, json!([{"op": "set_fx", "clip": right, "saturation": 0.0}]).as_array().unwrap()).unwrap();
    let plan = preview::plan(&p, 0.0, 640, 600.0, Codec::H264, false);
    assert_eq!(plan.video[0].key, first.video[0].key);
    assert_eq!(plan.video[1].key, first.video[1].key);
    assert_ne!(plan.video[2].key, first.video[2].key);
    assert_ne!(plan.video[3].key, first.video[3].key);

    // Denoise: pending until its copy is made, then part of the sound.
    apply_all(&mut p, json!([{"op": "set_fx", "clip": a, "denoise": 0.5}]).as_array().unwrap()).unwrap();
    let plan = preview::plan(&p, 0.0, 640, 600.0, Codec::H264, false);
    assert_eq!(plan.pending.len(), 1);
    assert!(plan.audio[0].partial);
    let settled = settle(&p, 640);
    assert!(settled.pending.is_empty());
    assert!(preview::denoise_path(&d.join("v.mp4"), 0, 0.5).unwrap().is_file());

    // An exact frame, draft and full.
    let jpg = preview::frame(&p, 5.0, 640, false).unwrap();
    assert_eq!(&jpg[..2], &[0xff, 0xd8]);
    let full = preview::frame(&p, 5.0, 1280, true).unwrap();
    assert_eq!(&full[..2], &[0xff, 0xd8]);
    assert!(cache.join("frames").read_dir().unwrap().count() >= 2);

    // The export takes the same prepared copies.
    let (src, warnings) = preview::prepare_for_export(&p, &mut |_| {}).unwrap();
    assert!(warnings.is_empty());
    assert_eq!(src.audio.len(), 1);
    assert!(src.video.is_empty(), "the export reads originals, not proxies");

    // The VP9 variant for pages without H.264: WebM with the same frames.
    let vp9 = loop {
        let plan = preview::plan(&p, 0.0, 640, 600.0, Codec::Vp9, true);
        if plan.video.iter().all(|x| x.state == "ready") {
            break plan;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let f = preview::piece_file(&vp9.video[0].key, "webm").unwrap();
    assert_eq!(probe(&f, "stream=codec_name"), "vp9");
    let frames: u64 = probe(&f, "stream=nb_read_frames").parse().unwrap();
    assert!(frames.abs_diff(60) <= 1, "{frames}");

    // The sweep keeps the cache under its cap.
    preview::sweep(1);
    assert_eq!(cache.join("preview").read_dir().unwrap().count(), 0);
}
