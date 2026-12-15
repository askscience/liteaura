//! Measure what a server-rendered editor preview would cost, through the
//! export's own graph (`editor::export::build`).
//!
//! ```sh
//! cargo run --release -p shiny-capture-plugin --example preview_bench -- \
//!     --screen a.mp4 --cam b.mp4 --tall c.mp4 [--device /dev/dri/renderD128] [--runs 3]
//! ```
//!
//! `--screen`: a 1080p landscape video (the main clip); `--cam`: any video
//! (the bubble); `--tall`: a 4K vertical video. Each must last 14 s or more.

use shiny_capture_plugin::editor::export::{self, Preset};
use shiny_capture_plugin::editor::media;
use shiny_capture_plugin::editor::project::{Caption, Clip, Media, Project, Rect01};
use shiny_capture_plugin::encoder::Backend;
use shiny_capture_plugin::stats::cpu_time;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

fn arg(k: &str) -> Option<String> {
    let a: Vec<String> = std::env::args().collect();
    a.iter().position(|x| x == k).and_then(|i| a.get(i + 1).cloned())
}

fn media(id: &str, path: &Path) -> Media {
    Media {
        id: id.into(),
        path: path.to_path_buf(),
        label: id.into(),
        info: media::probe(path).expect("probe"),
        tracks: vec![],
    }
}

fn clip(id: &str, track: &str, media: &str, src_in: f64, out: f64) -> Clip {
    Clip {
        id: id.into(),
        track: track.into(),
        media: media.into(),
        at: 0.0,
        src_in,
        out,
        ..Clip::default()
    }
}

struct Scenario {
    name: &'static str,
    project: Project,
}

fn scenarios(screen: &Path, cam: &Path, tall: &Path) -> Vec<Scenario> {
    let mut out = Vec::new();

    let mut p = Project::default();
    p.media.push(media("screen", screen));
    p.clips.push(clip("c1", "v1", "screen", 0.0, 14.0));
    out.push(Scenario { name: "single 1080p clip", project: p });

    let mut p = Project { width: 2160, height: 3840, ..Project::default() };
    p.media.push(media("tall", tall));
    p.clips.push(clip("c1", "v1", "tall", 0.0, 14.0));
    out.push(Scenario { name: "single 4K vertical clip", project: p });

    let mut p = Project::default();
    p.media.push(media("screen", screen));
    p.media.push(media("cam", cam));
    p.clips.push(clip("c1", "v1", "screen", 0.0, 14.0));
    let mut b = clip("c2", "v2", "cam", 0.0, 14.0);
    b.rect = Rect01 { x: 0.76, y: 0.68, w: 0.2, h: 0.3 };
    b.radius = 1.0;
    p.clips.push(b);
    for i in 0..7 {
        p.captions.push(Caption { id: format!("k{i}"), at: i as f64 * 2.0, dur: 2.0, text: format!("Caption number {i}, two lines\nof text") });
    }
    out.push(Scenario { name: "screen + round bubble + captions", project: p });

    let mut p = Project::default();
    p.media.push(media("screen", screen));
    let mut c = clip("c1", "v1", "screen", 0.0, 28.0);
    c.speed = 2.0;
    c.fade_in = 1.0;
    c.fade_out = 1.0;
    p.clips.push(c);
    out.push(Scenario { name: "speed 2x + fades", project: p });
    out
}

/// One ffmpeg run of the export graph for `[from, to)`; wall time and the
/// children's CPU time.
fn render(p: &Project, preset: &Preset, backend: &Backend, work: &Path, out: &Path) -> (Duration, Duration) {
    let g = export::build(p, preset, &HashMap::new(), work, out, backend).expect("graph");
    let cpu0 = cpu_time(true);
    let t0 = Instant::now();
    let st = Command::new("ffmpeg").args(&g.args).status().expect("ffmpeg");
    let wall = t0.elapsed();
    assert!(st.success(), "ffmpeg failed: {:?}", g.args);
    (wall, cpu_time(true) - cpu0)
}

fn median(mut v: Vec<(Duration, Duration)>) -> (Duration, Duration) {
    v.sort_by_key(|x| x.0);
    v[v.len() / 2]
}

/// The canvas itself at preview size: every rect is a fraction of it.
fn scaled(p: &Project, w: u32) -> Project {
    let h = ((p.height as f64 * w as f64 / p.width as f64).round() as u32) & !1;
    Project { width: w, height: h, ..p.clone() }
}

fn with_proxies(p: &Project, proxies: &HashMap<PathBuf, PathBuf>) -> Project {
    let mut q = p.clone();
    for m in &mut q.media {
        if let Some(px) = proxies.get(&m.path) {
            m.path = px.clone();
        }
    }
    q
}

