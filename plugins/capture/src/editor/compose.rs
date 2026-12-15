//! The one place that turns a project into an ffmpeg filter graph. The
//! export, the preview's chunks, its sound and its single frames all come
//! from [`compose`], so what the editor shows is what the export writes:
//! the preview only differs in canvas size and in reading proxies.
//!
//! A composition covers `[from, to)` of the timeline. Clips are opened at
//! their in-point (`-ss`/`-t` before `-i`), so a two-second chunk decodes
//! two seconds. Everything is resolution-independent (rects, blur, keys are
//! fractions of the canvas), so a smaller canvas draws the same picture.
//!
//! Files the graph needs (rounded-corner masks, captions, opacity commands)
//! are described, not written: [`Comp::fingerprint`] hashes the whole
//! description for the preview cache, [`Comp::materialize`] writes them.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use super::project::{interp, xfade_name, Clip, Overlay, Project, Transition};
use crate::Result;

/// Where each piece of media is read from. Empty maps read the originals.
#[derive(Default, Clone)]
pub struct Sources {
    /// Picture of a media (a proxy, a stabilized copy), by media id.
    pub video: HashMap<String, PathBuf>,
    /// Sound of (media id, audio stream): a file and the stream in it (a
    /// denoised copy).
    pub audio: HashMap<(String, u32), (PathBuf, u32)>,
    /// Rendered HTML graphics (alpha video), by overlay id. Graphics not in
    /// the map are left out.
    pub overlays: HashMap<String, PathBuf>,
}

/// A file the graph reads from the work directory.
#[derive(Clone, Debug, PartialEq)]
pub enum FileSpec {
    /// An 8-bit PGM rounded-rectangle mask.
    Mask { w: u32, h: u32, radius: f64 },
    Text(String),
}

#[derive(Clone, Debug)]
pub struct Comp {
    /// `(pre-input args, file)` in input order.
    pub inputs: Vec<(Vec<String>, PathBuf)>,
    /// The filter graph; `@WORK@` stands for the work directory.
    pub script: String,
    pub files: Vec<(String, FileSpec)>,
    pub duration: f64,
    /// Output labels.
    pub vout: Option<String>,
    pub aout: Option<String>,
}

pub const WORK: &str = "@WORK@";

/// The `Sources::video` key of a clip's picture: its media, or the
/// stabilized copy when the clip asks for one (falls back to the media).
pub fn video_key(c: &Clip, media: &str) -> String {
    if c.fx.stabilize {
        format!("stab:{media}")
    } else {
        media.to_string()
    }
}

/// The `Sources::audio` key of a clip's sound: its media's stream, or the
/// denoised copy at the clip's strength. A denoised copy that is missing
/// falls back to the original.
pub fn audio_key(c: &Clip, media: &str) -> (String, u32) {
    if c.fx.denoise > 0.0 {
        (format!("dn{:.1}:{media}", c.fx.denoise), c.audio_track)
    } else {
        (media.to_string(), c.audio_track)
    }
}

pub fn esc_filter_path(p: &Path) -> String {
    // For filter arguments: escape `\`, `'`, `:` the filtergraph way.
    p.display()
        .to_string()
        .replace('\\', "\\\\\\\\")
        .replace('\'', "\\\\\\'")
        .replace(':', "\\\\:")
}

pub fn even(v: f64) -> u32 {
    ((v.round() as i64).max(2) as u32) & !1
}

/// `atempo` accepts 0.5..=100 per instance: chain them for slower speeds.
pub fn atempo(speed: f64) -> String {
    let mut s = speed;
    let mut parts = Vec::new();
    while s < 0.5 {
        parts.push("atempo=0.5".to_string());
        s /= 0.5;
    }
    while s > 100.0 {
        parts.push("atempo=100".to_string());
        s /= 100.0;
    }
    if (s - 1.0).abs() > 1e-6 {
        parts.push(format!("atempo={s:.6}"));
    }
    parts.join(",")
}

/// ASS timestamp `H:MM:SS.cc`.
pub fn ass_time(t: f64) -> String {
    let cs = (t.max(0.0) * 100.0).round() as u64;
    format!(
        "{}:{:02}:{:02}.{:02}",
        cs / 360_000,
        (cs / 6000) % 60,
        (cs / 100) % 60,
        cs % 100
    )
}

pub fn captions_ass(p: &Project, offset: f64) -> String {
    let size = (p.height as f64 * 0.045).round().max(12.0);
    let margin = (p.height as f64 * 0.06).round();
    let mut s = format!(
        "[Script Info]\nScriptType: v4.00+\nPlayResX: {}\nPlayResY: {}\nWrapStyle: 0\n\n\
         [V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
         Style: Default,Inter,{size},&H00FFFFFF,&H00FFFFFF,&H99000000,&H99000000,1,0,0,0,100,100,0,0,3,{},0,2,{m},{m},{margin},1\n\n\
         [Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
        p.width,
        p.height,
        (size * 0.35).round(),
        m = (p.width as f64 * 0.08).round(),
    );
    for c in &p.captions {
        let text = c
            .text
            .replace('\n', "\\N")
            .replace('{', "(")
            .replace('}', ")");
        let _ = writeln!(
            s,
            "Dialogue: 0,{},{},Default,,0,0,0,,{}",
            ass_time(c.at - offset),
            ass_time(c.at + c.dur - offset),
            text
        );
    }
    s
}

/// An ffmpeg expression for keys interpolated linearly over `var` (an
/// expression giving clip-local seconds), held outside the keys.
pub fn piecewise(keys: &[(f64, f64)], var: &str) -> String {
    match keys.len() {
        0 => "0".into(),
        1 => format!("{:.6}", keys[0].1),
        _ => {
            let mut e = format!("{:.6}", keys[keys.len() - 1].1);
            for w in keys.windows(2).rev() {
                let ((t0, v0), (t1, v1)) = (w[0], w[1]);
                let seg = if (t1 - t0).abs() < 1e-9 {
                    format!("{v1:.6}")
                } else {
                    format!("({v0:.6}+({:.6})*({var}-{t0:.6})/{:.6})", v1 - v0, t1 - t0)
                };
                e = format!("if(lt({var},{t1:.6}),{seg},{e})");
            }
            format!("if(lt({var},{:.6}),{:.6},{e})", keys[0].0, keys[0].1)
        }
    }
}

struct Ctx<'a> {
    p: &'a Project,
    src: &'a Sources,
    from: f64,
    to: f64,
    cw: u32,
    ch: u32,
    fps: u32,
    inputs: Vec<(Vec<String>, PathBuf)>,
    files: Vec<(String, FileSpec)>,
    f: String,
    /// Unique label counter.
    n: usize,
}

