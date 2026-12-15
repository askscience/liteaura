//! Render a project to a file with one ffmpeg run.
//!
//! - Each clip is its own input, opened at its in-point (`-ss`/`-t` before
//!   `-i`): ffmpeg seeks to the nearest keyframe and decodes only what plays,
//!   instead of decoding the whole file and trimming it in a filter.
//! - Pictures are laid over a solid canvas in track order with `overlay`,
//!   each shifted to its timeline position with `setpts`, so the graph has no
//!   per-frame expressions.
//! - Rounded corners use the same anti-aliased mask as the live bubble,
//!   written once as a grey image and merged with `alphamerge`.
//! - HTML graphics come pre-rendered with alpha ([`super::render`]);
//!   captions are an ASS file drawn by libass.
//! - Audio clips are trimmed, re-timed (`atempo`), faded, delayed and mixed
//!   without normalisation, so levels stay what the user set.

use super::project::Project;
use crate::encoder::{self, Backend, Purpose};
use crate::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Preset {
    /// `mp4`, `gif` or `webm`.
    pub format: String,
    /// Output size; 0 keeps the project's.
    pub width: u32,
    pub height: u32,
    /// `contain` (bars) or `cover` (crop): how the canvas fits another shape.
    pub fit: String,
    /// Lower is better (CRF/QP).
    pub quality: u32,
    /// Only `[from, to)` of the timeline.
    pub from: Option<f64>,
    pub to: Option<f64>,
}

impl Default for Preset {
    fn default() -> Self {
        Self {
            format: "mp4".into(),
            width: 0,
            height: 0,
            fit: "cover".into(),
            quality: 20,
            from: None,
            to: None,
        }
    }
}

