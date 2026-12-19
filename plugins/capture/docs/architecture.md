# Capture: engine architecture

The capture engine records the screen, a region or one LiteAura window and
hands frames to ffmpeg for encoding. Its rule is simple: **no pixel is touched
twice, and an unchanged pixel is not touched at all.** The plan for the whole
plugin (UI, live streaming, editor, AI) is in
[`reports-and-ideas/capture-plan.md`](../../../reports-and-ideas/capture-plan.md).

Status: phase 0 (the engine and its benchmark). The plugin has no manifest,
routes or window yet.

## Pipeline

```
sway ──wlr-screencopy──▶ BGRX (only damaged rects) ──AVX2──▶ NV12 frame (kept)
(X11 host: MIT-SHM)                                          │  + cursor patch
(X11 host: XFixes cursor) ──────────────────────────────────▶│
                                                          ▼
              Matroska (V_UNCOMPRESSED NV12, µs timestamps) ──vmsplice──▶ pipe
                                                          ▼
                       ffmpeg: VA-API upload + H.264 (or libx264) ──▶ file / RTMP
```

| Step | Module | Trick |
|---|---|---|
| Screen | `src/screen.rs` | One type for both sessions: Wayland when the session has a compositor socket, else X11. The rest of the engine does not know which |
| Grab (Wayland) | `crates/shiny-wlcapture` | `wlr-screencopy` into a memfd shared with sway: no pixels on the socket. Every output is copied into one picture of the layout. The socket is `$WAYLAND_DISPLAY`, or the lowest `wayland-N` of the runtime directory when the server (a systemd user service) was started without it |
| Change tracking (Wayland) | `crates/shiny-wlcapture` | `copy_with_damage`: one copy request stays in flight per output and sway answers it only when something changed, with the damaged rectangles. An idle screen costs nothing. sway draws the cursor into the copy, so the cursor patch below is X11 only |
| Grab (X11) | `src/x11.rs` | `ShmGetImage` into a System V segment shared with the X server. The display is `$DISPLAY`, or the lowest `/tmp/.X11-unix/XN` |
| Change tracking (X11) | `src/x11.rs` | XDamage `Subtract` into an XFixes region, then `FetchRegion`: atomic, so no change is lost between read and reset. Distant rectangles are grabbed separately, close ones as one bounding box |
| Colour conversion | `src/nv12.rs` | Hand-written AVX2 (libyuv scheme): `vpmaddubsw` with 7-bit BT.709 coefficients, `vphaddw`, `vpavgb` for 2×2 chroma, one `vpermd` to restore pixel order. Scalar fallback is bit-identical. Partial updates convert only the damaged rectangle into the kept frame |
| HiDPI | `src/nv12.rs` | 2× box filter fused before conversion (`vpavgb` vertical, then horizontal) |
| Cursor (X11) | `src/cursor.rs` | Drawn into the frame after saving the pixels under it; restored before the next update, so the kept frame stays clean (a few hundred bytes per frame instead of a frame copy) |
| Webcam bubble | `src/mask.rs`, `src/scale.rs` | Rounded-rectangle mask from a signed distance field, computed once per size; rows reduced to spans so the opaque middle is a `copy_from_slice` and only edge pixels (≈1% for a circle) are blended, with exact `/255` rounding via `(t + (t >> 8)) >> 8`. Composited in YUV: the camera already delivers NV12 |
| Timing | `src/clock.rs` | Absolute deadlines (`start + n·period`), so sleep jitter never drifts |
| Hand-off | `src/mkv.rs`, `src/encoder.rs` | A tiny Matroska stream carries a timestamp per frame, so **static ticks send nothing** (variable frame rate). `vmsplice` hands the frame's pages to the pipe instead of copying 3 MB; the frame is modified again only after `FIONREAD` reports the pipe drained |
| Encode | `src/encoder.rs` | ffmpeg reads NV12 as is: no scaler, no conversion. Keyframes by time (`-force_key_frames`), so sparse VFR stays seekable. Backend chosen by probing |

## Encoder choice

`encoder::probe_vaapi` tries every render node once and records whether it
offers constant bitrate. `encoder::choose` then picks:

| Purpose | Choice |
|---|---|
| Recording | first VA-API node, integrated GPU first (constant QP 20) |
| Live stream | first node with CBR (platforms expect constant bitrate), else libx264 `superfast` + `zerolatency` with `nal-hrd=cbr` |

On the reference MacBook Pro (i9-9980HK, UHD 630 + Radeon Pro 5500M),
Debian's free Intel driver (iHD) encodes H.264 with **constant QP only**, so
recordings use the Intel GPU and live streams the AMD one (radeonsi offers
CBR). The `i965` driver aborts on CBR. Installing
`intel-media-va-driver-non-free` (needs the `non-free` component) would give
the Intel GPU CBR too and keep the discrete GPU asleep during streams.

## Measured (phase 0)

Machine pinned at 800 MHz by the `powersave` governor while the LiteAura
session ran, so absolute times are pessimistic; ratios hold.

Kernels (`cargo run --release -p shiny-capture-plugin --example spike -- bench`):

| Operation | Time |
|---|---|
| memcpy of a 1080p BGRX frame (8 MB), reference | 1.6 ms |
| BGRX → NV12 1080p, scalar | 18 ms |
| BGRX → NV12 1080p, AVX2 1 thread / 4 threads | 2.7 ms / 1.1 ms |
| 3840×2160 → 1080p NV12 (2× box + convert) | 6.9 ms |
| 400×120 damaged area | 60 µs |
| Circle bubble 320×320, blend onto frame | 66 µs |
| Camera 640×480 → 320×240 (2× box) / 320×320 (bilinear) | 0.46 ms / 1.5 ms |
| Cursor restore + draw | 34 µs |

Recording under Xvfb, 1920×1080 at 30 fps, 10 s (`spike -- record`):

| Scenario | Engine CPU | ffmpeg CPU |
|---|---|---|
| Idle screen (VFR: 2 frames sent in 300 ticks) | 0.8% | 3.5% |
| Moving 200×120 block, VA-API | 3.0% | 23% |
| Same, libx264 superfast | 7% | 142% |
| Worst case: full redraw every tick, VA-API | 15% | 25% |
| HiDPI 3840×2160 → 1080p, VA-API | 7% | 25% |
| One 1280×800 window, VA-API | 3.3% | 11% |
| Live: CFR + CBR 6 Mbit/s on radeonsi | 2.1% | 23% |

Percentages are of one core. Peak memory of the engine: 13 MiB at 1080p.

What the numbers decided:

- **Hardware encoding is mandatory.** libx264 costs 30–70 ms of CPU per
  1080p frame on this machine even for a static picture (analysis and
  lookahead), which is why static ticks must never reach the encoder.
- **VFR for recordings, CFR for live.** Skipping static ticks makes an idle
  recording almost free.
- **Most of the remaining engine time is X round trips** (damage + cursor,
  ≈0.5 ms per tick); folding the cursor query into damage events is the next
  saving.
- **Encoder quality:** at QP 23 the Intel encoder leaves faint chroma trails
  behind saturated moving objects; QP 20 removes most of them for ≈15% more
  bitrate, hence the default.

## Sessions (`src/session.rs`)

One thread owns the X connection, the frame and the encoder. Per tick:
wait until ffmpeg has read the previous frame (it went by `vmsplice`), take
the cursor and the bubble off it (saved patches), convert only what XDamage
reports, draw the bubble and the cursor again, send the frame if anything
changed.

- **One clock for every track.** Video timestamps are wall-clock
  microseconds minus an origin taken just before ffmpeg starts, at least
  1 ms apart (`Encoder::write`): the segments are Matroska files, which
  count in milliseconds. ffmpeg encodes in that same microsecond clock
  (`-enc_time_base -1`); left alone it picks 1/(a frame rate guessed from
  the first frames) and merges frames a few ms apart. PulseAudio
  stamps audio with the wall clock too (`-wallclock 1`), so each audio input
  gets `-itsoffset -origin` under `-copyts`: microphone, desktop sound and
  picture share one time base without any measuring.
- **Separate tracks.** A recording keeps the microphone and the desktop
  sound on their own AAC tracks. At stop the MP4 gets a mixed track first
  (what players play) and each source after it, untouched, for the editor.
- **Pause** closes the current file segment and resume opens the next; stop
  joins them (`concat`, stream copy). A paused session costs nothing.