impl Ctx<'_> {
    fn input(&mut self, pre: Vec<String>, path: &Path) -> usize {
        self.inputs.push((pre, path.to_path_buf()));
        self.inputs.len() - 1
    }

    fn label(&mut self, prefix: &str) -> String {
        self.n += 1;
        format!("{prefix}{}", self.n)
    }

    fn file(&mut self, name: String, spec: FileSpec) -> String {
        if !self.files.iter().any(|(n, _)| *n == name) {
            self.files.push((name.clone(), spec));
        }
        format!("{WORK}/{name}")
    }

    fn media_dur(&self, c: &Clip) -> f64 {
        self.p
            .media(&c.media)
            .map(|m| if m.info.kind == "image" { f64::INFINITY } else { m.info.duration })
            .unwrap_or(0.0)
    }

    fn is_image(&self, c: &Clip) -> bool {
        self.p.media(&c.media).is_some_and(|m| m.info.kind == "image")
    }
}

fn secs(v: f64) -> String {
    format!("{:.3}", v.max(0.0))
}

/// Source ranges a clip reads for clip-local `[u0, u1)`: `(from, to)` in
/// source seconds, in play order, plus the timeline padding (frozen first or
/// last frame) where the range runs past the media.
struct SrcPlan {
    pieces: Vec<(f64, f64)>,
    reverse: bool,
    pre: f64,
    post: f64,
}

fn src_plan(c: &Clip, u0: f64, u1: f64, dur: f64) -> SrcPlan {
    let sp = c.speed;
    let (mut a, mut b) = if c.reverse {
        (c.out - u1 * sp, c.out - u0 * sp)
    } else {
        (c.src_in + u0 * sp, c.src_in + u1 * sp)
    };
    let (mut pre, mut post) = (0.0, 0.0);
    // What the timeline asks before the media starts / after it ends is a
    // frozen frame (a transition's handle past the source).
    if a < 0.0 {
        let miss = -a / sp;
        if c.reverse { post += miss } else { pre += miss }
        a = 0.0;
    }
    if b > dur {
        let miss = (b - dur) / sp;
        if c.reverse { pre += miss } else { post += miss }
        b = dur;
    }
    if b <= a {
        b = (a + 0.04).min(dur.max(0.04));
        a = (b - 0.04).max(0.0);
    }
    let pieces = if c.reverse {
        // Backwards in pieces of two seconds: `reverse` holds every frame
        // of its input in memory.
        let mut v = Vec::new();
        let mut end = b;
        while end > a + 1e-6 {
            let start = (end - 2.0).max(a);
            v.push((start, end));
            end = start;
        }
        v
    } else {
        vec![(a, b)]
    };
    SrcPlan { pieces, reverse: c.reverse, pre, post }
}