impl Preset {
    pub fn named(name: &str) -> Self {
        // Landscape sizes keep the whole picture (bars where the shapes
        // differ: a recorded window is rarely 16:9, and cropping it would
        // cut its edges and the captions at the bottom). Vertical and square
        // fill the frame, as Shorts, Reels and posts expect.
        let fit = |w, h| Preset {
            width: w,
            height: h,
            fit: "contain".into(),
            ..Preset::default()
        };
        let fill = |w, h| Preset {
            width: w,
            height: h,
            ..Preset::default()
        };
        match name {
            "1080p" => fit(1920, 1080),
            "720p" => fit(1280, 720),
            "4k" => fit(3840, 2160),
            "vertical" => fill(1080, 1920),
            "square" => fill(1080, 1080),
            "gif" => Preset {
                format: "gif".into(),
                width: 480,
                height: 0,
                fit: "contain".into(),
                ..Preset::default()
            },
            _ => Preset::default(),
        }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Job {
    pub id: String,
    pub project: String,
    /// `rendering`, `encoding`, `done`, `failed`.
    pub state: String,
    pub progress: f32,
    pub output: Option<PathBuf>,
    pub error: Option<String>,
    /// What was left out (graphics without the renderer).
    pub warnings: Vec<String>,
    pub started: u64,
}

static JOBS: Mutex<Option<HashMap<String, Arc<Mutex<Job>>>>> = Mutex::new(None);

pub fn job(id: &str) -> Option<Job> {
    JOBS.lock()
        .ok()?
        .as_ref()?
        .get(id)
        .map(|j| j.lock().unwrap().clone())
}

pub use super::compose::{captions_ass, esc_filter_path};
use super::compose::{compose, even, Comp, Sources};

pub struct Graph {
    pub args: Vec<String>,
    pub duration: f64,
}

/// Build the ffmpeg command for `p`. `overlays` maps an overlay id to its
/// pre-rendered alpha video. The picture and the sound come from
/// [`compose`] (the same graph the preview renders); only the output
/// stage is the export's own.
pub fn build(
    p: &Project,
    preset: &Preset,
    overlays: &HashMap<String, PathBuf>,
    work: &Path,
    out: &Path,
    backend: &Backend,
) -> Result<Graph> {
    let src = Sources { overlays: overlays.clone(), ..Sources::default() };
    build_with(p, preset, &src, work, out, backend)
}

pub fn build_with(
    p: &Project,
    preset: &Preset,
    src: &Sources,
    work: &Path,
    out: &Path,
    backend: &Backend,
) -> Result<Graph> {
    let from = preset.from.unwrap_or(0.0).max(0.0);
    let to = preset.to.unwrap_or_else(|| p.duration()).min(p.duration());
    let gif = preset.format == "gif";
    let comp = compose(p, from, to, src, true, !gif);
    output(&comp, p, preset, work, out, backend)
}

/// The export's output stage over a composition.
fn output(
    comp: &Comp,
    p: &Project,
    preset: &Preset,
    work: &Path,
    out: &Path,
    backend: &Backend,
) -> Result<Graph> {
    let total = comp.duration;
    let (cw, ch) = (p.width, p.height);
    let mut a: Vec<String> = ["-hide_banner", "-loglevel", "error", "-nostats", "-y"]
        .map(String::from)
        .to_vec();
    if let Backend::Vaapi { device } = backend {
        if preset.format == "mp4" {
            a.extend(["-vaapi_device".into(), device.display().to_string()]);
        }
    }
    let (ow, oh) = match (preset.width, preset.height) {
        (0, 0) => (cw, ch),
        (w, 0) => (w & !1, even(w as f64 * ch as f64 / cw as f64)),
        (0, h) => (even(h as f64 * cw as f64 / ch as f64), h & !1),
        (w, h) => (w & !1, h & !1),
    };
    let fitf = if (ow, oh) == (cw, ch) {
        String::new()
    } else if preset.fit == "contain" {
        format!(",scale={ow}:{oh}:force_original_aspect_ratio=decrease,pad={ow}:{oh}:(ow-iw)/2:(oh-ih)/2:color={}", p.background.replace('#', "0x"))
    } else {
        format!(",scale={ow}:{oh}:force_original_aspect_ratio=increase,crop={ow}:{oh}")
    };
    let gif = preset.format == "gif";
    let mut comp = comp.clone();
    let vmain = comp.vout.clone().unwrap_or_else(|| "vmain".into());
    let mut f = String::new();
    if gif {
        let _ = write!(f, ";[{vmain}]fps=12{fitf},split[g1][g2];[g1]palettegen=stats_mode=diff[pal];[g2][pal]paletteuse=dither=bayer:bayer_scale=4[vout]");
    } else {
        let hw = if matches!(backend, Backend::Vaapi { .. }) && preset.format == "mp4" {
            ",format=nv12,hwupload"
        } else {
            ""
        };
        let _ = write!(f, ";[{vmain}]null{fitf}{hw}[vout]");
    }
    comp.script.push_str(&f);
    let script = comp.materialize(work)?;
    a.extend(comp.input_args(work));
    a.extend([
        "-filter_complex_script".into(),
        script.display().to_string(),
        "-map".into(),
        "[vout]".into(),
    ]);
    if gif {
        a.extend(["-loop".into(), "0".into()]);
    } else {
        a.extend(["-map".into(), format!("[{}]", comp.aout.clone().unwrap_or_else(|| "amain".into()))]);
        match backend {
            Backend::Vaapi { .. } if preset.format == "mp4" => {
                a.extend(["-c:v", "h264_vaapi", "-rc_mode", "CQP"].map(String::from));
                a.extend(["-qp".into(), preset.quality.clamp(10, 40).to_string()]);
            }
            _ if preset.format == "webm" => {
                a.extend(
                    [
                        "-c:v",
                        "libvpx-vp9",
                        "-row-mt",
                        "1",
                        "-deadline",
                        "good",
                        "-cpu-used",
                        "4",
                        "-b:v",
                        "0",
                    ]
                    .map(String::from),
                );
                a.extend([
                    "-crf".into(),
                    (preset.quality + 12).clamp(15, 50).to_string(),
                ]);
            }
            _ => {
                a.extend(
                    [
                        "-c:v", "libx264", "-preset", "veryfast", "-pix_fmt", "yuv420p",
                    ]
                    .map(String::from),
                );
                a.extend(["-crf".into(), preset.quality.clamp(10, 40).to_string()]);
            }
        }
        if preset.format == "webm" {
            a.extend(["-c:a", "libopus", "-b:a", "160k"].map(String::from));
        } else {
            a.extend(["-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"].map(String::from));
        }
        a.extend(["-r".into(), p.fps.to_string()]);
    }
    a.extend([
        "-t".into(),
        format!("{total:.3}"),
        out.display().to_string(),
    ]);
    Ok(Graph {
        args: a,
        duration: total,
    })
}

/// Start an export in the background; returns the job id at once.
pub fn start(home: PathBuf, p: Project, preset: Preset) -> String {
    let id = uuid::Uuid::new_v4().to_string();
    let job = Arc::new(Mutex::new(Job {
        id: id.clone(),
        project: p.id.clone(),
        state: "rendering".into(),
        started: super::project::now_ms(),
        ..Job::default()
    }));
    JOBS.lock()
        .unwrap()
        .get_or_insert_with(HashMap::new)
        .insert(id.clone(), job.clone());
    std::thread::Builder::new()
        .name("capture-export".into())
        .spawn(move || {
            let r = run(&home, &p, &preset, &job);
            let mut j = job.lock().unwrap();
            match r {
                Ok(out) => {
                    j.state = "done".into();
                    j.progress = 1.0;
                    j.output = Some(out);
                }
                Err(e) => {
                    j.state = "failed".into();
                    j.error = Some(e.to_string());
                }
            }
        })
        .ok();
    id
}

fn run(home: &Path, p: &Project, preset: &Preset, job: &Arc<Mutex<Job>>) -> Result<PathBuf> {
    let work =
        std::env::temp_dir().join(format!("liteaura-capture-export-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&work)?;
    let r = (|| {
        // HTML graphics first.
        let mut overlays = HashMap::new();
        let mut shown: Vec<_> = p.overlays.iter().filter(|o| !o.ghost).collect();
        if !shown.is_empty() && super::render::renderer().is_none() {
            job.lock().unwrap().warnings.push(format!(
                "{} graphics left out: the renderer (liteaura-capture-render) is not installed",
                shown.len()
            ));
            shown.clear();
        }
        // Graphics usually take most of an export (a 3D scene renders in
        // software): their frames move the first 60 %, weighted by length.
        let weight: f64 = shown.iter().map(|o| o.dur.max(0.04)).sum();
        let mut before = 0.0;
        for o in &shown {
            let share = o.dur.max(0.04) / weight;
            let file = super::render::render_overlay(p, o, &work, &mut |f| {
                job.lock().unwrap().progress = (0.6 * (before + share * f as f64)) as f32;
            })?;
            before += share;
            overlays.insert(o.id.clone(), file);
        }
        let base = if overlays.is_empty() { 0.0 } else { 0.6 };
        job.lock().unwrap().state = "encoding".into();
        let dir = crate::library::capture_dir(home).join("Exports");
        std::fs::create_dir_all(&dir)?;
        let ext = match preset.format.as_str() {
            "gif" => "gif",
            "webm" => "webm",
            _ => "mp4",
        };
        let name: String = p
            .title
            .chars()
            .map(|c| if c == '/' || c.is_control() { '-' } else { c })
            .collect();
        let out = unique(&dir.join(format!("{} {}.{ext}", name.trim(), stamp())));
        let backend = encoder::choose(crate::session::va_nodes(), Purpose::Record);
        let g = build(p, preset, &overlays, &work, &out, &backend)?;
        let mut child = std::process::Command::new("ffmpeg")
            .args(["-progress", "pipe:1"])
            .args(&g.args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()?;
        let err = child.stderr.take();
        let err_text = Arc::new(Mutex::new(String::new()));
        let et = err_text.clone();
        let errt = std::thread::spawn(move || {
            use std::io::Read;
            if let Some(mut e) = err {
                let mut s = String::new();
                let _ = e.read_to_string(&mut s);
                *et.lock().unwrap() = s;
            }
        });
        if let Some(out) = child.stdout.take() {
            use std::io::BufRead;
            for line in std::io::BufReader::new(out).lines().map_while(|l| l.ok()) {
                if let Some(v) = line.strip_prefix("out_time_us=") {
                    if let Ok(us) = v.trim().parse::<f64>() {
                        let frac = (us / 1e6 / g.duration).clamp(0.0, 1.0) as f32;
                        job.lock().unwrap().progress = base + (1.0 - base) * frac * 0.99;
                    }
                }
            }
        }
        let st = child.wait()?;
        let _ = errt.join();
        if !st.success() {
            let _ = std::fs::remove_file(&out);
            let e = err_text.lock().unwrap().trim().to_string();
            return Err(if e.is_empty() {
                "the export failed".into()
            } else {
                e.into()
            });
        }
        Ok(out)
    })();
    let _ = std::fs::remove_dir_all(&work);
    r
}

fn stamp() -> String {
    let t = (super::project::now_ms() / 1000) as libc::time_t;
    // SAFETY: localtime_r fills `tm`.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        tm
    };
    format!(
        "{:04}-{:02}-{:02} {:02}.{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min
    )
}

fn unique(p: &Path) -> PathBuf {
    if !p.exists() {
        return p.to_path_buf();
    }
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let ext = p
        .extension()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    (2..)
        .map(|i| p.with_file_name(format!("{stem} ({i}).{ext}")))
        .find(|c| !c.exists())
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::project::{apply, Media};
    use serde_json::json;

    fn proj() -> Project {
        let mut p = Project::default();
        p.media.push(Media {
            id: "m1".into(),
            path: "/v/a.mp4".into(),
            info: crate::editor::media::Info {
                kind: "video".into(),
                duration: 20.0,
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

    #[test]
    fn clips_seek_at_the_input_and_mix_audio() {
        let mut p = proj();
        apply(&mut p, &json!({"op": "add_clip", "media": "m1", "track": "v1", "at": 2, "in": 5, "out": 9, "speed": 2})).unwrap();
        apply(
            &mut p,
            &json!({"op": "add_clip", "media": "m1", "track": "a1", "at": 0, "in": 0, "out": 3}),
        )
        .unwrap();
        let dir = std::env::temp_dir();
        let g = build(
            &p,
            &Preset::default(),
            &HashMap::new(),
            &dir,
            Path::new("/o.mp4"),
            &Backend::X264 { preset: "x".into() },
        )
        .unwrap();
        let a = g.args.join(" ");
        assert!(a.contains("-ss 5.000 -t 4.000 -i /v/a.mp4"));
        assert!((g.duration - 4.0).abs() < 1e-9);
        let graph = std::fs::read_to_string(dir.join("graph.txt")).unwrap();
        assert!(graph.contains("setpts=PTS/2.000000"));
        assert!(graph.contains("setpts=PTS+2.000/TB"));
        assert!(graph.contains("amix=inputs=2:normalize=0"));
        assert!(graph.contains("atempo=2.000000"));
    }

    #[test]
    fn atempo_chains_for_slow_motion() {
        use crate::editor::compose::atempo;
        assert_eq!(atempo(0.25), "atempo=0.5,atempo=0.500000");
        assert_eq!(atempo(1.0), "");
    }

    #[test]
    fn ass_times() {
        assert_eq!(crate::editor::compose::ass_time(3661.25), "1:01:01.25");
    }
}