- **Decode timestamps.** Matroska keeps none, and the encoders make no
  B-frames (x264 `zerolatency`, VA-API `-bf 0`), so the MP4 written at stop
  takes them from the presentation ones (`-bsf:v setts=ts=PTS:dts=PTS`).
  Without it ffmpeg spaced them evenly at a guessed frame rate, and a
  recording of a mostly still screen came out a fraction of its length.
  The end-to-end test checks the file lasts as long as the recording ran.
- **Clean stop.** Audio inputs never end, so ffmpeg is stopped with SIGINT,
  but only once its own frame counter (`-progress`) shows every frame sent
  was encoded: SIGINT drops frames still in the encoder. The last frame goes
  twice (the encoder keeps its newest frame until teardown), so the video
  lasts as long as its sound even after a long still stretch.
- **A moving window.** The window sends the tile's rectangle as it moves;
  a move regrabs it, a resize converts at the new size and fits it into the
  first size with bars (the encoder cannot change size mid-stream).
- **Live.** One encode, every destination through `tee`, each behind its
  own `fifo` with recovery (`attempt_recovery`, `drop_pkts_on_overflow`), so
  a platform that drops reconnects alone and never blocks the others or the
  recording. Constant frame rate and constant bitrate at the strictest
  platform's limit; a silent track when there is no audio (platforms refuse
  a stream without one).