/// The picture of clip `c` for clip-local `[u0, u1)`, sized to its rect,
/// with every effect. Returns the label and the overlay position
/// expressions (`t` = seconds since this stream started).
fn clip_video(cx: &mut Ctx, c: &Clip, u0: f64, u1: f64) -> (String, String, String, bool) {
    let p = cx.p;
    let m = p.media(&c.media).unwrap();
    let fps = cx.fps;
    let len = (u1 - u0).max(1.0 / fps as f64);
    let path = cx
        .src
        .video
        .get(&video_key(c, &m.id))
        .or_else(|| cx.src.video.get(&m.id))
        .cloned()
        .unwrap_or_else(|| m.path.clone());
    let mut chain;
    if cx.is_image(c) {
        let k = cx.input(
            vec!["-loop".into(), "1".into(), "-framerate".into(), fps.to_string(), "-t".into(), secs(len)],
            &path,
        );
        chain = format!("[{k}:v]setpts=PTS-STARTPTS,fps={fps}");
    } else if c.hold > 0.0 {
        let at = c.src_in.min((m.info.duration - 0.05).max(0.0));
        let k = cx.input(vec!["-ss".into(), secs(at), "-t".into(), "1.000".into()], &path);
        chain = format!(
            "[{k}:v]trim=end_frame=1,setpts=PTS-STARTPTS,fps={fps},tpad=stop_mode=clone:stop_duration={len:.3}"
        );
    } else {
        let plan = src_plan(c, u0, u1, cx.media_dur(c));
        let mut parts = Vec::new();
        for (a, b) in &plan.pieces {
            let k = cx.input(vec!["-ss".into(), secs(*a), "-t".into(), secs(b - a)], &path);
            parts.push(if plan.reverse {
                format!("[{k}:v]reverse,setpts=PTS-STARTPTS")
            } else {
                format!("[{k}:v]setpts=PTS-STARTPTS")
            });
        }
        chain = if parts.len() == 1 {
            parts.pop().unwrap()
        } else {
            let mut labels = String::new();
            for part in parts {
                let l = cx.label("rv");
                let _ = write!(cx.f, "{part}[{l}];");
                labels.push_str(&format!("[{l}]"));
            }
            let n = plan.pieces.len();
            format!("{labels}concat=n={n}:v=1:a=0,setpts=PTS-STARTPTS")
        };
        let _ = write!(chain, ",setpts=PTS/{:.6},fps={fps}", c.speed);
        if plan.pre > 0.0 || plan.post > 0.0 {
            let _ = write!(
                chain,
                ",tpad=start_mode=clone:start_duration={:.3}:stop_mode=clone:stop_duration={:.3}",
                plan.pre, plan.post
            );
        }
    }
    let fx = &c.fx;
    if fx.crop_l + fx.crop_t + fx.crop_r + fx.crop_b > 0.0 {
        let _ = write!(
            chain,
            ",crop=iw*{:.4}:ih*{:.4}:iw*{:.4}:ih*{:.4}",
            1.0 - fx.crop_l - fx.crop_r,
            1.0 - fx.crop_t - fx.crop_b,
            fx.crop_l,
            fx.crop_t
        );
    }
    if fx.flip_h {
        chain.push_str(",hflip");
    }
    if fx.flip_v {
        chain.push_str(",vflip");
    }
    // Size: the rect, covered (cropped to its shape). A keyed scale grows
    // from the largest size it reaches, so it never upscales a small frame.
    let (cw, ch) = (cx.cw as f64, cx.ch as f64);
    let (w, h) = (even(c.rect.w * cw), even(c.rect.h * ch));
    let var = format!("(t+{u0:.6})");
    let scale_keys = c.keys_of("scale");
    let smax = scale_keys.iter().map(|k| k.1).fold(1.0_f64, f64::max);
    let (sw, sh) = (even(w as f64 * smax), even(h as f64 * smax));
    let _ = write!(chain, ",scale={sw}:{sh}:force_original_aspect_ratio=increase,crop={sw}:{sh}");
    let scale_expr = (!scale_keys.is_empty()).then(|| piecewise(&scale_keys, &var));
    if fx.brightness != 0.0 || fx.contrast != 1.0 || fx.saturation != 1.0 || fx.gamma != 1.0 {
        let _ = write!(
            chain,
            ",eq=brightness={:.4}:contrast={:.4}:saturation={:.4}:gamma={:.4}",
            fx.brightness, fx.contrast, fx.saturation, fx.gamma
        );
    }
    if fx.temperature != 6500.0 {
        let _ = write!(chain, ",colortemperature=temperature={:.0}", fx.temperature);
    }
    if !fx.lut.is_empty() {
        let _ = write!(chain, ",lut3d=file='{}'", esc_filter_path(Path::new(&fx.lut)));
    }
    if fx.blur > 0.0 {
        let _ = write!(chain, ",gblur=sigma={:.3}", fx.blur / 100.0 * h as f64);
    }
    if fx.sharpen > 0.0 {
        let _ = write!(chain, ",unsharp=5:5:{:.3}:5:5:0", fx.sharpen);
    }
    if fx.vignette > 0.0 {
        let _ = write!(chain, ",vignette=angle={:.4}", fx.vignette * std::f64::consts::FRAC_PI_2 * 0.9);
    }
    chain.push_str(",format=yuva420p");
    if !fx.chroma.is_empty() {
        let _ = write!(
            chain,
            ",chromakey=color=0x{}:similarity={:.4}:blend={:.4}",
            &fx.chroma[1..],
            fx.chroma_similarity,
            fx.chroma_blend
        );
    }
    let rot_keys = c.keys_of("rotate");
    if !rot_keys.is_empty() || fx.rotate != 0.0 {
        let deg = if rot_keys.is_empty() {
            format!("{:.4}", fx.rotate)
        } else {
            format!("({}+{:.4})", piecewise(&rot_keys, &var), fx.rotate)
        };
        let _ = write!(chain, ",rotate=a='({deg})*PI/180':c=none:ow=iw:oh=ih");
    }
    // Rounded corners: the bubble's mask, multiplied into any alpha the
    // key already made.
    if c.radius > 0.0 {
        let mpath = cx.file(
            format!("mask-{sw}x{sh}-{:.3}.pgm", c.radius),
            FileSpec::Mask { w: sw, h: sh, radius: c.radius },
        );
        let mk = cx.input(
            vec!["-loop".into(), "1".into(), "-framerate".into(), fps.to_string(), "-t".into(), secs(len)],
            Path::new(&mpath),
        );
        let (lc, lm) = (cx.label("cv"), cx.label("mk"));
        let mchain = format!("[{mk}:v]format=gray,setpts=PTS-STARTPTS");
        let _ = write!(cx.f, "{chain}[{lc}];{mchain}[{lm}];");
        chain = if fx.chroma.is_empty() {
            format!("[{lc}][{lm}]alphamerge")
        } else {
            let (c1, c2, al, am) = (cx.label("c"), cx.label("c"), cx.label("al"), cx.label("am"));
            let _ = write!(
                cx.f,
                "[{lc}]split[{c1}][{c2}];[{c2}]alphaextract[{al}];[{al}][{lm}]blend=all_mode=multiply[{am}];"
            );
            format!("[{c1}][{am}]alphamerge")
        };
    }
    let op_keys = c.keys_of("opacity");
    if !op_keys.is_empty() {
        // Opacity has no expression in ffmpeg: one command per frame.
        let name = format!("op{}", cx.n + 1);
        cx.n += 1;
        let mut cmds = String::new();
        let mut last = f64::NAN;
        let frames = (len * fps as f64).ceil() as usize + 1;
        for i in 0..frames {
            let t = i as f64 / fps as f64;
            let v = interp(&op_keys, u0 + t).unwrap_or(1.0) * c.opacity;
            if (v - last).abs() > 0.0005 || i == 0 {
                let _ = writeln!(cmds, "{t:.4} colorchannelmixer@{name} aa {v:.4};");
                last = v;
            }
        }
        let fpath = cx.file(format!("{name}.cmd"), FileSpec::Text(cmds));
        let first = interp(&op_keys, u0).unwrap_or(1.0) * c.opacity;
        let _ = write!(chain, ",sendcmd=f='{fpath}',colorchannelmixer@{name}=aa={first:.4}");
    } else if c.opacity < 0.999 {
        let _ = write!(chain, ",colorchannelmixer=aa={:.3}", c.opacity);
    }
    if c.fade_in > 0.0 && u0 < c.fade_in {
        let _ = write!(chain, ",fade=t=in:st={:.3}:d={:.3}:alpha=1", -u0, c.fade_in);
    }
    if c.fade_out > 0.0 && u1 > c.len() - c.fade_out {
        let _ = write!(
            chain,
            ",fade=t=out:st={:.3}:d={:.3}:alpha=1",
            c.len() - c.fade_out - u0,
            c.fade_out
        );
    }
    let _ = write!(chain, ",trim=duration={len:.4}");
    // A keyed scale last: the frame changes size every frame, which only
    // `overlay` takes (colour, keys and masks above run at one size).
    if let Some(e) = &scale_expr {
        let _ = write!(
            chain,
            ",scale=w='max(2,trunc({w}*({e})/2)*2)':h='max(2,trunc({h}*({e})/2)*2)':eval=frame"
        );
    }
    let l = cx.label("l");
    let _ = write!(cx.f, "{chain}[{l}];");
    // Position: the rect's corner, keyed or not; a keyed scale grows
    // around the rect's centre.
    let xk = c.keys_of("x");
    let yk = c.keys_of("y");
    let x0 = if xk.is_empty() { format!("{:.4}", c.rect.x * cw) } else { format!("({})*{cw}", piecewise(&xk, &var)) };
    let y0 = if yk.is_empty() { format!("{:.4}", c.rect.y * ch) } else { format!("({})*{ch}", piecewise(&yk, &var)) };
    let (x, y) = match &scale_expr {
        Some(e) => (format!("{x0}+{w}*(1-({e}))/2"), format!("{y0}+{h}*(1-({e}))/2")),
        None => (x0, y0),
    };
    let dynamic = !xk.is_empty() || !yk.is_empty() || scale_expr.is_some();
    let (x, y) = if dynamic { (x, y) } else { (format!("{}", (c.rect.x * cw).round() as i64), format!("{}", (c.rect.y * ch).round() as i64)) };
    (l, x, y, dynamic)
}