/// A 960-pixel proxy: CPU decode and scale, VA-API encode, a keyframe every
/// 10 frames, every audio stream copied.
fn make_proxy(src: &Path, dst: &Path, device: &str) -> Duration {
    let info = media::probe(src).unwrap();
    let (w, h) = if info.width >= info.height {
        (((960.0 * info.width as f64 / info.width.max(1) as f64) as u32), ((960.0 * info.height as f64 / info.width as f64) as u32 & !1))
    } else {
        (((960.0 * info.width as f64 / info.height as f64) as u32 & !1), 960)
    };
    // Decoding on the GPU is slower here: the frames come back for the scaler
    // (the free iHD driver has no VPP scaling for these profiles).
    let t0 = Instant::now();
    let st = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-vaapi_device", device, "-i"])
        .arg(src)
        .args(["-map", "0:v:0", "-map", "0:a?", "-vf", &format!("scale={w}:{h},format=nv12,hwupload"), "-c:v", "h264_vaapi", "-rc_mode", "CQP", "-qp", "24", "-g", "10", "-c:a", "copy"])
        .arg(dst)
        .status()
        .unwrap();
    assert!(st.success(), "proxy failed for {}", src.display());
    t0.elapsed()
}

fn ms(d: Duration) -> String {
    format!("{:>6.0}", d.as_secs_f64() * 1000.0)
}

fn main() {
    let screen = PathBuf::from(arg("--screen").expect("--screen"));
    let cam = PathBuf::from(arg("--cam").expect("--cam"));
    let tall = PathBuf::from(arg("--tall").expect("--tall"));
    let device = arg("--device").unwrap_or_else(|| "/dev/dri/renderD128".into());
    let runs: usize = arg("--runs").and_then(|v| v.parse().ok()).unwrap_or(3);
    let work = std::env::temp_dir().join(format!("capture-preview-bench-{}", std::process::id()));
    std::fs::create_dir_all(&work).unwrap();
    let vaapi = Backend::Vaapi { device: device.clone().into() };
    let x264 = Backend::X264 { preset: "veryfast".into() };

    println!("proxies (960 px long side, VA-API, keyframe every 10 frames):");
    let mut proxies = HashMap::new();
    for (i, src) in [&screen, &cam, &tall].into_iter().enumerate() {
        let dst = work.join(format!("proxy{i}.mp4"));
        let d = make_proxy(src, &dst, &device);
        let dur = media::probe(src).unwrap().duration;
        println!("  {:<40} {} ms for {:.1} s of video ({:.1}x real time)", src.file_name().unwrap().to_string_lossy(), ms(d), dur, dur / d.as_secs_f64());
        proxies.insert(src.clone(), dst);
    }

    let chunk = 2.0;
    let from = 6.0;
    println!("\nchunk of {chunk} s at {from} s, median of {runs} runs: wall ms / CPU ms (all cores)");
    println!("  {:<34} {:>15} {:>15} {:>15} {:>15} {:>15} {:>15}", "", "today+x264", "today+vaapi", "540 canvas", "540+proxy", "0.1s chunk", "1 frame");
    for s in scenarios(&screen, &cam, &tall) {
        let portrait = s.project.height > s.project.width;
        let preview_w = if portrait { 540 } else { 960 };
        let preset = Preset {
            width: preview_w,
            height: 0,
            fit: "contain".into(),
            quality: 26,
            from: Some(from),
            to: Some(from + chunk),
            ..Preset::default()
        };
        let small = scaled(&s.project, preview_w);
        let proxied = with_proxies(&small, &proxies);
        let out = work.join("chunk.mp4");
        let mut cells = Vec::new();
        let variants: [(&Project, &Backend, f64); 6] = [
            (&s.project, &x264, chunk),
            (&s.project, &vaapi, chunk),
            (&small, &vaapi, chunk),
            (&proxied, &vaapi, chunk),
            (&proxied, &vaapi, 0.1),
            (&proxied, &vaapi, 1.0 / 30.0),
        ];
        for (p, backend, len) in variants {
            let pr = Preset { to: Some(from + len), ..preset.clone() };
            let r = median((0..runs).map(|_| render(p, &pr, backend, &work, &out)).collect());
            cells.push(format!("{} /{}", ms(r.0), ms(r.1)));
        }
        println!("  {:<34} {}", s.name, cells.iter().map(|c| format!("{c:>15}")).collect::<String>());
    }

    // Passthrough: the bytes of a chunk cut out with no decode at all.
    let t0 = Instant::now();
    let st = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-ss", &from.to_string(), "-t", &chunk.to_string(), "-i"])
        .arg(&proxies[&screen])
        .args(["-c", "copy", "-movflags", "+frag_keyframe+empty_moov"])
        .arg(work.join("copy.mp4"))
        .status()
        .unwrap();
    assert!(st.success());
    println!("\npassthrough (stream copy of a proxy chunk): {} ms", ms(t0.elapsed()));
    let _ = std::fs::remove_dir_all(&work);
}