- **Webcam** (`src/camera.rs`, `src/v4l2.rs`, `src/bubble.rs`): one owner for
  the camera, a hand-written V4L2 mmap client, the smallest mode that covers
  twice the bubble, NV12 straight from the driver. Per camera frame one
  bilinear scale of the centred crop (mirror and zoom are just the order and
  offset of the scaler's taps), the border ring as exact compositing
  (`mix(camera, border, (outer − inner)/outer)`), then the masked blend.
  Measured at 800 MHz: 1.9 ms per 640×480 frame for a 320 px bubble.
- **Previews** are JPEGs encoded from NV12 through a lookup table (limited to
  full range), only while someone looks: the bubble's MJPEG (≤ 15 fps) and
  the window's preview (2 fps). Before recording there is no engine, so
  `src/look.rs` grabs the source once per request (MIT-SHM), box-scales the
  BGRX to RGB and encodes that instead.

## Streaming bodies

A plugin route's response body is polled by the host after the handler
returns, on the host's runtime. A plugin's own Tokio (timers,
`spawn_blocking`) used there panics with "no reactor running" and aborts the
whole server. Media files and the camera's MJPEG are therefore produced on
plain threads into a runtime-free channel (`thread_body` in
`src/routes.rs`); the thread ends when the client goes away.

## Editor (`src/editor/`)

- **Project** (`project.rs`): media, tracks, clips (media, in, out, at,
  speed, volume, fades, rect, radius, link, reverse, hold, effects,
  keyframes), transitions, HTML overlays, captions, markers,
  style, proposals. `sanitize` clamps every document from outside; `apply`
  validates one operation, `apply_all` is atomic. Saves keep the previous
  copy (last 50) for undo. An undo (`restore` without other changes, or
  `capture_undo` without a version) saves without pushing the current state
  and takes the restored copy off the history (`save_undone`), so repeated
  undos walk back one change at a time instead of toggling.
- **Editing** (`edit.rs`): the timeline operations a cutting tool needs,
  each one checked and atomic: move, trim, split, razor across tracks,
  ripple delete and ripple trim, roll, slip, slide, close gaps, lift and
  insert, duplicate, freeze frame, link and unlink, tracks (add, delete,
  move, lock, mute, solo), effects, keyframes and transitions. A video
  placed with its sound gets a linked audio clip: linked clips move, trim
  and split together unless the operation says `alone`. Locked tracks
  refuse every change.
- **Compositor** (`compose.rs`): one function turns a project and a time
  range into an ffmpeg filter graph (video `[vmain]` on a black canvas of
  the project size, audio `[amain]`). The export, the preview chunks, the
  preview audio and the exact frame all run this same graph, so what the
  editor shows is what the export writes. Each clip is its own input opened
  at its in-point; reverse plays in 2 s pieces, freeze holds one frame;
  effects are crop, flip, chroma key, colour (`eq`, `colortemperature`,
  `lut3d`), blur, sharpen, vignette, rounded corners, rotation; keyframes
  drive position and scale (`overlay`/`scale` with `eval=frame`),
  rotation, opacity (`sendcmd`) and volume (`volume` with `eval=frame`).
  A transition on a cut renders both sides on full canvases and joins
  them with `xfade` and `acrossfade`; a range that starts inside a
  transition is widened to its start and trimmed back. `fingerprint`
  hashes the graph, the inputs (path, size, mtime) and the generated files,
  which is the key of the preview cache.
- **Export** (`export.rs`): the compositor's graph for the whole project,
  then `[vmain]` fitted to the preset (landscape presets fit the canvas
  with bars, vertical and square crop to fill) and encoded; GIF goes
  through a palette. Rounded corners reuse the bubble's SDF mask as a grey
  image; captions are an ASS file for libass; audio clips are trimmed,
  re-timed with chained `atempo`, faded, delayed and mixed without
  normalisation.
- **Graphics** (`render.rs`, `crates/capture-render`): a separate Qt
  WebEngine program renders each graphic offscreen, no network, a throw-away
  profile, a virtual clock seeked per frame (`capture.seek(t)` moves CSS and
  Web Animations, `requestAnimationFrame` and `performance.now` read virtual
  time); RGBA frames go to ffmpeg as FFV1 with alpha. WebGL runs through
  SwiftShader (Chromium's software GL), so three.js scenes render with no
  GPU and no display. Each frame waits three animation frames and 16 ms
  after the seek before the grab (two and 8 ms sometimes grabbed the
  previous frame), and the time cap is per frame (3 s a frame + 60 s), not
  per clip second. Libraries a graphic asks for by name
  (`<script src="lib/three.js">`) are inlined from `vendor/` when the
  document is assembled, for the preview and the export alike.
- **Voices** (`voice.rs`, `http.rs`): `capture_voice` sends each line to
  Supertonic (`/v1/tts`) or Qwen3-TTS (`/v1/audio/speech`, raw 24 kHz PCM),
  decodes it to 48 kHz mono with ffmpeg, trims the engine's padding, lays
  the lines end to end with their pauses into one WAV and reports each
  line's time. Speakers without a chosen voice get distinct ones in order
  of appearance. `http.rs` is the byte-level loopback HTTP shared with the
  Whisper client.
- **What the AI knows** (`summary.rs`, `transcribe.rs`, `media.rs`):
  word-timed transcripts from the Whisper sidecar (30 s blocks with overlap,
  de-duplicated by time and, at the start of a block, by text: a word cut by
  the edge is heard again as its tail),
  segments with ids, fillers and pauses, the recording's events and markers,
  scene changes (`scdet`) for imported video, peaks and thumbnails, all
  cached per file (path, size, mtime).

## Running the spike

```sh
cargo build --release -p shiny-capture-plugin --example spike
S=target/release/examples/spike
$S bench                                    # kernels, no screen needed
$S encode --preset superfast                # encoder cost per frame
xvfb-run -n 99 -s "-screen 0 1920x1080x24 -noreset" \
  $S record --seconds 10 --animate 200x120 --out /tmp/x.mkv
```

`record` options: `--region x,y,w,h`, `--scale 2` (HiDPI), `--encoder
auto|x264|vaapi`, `--cfr`, `--cbr KBPS`, `--crf N`, `--no-damage`,
`--no-cursor`, `--threads N` (conversion bands). The spike grabs X11 directly
(`src/x11.rs`), so it still runs under Xvfb; use `-noreset`: an X server with
no clients resets itself and drops the next connection. The plugin itself goes
through `src/screen.rs` and is tested on Wayland by the e2e.

## Editor preview

`src/editor/preview.rs`, routes `GET /projects/:id/preview`, `/pieces/:key`
and `/projects/:id/frame`; the page side is `web/preview.js`.

- **Pieces.** The timeline is cut into 2 s of picture and 10 s of sound.
  Each piece is `compose()` for its range on the project scaled to the
  preview's width (every rect, key and blur is relative to the canvas),
  encoded as fragmented H.264 (VA-API on the Intel GPU, else x264; `-bf 0`,
  one keyframe) or, for a page without H.264, VP9 in WebM; sound as 48 kHz
  WAV. A piece's file name is its fingerprint (graph, inputs with size and
  mtime, output settings), so an edit re-renders only the pieces whose graph
  changed, a change of volume none of the picture, and an undo finds its
  pieces still in the cache.
- **Plan and workers.** Each plan request lists every piece with its state
  and queues the missing ones from 2 s before the playhead to 30 s after it,
  nearest first; pieces of the same project no longer in the window leave
  the queue. Two workers render pieces, one prepares (proxies, stabilized
  and denoised copies, HTML graphics), all at nice 10. Failures are kept by
  key and reported once.
- **Preparations.** A video larger than 960 px gets a proxy (960 px long
  side, keyframe every 10 frames, CPU scale and VA-API encode) used while
  the preview is no larger. `stabilize` makes a vid.stab copy once per media
  (`Sources::video["stab:<media>"]`), `denoise` an `afftdn` WAV per stream
  and strength (`Sources::audio["dn<s>:<media>"]`), graphics render once per
  document into `~/.cache/liteaura/capture/graphics/`. The export runs the
  same preparations (`prepare_for_export`) and reads the same files, at full
  size and from the originals.
- **Frames.** An exact frame is `compose()` for one frame, as JPEG, cached
  by fingerprint: a draft reads proxies, `full` the originals.
- **Cache.** `~/.cache/liteaura/capture/{preview,frames}`, swept to 3 GB
  (least recently used first) every 40 writes.
- **Page.** Paused: the exact frame. Playing: pieces appended to a
  `SourceBuffer` (`timestampOffset` = the piece's start), sound scheduled in
  an `AudioContext` whose clock is the playhead; the picture follows it
  (seek past 0.2 s, else a playback-rate nudge). A missing piece suspends
  the context until it is ready.

## Editor preview from the export graph (measured 2026-12-15)

`examples/preview_bench.rs` renders 2 s chunks through `export::build`, the
graph the export uses, to size a preview that shows exactly what the export
will be. MacBook Pro i9-9980HK, Intel iHD 25.2.3 (renderD128), ffmpeg 7.1,
Strata off, `nice 5`. Median of 3 runs, wall ms / CPU ms over all cores:

| 2 s chunk at 6 s | today, x264 | today, VA-API | 960 px canvas | 960 px + proxy | 0.1 s chunk | 1 frame |
|---|---|---|---|---|---|---|
| one 1080p clip | 367 / 2567 | 371 / 2321 | 311 / 1805 | 144 / 320 | 94 / 127 | 92 / 114 |
| one 4K vertical clip | 2242 / 28280 | 2064 / 21607 | 1487 / 17404 | 184 / 875 | 115 / 307 | 105 / 283 |
| screen + round bubble + captions | 673 / 4057 | 665 / 3927 | 545 / 3275 | 255 / 698 | 152 / 271 | 148 / 258 |
| speed 2× + fades | 404 / 2830 | 391 / 2456 | 330 / 1805 | 139 / 384 | 95 / 129 | 98 / 126 |

- "today" composes at the project's size and scales at the end; "960 px
  canvas" composes at the preview's size (every rect is a fraction of the
  canvas, so only the canvas changes).
- Proxies (960 px long side, keyframe every 10 frames, audio copied): CPU
  decode and scale, VA-API encode, 25× real time for 1080p, 6× for 4K. VA-API
  decode was slower (10.1 s against 6.0 s for 151 s of 1080p): this driver
  has no VPP scaling for these profiles (`scale_vaapi` fails), so frames come
  back to the CPU anyway.
- A stream copy of a proxy chunk (smart rendering) takes 61 ms.

What the numbers decided:

- **Proxies plus a preview-sized canvas** make a 2 s chunk 8 to 14× faster
  than real time and cut CPU by 5 to 30×; a 4K source goes from 2.1 s to
  0.18 s a chunk. Both stay in the ffmpeg engine of the export.
- **About 90 ms of every run is fixed** (process start, graph, seeks): a
  single exact frame costs 92 to 148 ms. Good enough for scrubbing at a few
  frames a second; a persistent in-process engine (libav) would be the only
  way below that, and is not needed for playback.