/// The sound of clip `c` for clip-local `[u0, u1)`: label, or `None` when
/// the clip is silent here.
fn clip_audio(cx: &mut Ctx, c: &Clip, u0: f64, u1: f64) -> Option<String> {
    let p = cx.p;
    let m = p.media(&c.media)?;
    if m.info.kind == "image" || c.hold > 0.0 || m.info.audio_tracks <= c.audio_track {
        return None;
    }
    let len = u1 - u0;
    if len <= 0.0 {
        return None;
    }
    let (path, stream) = cx
        .src
        .audio
        .get(&audio_key(c, &m.id))
        .cloned()
        .unwrap_or_else(|| (m.path.clone(), c.audio_track));
    let plan = src_plan(c, u0, u1, m.info.duration);
    let mut parts = Vec::new();
    for (a, b) in &plan.pieces {
        let k = cx.input(vec!["-ss".into(), secs(*a), "-t".into(), secs(b - a)], &path);
        parts.push(if plan.reverse {
            format!("[{k}:a:{stream}]areverse,asetpts=PTS-STARTPTS,aresample=48000")
        } else {
            format!("[{k}:a:{stream}]asetpts=PTS-STARTPTS,aresample=48000")
        });
    }
    let mut chain = if parts.len() == 1 {
        parts.pop().unwrap()
    } else {
        let mut labels = String::new();
        for part in parts {
            let l = cx.label("ra");
            let _ = write!(cx.f, "{part}[{l}];");
            labels.push_str(&format!("[{l}]"));
        }
        format!("{labels}concat=n={}:v=0:a=1", plan.pieces.len())
    };
    let t = atempo(c.speed);
    if !t.is_empty() {
        let _ = write!(chain, ",{t}");
    }
    if plan.pre > 0.0 {
        let _ = write!(chain, ",adelay={}:all=1", (plan.pre * 1000.0).round() as i64);
    }
    if plan.post > 0.0 {
        let _ = write!(chain, ",apad=pad_dur={:.3}", plan.post);
    }
    let tv = p.track(&c.track).map(|t| t.volume).unwrap_or(1.0);
    let gain = tv * 10f64.powf(c.fx.gain_db / 20.0);
    let vk = c.keys_of("volume");
    if vk.is_empty() {
        let _ = write!(chain, ",volume={:.4}", c.volume * gain);
    } else {
        let var = format!("(t+{u0:.6})");
        let _ = write!(chain, ",volume='{gain:.6}*({})':eval=frame", piecewise(&vk, &var));
    }
    if c.fade_in > 0.0 && u0 < c.fade_in {
        let _ = write!(chain, ",afade=t=in:st={:.3}:d={:.3}", -u0, c.fade_in);
    }
    if c.fade_out > 0.0 && u1 > c.len() - c.fade_out {
        let _ = write!(chain, ",afade=t=out:st={:.3}:d={:.3}", c.len() - c.fade_out - u0, c.fade_out);
    }
    let _ = write!(chain, ",atrim=0:{len:.4},asetpts=PTS-STARTPTS");
    let l = cx.label("a");
    let _ = write!(cx.f, "{chain}[{l}];");
    Some(l)
}

/// Clips of one track joined by transitions, in timeline order.
fn runs<'a>(clips: &[&'a Clip], transitions: &'a [Transition]) -> Vec<Vec<(&'a Clip, Option<&'a Transition>)>> {
    let mut sorted: Vec<&Clip> = clips.to_vec();
    sorted.sort_by(|a, b| a.at.total_cmp(&b.at));
    let mut out: Vec<Vec<(&Clip, Option<&Transition>)>> = Vec::new();
    for c in sorted {
        let incoming = transitions.iter().find(|x| x.b == c.id);
        let joined = incoming.is_some()
            && out
                .last()
                .and_then(|r| r.last())
                .is_some_and(|(prev, _)| incoming.is_some_and(|x| x.a == prev.id));
        if joined {
            out.last_mut().unwrap().push((c, incoming));
        } else {
            out.push(vec![(c, None)]);
        }
    }
    out
}

/// A run's extended span of clip `i`: transitions lend half their length
/// on each side of the cut.
fn ext_span(run: &[(&Clip, Option<&Transition>)], i: usize) -> (f64, f64) {
    let c = run[i].0;
    let head = run[i].1.map(|x| x.dur / 2.0).unwrap_or(0.0);
    let tail = run.get(i + 1).and_then(|n| n.1).map(|x| x.dur / 2.0).unwrap_or(0.0);
    (c.at - head, c.end() + tail)
}

/// The window, widened so it never starts or ends inside a transition of
/// the run (an `xfade` must see the whole transition).
fn run_window(run: &[(&Clip, Option<&Transition>)], from: f64, to: f64) -> (f64, f64) {
    let (mut a, mut b) = (from, to);
    for (c, x) in run.iter() {
        if let Some(x) = x {
            let (s, e) = (c.at - x.dur / 2.0, c.at + x.dur / 2.0);
            if a > s && a < e {
                a = s;
            }
            if b > s && b < e {
                b = e;
            }
        }
    }
    (a, b)
}

pub fn compose(p: &Project, from: f64, to: f64, src: &Sources, video: bool, audio: bool) -> Comp {
    let total = (to - from).max(1.0 / p.fps.max(1) as f64);
    let mut cx = Ctx {
        p,
        src,
        from,
        to,
        cw: p.width,
        ch: p.height,
        fps: p.fps,
        inputs: Vec::new(),
        files: Vec::new(),
        f: String::new(),
        n: 0,
    };
    let solo = p.tracks.iter().any(|t| t.solo && t.kind == "audio");
    let mut audio_labels: Vec<String> = Vec::new();
    let mut vout = None;

    if video {
        let _ = write!(
            cx.f,
            "color=c={}:s={}x{}:r={}:d={total:.3},format=yuv420p[base0];",
            p.background.replace('#', "0x"),
            cx.cw,
            cx.ch,
            cx.fps
        );
    }
    let mut base = "base0".to_string();

    for tr in &p.tracks {
        match tr.kind.as_str() {
            "video" | "audio" => {}
            "overlay" => {
                if video {
                    let list: Vec<&Overlay> = p
                        .overlays
                        .iter()
                        .filter(|o| !o.ghost && o.track == tr.id && o.at + o.dur > from && o.at < to)
                        .collect();
                    for o in list {
                        overlay_layer(&mut cx, o, &mut base);
                    }
                }
                continue;
            }
            _ => continue,
        }
        let clips: Vec<&Clip> = p.clips.iter().filter(|c| !c.ghost && c.track == tr.id).collect();
        let trs: Vec<Transition> = p
            .transitions
            .iter()
            .filter(|x| clips.iter().any(|c| c.id == x.a))
            .cloned()
            .collect();
        for run in runs(&clips, &trs) {
            let first = run.first().unwrap();
            let (rs, re) = (ext_span(&run, 0).0, ext_span(&run, run.len() - 1).1);
            if re <= from || rs >= to {
                continue;
            }
            let (wa, wb) = run_window(&run, from, to);
            let (wa, wb) = (wa.max(rs), wb.min(re));
            // A transition only matters when the window reaches it.
            let involved = (0..run.len())
                .filter(|&i| {
                    let (es, ee) = ext_span(&run, i);
                    ee.min(wb) > es.max(wa) + 1e-6
                })
                .count();
            let has_x = involved > 1;
            let picture = video
                && tr.kind == "video"
                && !tr.hidden
                && p.media(&first.0.media).is_some();
            if picture {
                if has_x {
                    run_video(&mut cx, &run, wa, wb, &mut base);
                } else {
                  for (c, _) in &run {
                    let c = *c;
                    let has_pic = p.media(&c.media).is_some_and(|m| m.info.has_video || m.info.kind == "image");
                    if has_pic {
                        let a = c.at.max(from);
                        let b = c.end().min(to);
                        if b > a {
                            let (l, x, y, dynamic) = clip_video(&mut cx, c, a - c.at, b - c.at);
                            let shifted = cx.label("s");
                            let _ = write!(cx.f, "[{l}]setpts=PTS+{:.3}/TB[{shifted}];", a - from);
                            let nb = cx.label("base");
                            // The overlay's `t` is the window's time; keys
                            // need the clip's own.
                            let (x, y) = if dynamic {
                                let shift = |e: String| e.replace("(t+", &format!("(t+{:.6}+", from - c.at - (a - c.at)));
                                (shift(x), shift(y))
                            } else {
                                (x, y)
                            };
                            let eval = if dynamic { ":eval=frame" } else { "" };
                            let _ = write!(
                                cx.f,
                                "[{base}][{shifted}]overlay=x='{x}':y='{y}'{eval}:eof_action=pass:format=yuv420[{nb}];"
                            );
                            base = nb;
                        }
                    }
                  }
                }
            }
            let heard = audio
                && !(tr.kind == "audio" && tr.muted)
                && !(tr.kind == "video" && tr.muted)
                && (!solo || (tr.kind == "audio" && tr.solo));
            if heard {
                if has_x && tr.kind == "audio" {
                    if let Some(l) = run_audio(&mut cx, &run, wa, wb) {
                        audio_labels.push(l);
                    }
                } else {
                    for (c, _) in &run {
                        let a = c.at.max(from);
                        let b = c.end().min(to);
                        if b <= a || (c.volume <= 0.0 && !c.has_keys("volume")) {
                            continue;
                        }
                        if let Some(l) = clip_audio(&mut cx, c, a - c.at, b - c.at) {
                            let d = cx.label("d");
                            let _ = write!(cx.f, "[{l}]adelay={}:all=1[{d}];", ((a - from) * 1000.0).round() as i64);
                            audio_labels.push(d);
                        }
                    }
                }
            }
        }
    }

    if video {
        if p.captions.iter().any(|c| c.at + c.dur > from && c.at < to) {
            let ass = cx.file("captions.ass".into(), FileSpec::Text(captions_ass(p, from)));
            let nb = cx.label("base");
            let _ = write!(cx.f, "[{base}]ass='{ass}'[{nb}];");
            base = nb;
        }
        let _ = write!(cx.f, "[{base}]null[vmain];");
        vout = Some("vmain".to_string());
    }
    let aout = if audio {
        if audio_labels.is_empty() {
            let _ = write!(cx.f, "anullsrc=r=48000:cl=stereo,atrim=0:{total:.3}[amain];");
        } else {
            let _ = write!(
                cx.f,
                "{}amix=inputs={}:normalize=0:duration=longest,apad,atrim=0:{total:.3}[amain];",
                audio_labels.iter().map(|l| format!("[{l}]")).collect::<String>(),
                audio_labels.len()
            );
        }
        Some("amain".to_string())
    } else {
        None
    };
    let mut script = cx.f;
    if script.ends_with(';') {
        script.pop();
    }
    Comp { inputs: cx.inputs, script, files: cx.files, duration: total, vout, aout }
}

fn overlay_layer(cx: &mut Ctx, o: &Overlay, base: &mut String) {
    let Some(file) = cx.src.overlays.get(&o.id).cloned() else { return };
    let (from, to) = (cx.from, cx.to);
    let skip = (from - o.at).max(0.0);
    let at = (o.at - from).max(0.0);
    let len = (o.dur - skip).min(to - o.at.max(from));
    if len <= 0.0 {
        return;
    }
    let k = cx.input(vec!["-ss".into(), secs(skip), "-t".into(), secs(len)], &file);
    let (cw, ch) = (cx.cw as f64, cx.ch as f64);
    let (w, h) = (even(o.rect.w * cw), even(o.rect.h * ch));
    let (x, y) = ((o.rect.x * cw).round() as i64, (o.rect.y * ch).round() as i64);
    let mut chain = format!("[{k}:v]setpts=PTS-STARTPTS,scale={w}:{h},format=yuva420p");
    if o.opacity < 0.999 {
        let _ = write!(chain, ",colorchannelmixer=aa={:.3}", o.opacity);
    }
    let l = cx.label("l");
    let _ = write!(cx.f, "{chain},setpts=PTS+{at:.3}/TB[{l}];");
    let nb = cx.label("base");
    let _ = write!(cx.f, "[{base}][{l}]overlay=x={x}:y={y}:eof_action=pass:format=yuv420[{nb}];");
    *base = nb;
}

/// A run of clips joined by transitions, as full-canvas layers mixed with
/// `xfade`, then drawn over the base.
fn run_video(cx: &mut Ctx, run: &[(&Clip, Option<&Transition>)], wa: f64, wb: f64, base: &mut String) {
    let (cw, ch, fps) = (cx.cw, cx.ch, cx.fps);
    let mut acc: Option<(String, f64)> = None; // label, stream start (timeline)
    for i in 0..run.len() {
        let (c, incoming) = run[i];
        let (es, ee) = ext_span(run, i);
        let (a, b) = (es.max(wa), ee.min(wb));
        if b <= a + 1e-6 {
            continue;
        }
        let has_pic = cx.p.media(&c.media).is_some_and(|m| m.info.has_video || m.info.kind == "image");
        let (l, x, y, dynamic) = if has_pic {
            clip_video(cx, c, a - c.at, b - c.at)
        } else {
            // A sound-only clip in a video run: transparent.
            let l = cx.label("l");
            let _ = write!(cx.f, "color=c=black@0:s=2x2:r={fps}:d={:.3},format=yuva420p[{l}];", b - a);
            (l, "0".into(), "0".into(), false)
        };
        let canvas = cx.label("tc");
        let full = cx.label("full");
        let eval = if dynamic { ":eval=frame" } else { "" };
        let _ = write!(
            cx.f,
            "color=c=black@0:s={cw}x{ch}:r={fps}:d={:.3},format=yuva420p[{canvas}];[{canvas}][{l}]overlay=x='{x}':y='{y}'{eval}:eof_action=pass:format=auto,format=yuva420p,settb=AVTB[{full}];",
            b - a
        );
        acc = Some(match (acc, incoming) {
            (Some((prev, start)), Some(x)) if a > wa - 1e-9 && (c.at - x.dur / 2.0 - a).abs() < 1e-6 => {
                let out = cx.label("xf");
                let kind = xfade_name(&x.kind).unwrap_or("fade");
                let _ = write!(
                    cx.f,
                    "[{prev}][{full}]xfade=transition={kind}:duration={:.4}:offset={:.4}[{out}];",
                    x.dur,
                    (c.at - x.dur / 2.0) - start
                );
                (out, start)
            }
            (Some((prev, start)), _) => {
                // Straight cut inside the window (no transition here).
                let out = cx.label("cc");
                let _ = write!(cx.f, "[{prev}][{full}]concat=n=2:v=1:a=0[{out}];");
                (out, start)
            }
            (None, _) => (full, a),
        });
    }
    let Some((l, start)) = acc else { return };
    let (from, to) = (cx.from, cx.to);
    let mut chain = format!("[{l}]");
    if start < from {
        let _ = write!(chain, "trim=start={:.4},", from - start);
    }
    let _ = write!(chain, "setpts=PTS-STARTPTS,trim=duration={:.4},setpts=PTS+{:.3}/TB", to - start.max(from), (start - from).max(0.0));
    let s = cx.label("s");
    let nb = cx.label("base");
    let _ = write!(cx.f, "{chain}[{s}];[{base}][{s}]overlay=0:0:eof_action=pass:format=yuv420[{nb}];");
    *base = nb;
}

/// A run of sound clips joined by crossfades.
fn run_audio(cx: &mut Ctx, run: &[(&Clip, Option<&Transition>)], wa: f64, wb: f64) -> Option<String> {
    let mut acc: Option<(String, f64)> = None;
    for i in 0..run.len() {
        let (c, incoming) = run[i];
        let (es, ee) = ext_span(run, i);
        let (a, b) = (es.max(wa), ee.min(wb));
        if b <= a + 1e-6 {
            continue;
        }
        let l = match clip_audio(cx, c, a - c.at, b - c.at) {
            Some(l) => l,
            None => {
                let l = cx.label("sil");
                let _ = write!(cx.f, "anullsrc=r=48000:cl=stereo,atrim=0:{:.4}[{l}];", b - a);
                l
            }
        };
        acc = Some(match (acc, incoming) {
            (Some((prev, start)), Some(x)) if (c.at - x.dur / 2.0 - a).abs() < 1e-6 => {
                let out = cx.label("xa");
                let _ = write!(cx.f, "[{prev}][{l}]acrossfade=d={:.4}:c1=tri:c2=tri[{out}];", x.dur);
                (out, start)
            }
            (Some((prev, start)), _) => {
                let out = cx.label("ca");
                let _ = write!(cx.f, "[{prev}][{l}]concat=n=2:v=0:a=1[{out}];");
                (out, start)
            }
            (None, _) => (l, a),
        });
    }
    let (l, start) = acc?;
    let (from, to) = (cx.from, cx.to);
    let out = cx.label("d");
    let mut chain = format!("[{l}]");
    if start < from {
        let _ = write!(chain, "atrim=start={:.4},", from - start);
    }
    let _ = write!(
        chain,
        "asetpts=PTS-STARTPTS,atrim=0:{:.4},adelay={}:all=1[{out}];",
        to - start.max(from),
        ((start - from).max(0.0) * 1000.0).round() as i64
    );
    cx.f.push_str(&chain);
    Some(out)
}

impl Comp {
    /// A key for everything that decides the output: inputs (with each
    /// file's size and modification time), the graph, the files, and
    /// `extra` (the output settings).
    pub fn fingerprint(&self, extra: &str) -> String {
        let mut h1 = std::collections::hash_map::DefaultHasher::new();
        let mut h2 = std::collections::hash_map::DefaultHasher::new();
        "capture-compose-2".hash(&mut h2);
        for h in [&mut h1, &mut h2] {
            for (pre, path) in &self.inputs {
                pre.hash(h);
                path.hash(h);
                if let Ok(m) = std::fs::metadata(path) {
                    m.len().hash(h);
                    m.modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_nanos())
                        .hash(h);
                }
            }
            self.script.hash(h);
            for (n, f) in &self.files {
                n.hash(h);
                match f {
                    FileSpec::Mask { w, h: hh, radius } => (w, hh, radius.to_bits()).hash(h),
                    FileSpec::Text(t) => t.hash(h),
                }
            }
            extra.hash(h);
        }
        format!("{:016x}{:016x}", h1.finish(), h2.finish())
    }

    /// Write the graph and its files into `work`; returns the script path.
    pub fn materialize(&self, work: &Path) -> Result<PathBuf> {
        std::fs::create_dir_all(work)?;
        for (name, f) in &self.files {
            let path = work.join(name);
            match f {
                FileSpec::Mask { w, h, radius } => {
                    if !path.exists() {
                        let m = crate::mask::Mask::rounded(*w as usize, *h as usize, *radius as f32);
                        let mut b = format!("P5\n{w} {h}\n255\n").into_bytes();
                        b.extend_from_slice(&m.luma.alpha);
                        std::fs::write(&path, b)?;
                    }
                }
                FileSpec::Text(t) => std::fs::write(&path, t)?,
            }
        }
        let script = work.join("graph.txt");
        std::fs::write(&script, self.script.replace(WORK, &esc_filter_path(work)))?;
        Ok(script)
    }

    /// `-i` arguments, with masks read from `work`.
    pub fn input_args(&self, work: &Path) -> Vec<String> {
        let mut a = Vec::new();
        for (pre, path) in &self.inputs {
            a.extend(pre.iter().cloned());
            let s = path.display().to_string();
            a.push("-i".into());
            a.push(match s.strip_prefix(&format!("{WORK}/")) {
                Some(name) => work.join(name).display().to_string(),
                None => s,
            });
        }
        a
    }
}

#[cfg(test)]
mod tests {
    use super::super::project::{apply, Media};
    use super::*;
    use serde_json::json;

    pub fn proj() -> Project {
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
    fn piecewise_holds_and_interpolates() {
        assert_eq!(piecewise(&[(1.0, 2.0)], "t"), "2.000000");
        let e = piecewise(&[(0.0, 0.0), (2.0, 1.0)], "t");
        assert!(e.starts_with("if(lt(t,0.000000),0.000000,if(lt(t,2.000000),"), "{e}");
    }

    #[test]
    fn reversed_clips_read_backwards_in_pieces() {
        let mut p = proj();
        apply(&mut p, &json!({"op": "add_clip", "media": "m1", "track": "v1", "at": 0, "in": 2, "out": 7, "volume": 0})).unwrap();
        let id = p.clips[0].id.clone();
        apply(&mut p, &json!({"op": "set_clip", "clip": id, "reverse": true})).unwrap();
        let c = compose(&p, 0.0, 5.0, &Sources::default(), true, false);
        let ins: Vec<String> = c.inputs.iter().map(|(pre, _)| pre.join(" ")).collect();
        assert_eq!(ins, vec!["-ss 5.000 -t 2.000", "-ss 3.000 -t 2.000", "-ss 2.000 -t 1.000"]);
        assert!(c.script.contains("reverse,setpts=PTS-STARTPTS"));
        assert!(c.script.contains("concat=n=3:v=1:a=0"));
    }

    #[test]
    fn a_chunk_inside_a_transition_widens_to_the_whole_transition() {
        let mut p = proj();
        let ids = apply(&mut p, &json!({"op": "place_media", "media": "m1", "at": 0})).unwrap();
        apply(&mut p, &json!({"op": "razor", "t": 10})).unwrap();
        apply(&mut p, &json!({"op": "add_transition", "clip": ids[0], "kind": "wipe_left", "dur": 2})).unwrap();
        let c = compose(&p, 10.0, 12.0, &Sources::default(), true, true);
        assert!(c.script.contains("xfade=transition=wipeleft:duration=2.0000:offset=0.0000"), "{}", c.script);
        assert!(c.script.contains("trim=start=1.0000"), "{}", c.script);
        assert!(c.script.contains("acrossfade=d=2.0000"), "{}", c.script);
        // The left clip lends a second past its out point.
        assert!(c.inputs.iter().any(|(pre, _)| pre.join(" ") == "-ss 9.000 -t 2.000"), "{:?}", c.inputs);
    }

    #[test]
    fn keys_become_expressions_and_commands() {
        let mut p = proj();
        apply(&mut p, &json!({"op": "add_clip", "media": "m1", "track": "v1", "at": 1, "in": 0, "out": 5, "volume": 0})).unwrap();
        let id = p.clips[0].id.clone();
        apply(&mut p, &json!({"op": "set_keys", "clip": id, "prop": "x", "keys": [[0, 0], [4, 0.5]]})).unwrap();
        apply(&mut p, &json!({"op": "set_keys", "clip": id, "prop": "opacity", "keys": [[0, 0], [1, 1]]})).unwrap();
        let c = compose(&p, 2.0, 4.0, &Sources::default(), true, false);
        assert!(c.script.contains(":eval=frame"), "{}", c.script);
        assert!(c.script.contains("(t+0.000000+1.000000)"), "{}", c.script);
        let cmd = c.files.iter().find_map(|(n, f)| match f { FileSpec::Text(t) if n.ends_with(".cmd") => Some(t.clone()), _ => None }).unwrap();
        assert!(cmd.starts_with("0.0000 colorchannelmixer@"), "{cmd}");
        assert!(cmd.contains(" aa 1.0000;"));
    }

    #[test]
    fn solo_tracks_silence_the_others() {
        let mut p = proj();
        apply(&mut p, &json!({"op": "place_media", "media": "m1", "at": 0})).unwrap();
        apply(&mut p, &json!({"op": "add_clip", "media": "m1", "track": "a2", "at": 0, "in": 0, "out": 5})).unwrap();
        apply(&mut p, &json!({"op": "set_track", "track": "a2", "solo": true})).unwrap();
        let c = compose(&p, 0.0, 2.0, &Sources::default(), false, true);
        assert!(c.script.contains("amix=inputs=1"), "{}", c.script);
    }

    #[test]
    fn fingerprints_follow_the_output() {
        let mut p = proj();
        apply(&mut p, &json!({"op": "place_media", "media": "m1", "at": 0})).unwrap();
        let a = compose(&p, 0.0, 2.0, &Sources::default(), true, false).fingerprint("x");
        let b = compose(&p, 0.0, 2.0, &Sources::default(), true, false).fingerprint("x");
        assert_eq!(a, b);
        // Sound changes leave the picture's chunks alone.
        let id = p.clips.iter().find(|c| c.track == "a1").unwrap().id.clone();
        apply(&mut p, &json!({"op": "set_clip", "clip": id, "volume": 0.5})).unwrap();
        assert_eq!(a, compose(&p, 0.0, 2.0, &Sources::default(), true, false).fingerprint("x"));
        let v = p.clips.iter().find(|c| c.track == "v1").unwrap().id.clone();
        apply(&mut p, &json!({"op": "set_fx", "clip": v, "saturation": 0})).unwrap();
        assert_ne!(a, compose(&p, 0.0, 2.0, &Sources::default(), true, false).fingerprint("x"));
    }
}
