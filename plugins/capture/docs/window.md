# Capture — window surface

[`web/plugin.js`](../web/plugin.js) (class prefix `capture-*`), with
[`bubble.js`](../web/bubble.js), [`picker.js`](../web/picker.js),
[`editor.js`](../web/editor.js) and [`hud.js`](../web/hud.js). Styles live in
core `web/css/tiles.css` (window) and `web/css/app.css` (chip).

## Window

One bar merged with the window controls: the sections **Record | Library |
Edit** (`segmented`, an icon each), then, while recording, the timer, *Add
marker*, *Pause*, *Stop*; otherwise *Record* (the one labelled button) and
*Go live* (a `toolButton`).

- **Record**: the preview, twice a second: before recording the source as it
  looks now (the screen, the chosen window or the region, from
  `look.jpg`), while recording the engine's composed frame. On a phone the
  preview keeps a 16:10 shape. Then a column of groups: Source (screen, one window, a region),
  Webcam, Sound (microphone and desktop, each with a shared `levelMeter`),
  Live destinations, Quality. On a phone or a narrow window the groups stack
  (`paneStack`).
- **Library**: projects and recordings (thumbnail, length, size; edit, play,
  delete).
- **Edit**: the editor, loaded on first use.

## Webcam bubble

A floating element above every window, dragged anywhere and resized from
its corner; shape from square to circle (*Shape* and *Corner roundness*),
mirror, accent border. Its picture is the engine's MJPEG of the camera. While
recording, the engine draws the camera at the bubble's exact rectangle and
roundness, so the video stays sharp even when the element lags a frame; the
window sends the rectangle as it moves.

## Choosing what to record

- **Window**: click a window on the desktop (it is highlighted under the
  pointer). The recording follows it when it moves or is resized (resized
  windows are fitted into the first size with bars).
- **Region**: drag an area; *Free*, *16:9*, *9:16* (Shorts, Reels) or *1:1*.

## Editor

A bar (title, undo, add media, caption, the tools, AI, export), the preview,
a side panel and the shared `timeline` (tracks Video, Camera, Graphics,
Voice, Sound, Captions, and any the user adds).

**Preview.** Rendered by the server with the export's own graph, so it shows
what the export writes: colour, keys, transitions, graphics and captions
included ([architecture](architecture.md#editor-preview)). Paused or
scrubbing it shows one exact frame (a draft from proxies at once, the full
frame when the playhead rests); playing it appends 2 s pieces to a `<video>`
through Media Source Extensions and plays 10 s pieces of sound in Web Audio,
whose clock leads. When the next piece is not rendered yet playback waits
("Rendering…"). A bar under the ruler shows each piece: green ready, amber
rendering, half green while a graphic or a stabilized or denoised copy is
still being prepared, red failed.

**Tools** (bar, and keys): Selection V, Razor C (click cuts the clip and its
linked partner, Shift cuts every track), Ripple B (an edge drag trims and
moves what follows), Rolling N (an edge drag moves the cut between two
clips), Slip Y (a drag changes what a clip shows, not where), Slide U (a
drag moves a clip between its neighbours), and snapping (magnet: to the
playhead, clip edges, markers, In and Out). A video brings its sound as a
linked clip: they select, move, trim and split together; Alt held does one
alone. Shift or Ctrl click adds to the selection, and the selection moves
together.

**Track heads**: the kind icon targets the track for `,` and `.`; hide
(video) or mute and solo (audio), lock; double-click renames; right click
adds a video or audio track, moves or deletes one.

**Menus** (right click on a clip, a track head or a media card) open at the
pointer and stay on screen: with no room below they open above it, never
under the shell's dock, and scroll when they fit neither way.

**More clips, more tracks.** Any number of video tracks (a lower track in the
list draws on top: picture in picture, logos) and audio tracks (all mixed).
"Add media" on an empty project lays the files out in a row; otherwise they
go to the Media panel. From there, or straight from the Files window, drag a
file onto any track: a plain drop overwrites what is under it, Ctrl+drop
inserts and pushes the rest. A video dropped on a video track brings its
sound to the first audio track (on an audio track, the sound lands there and
the picture on the first video track); a recording's separate sources take
one audio track each, and missing tracks are made. Dropped below the last
track, it gets new tracks of its own. `,` inserts the selected media at the
playhead and `.` overwrites, on the targeted tracks.

**Side panel**:

- **Media**: what the project imported, with a thumbnail, its length and how
  many clips use it. Drag an item to the timeline; double-click or Enter puts
  it at the playhead; the buttons insert (`,`) or overwrite (`.`); right
  click also places it on new tracks or removes it (with its clips). Files
  dropped on the panel from the Files window are imported.

- **Clip**, in sections that open and close: *Clip* (speed, play backwards,
  fades), *Motion* (placement, position, scale, rotation, opacity, corner
  roundness, crop, flip; the diamond sets a keyframe at the playhead, and
  while a property has keys a change sets one), *Colour* (exposure,
  contrast, saturation, gamma, temperature, a `.cube` LUT), *Effects* (blur,
  sharpen, vignette, green screen with key colour, similarity and edge
  softness, stabilize), *Audio* (volume with keys, gain, noise reduction,
  sound source, normalize loudness), *Transitions* (at the start or the end
  of the clip: kind and duration), then split, unlink, freeze frame,
  duplicate and delete. For a graphic its HTML; for a caption its text.
- **Text**: the transcript placed on the timeline; click lines and cut them.
- **AI**: proposals (accept, reject, refine with a note), a free request,
  *Edit everything* with a goal and guidelines, and the graphics style
  (the AI's guide, the user's guidelines, *Keep this style*, *Something
  completely different*).

Right click on a clip: split, ripple delete, unlink or link, play backwards,
freeze frame, a dissolve at the nearest cut, normalize, duplicate, speed,
delete.

Every edit is an engine operation (`PUT` with `ops`, see [tools](tools.md)):
moving, resizing or retyping a caption is `update_caption`, the user's
guidelines and *Keep this style* are `set_style_user` (which only the window
may send). The timeline's length is the engine's `duration`, sent with the
project.

Keys: Space play/pause, J back at real speed, K stop, L play, I and O mark
In and Out (Alt+X clears them; the export then renders only that range),
S split at the playhead, Ctrl+K cut every track at the playhead, Delete,
Shift+Delete ripple delete, Ctrl+C and Ctrl+V copy and paste clips at the
playhead, Ctrl+D a dissolve at the nearest cut, Left and Right one frame
(Shift: 5 s), Up and Down the previous and next edit, Home and End, Ctrl+Z
undo. Ctrl+wheel and pinch zoom the timeline.

## Top-bar chip

`hud.js` is loaded whenever Capture is installed: a red dot and the time while
recording, LIVE and the time while streaming; a menu with Pause/Resume, Add
marker, Stop, Open Capture. It turns the assistant's start requests into a
confirmation dialog and keeps notifications quiet while anything records.

## Widget

`web/widgets.json` offers one desktop widget, `rec` ("Recording"), drawn
by `web/widget.js` with `web/widget.css` (prefix `capture-w-`). Sizes:

| Size | Idle | Recording or live |
|---|---|---|
| 2x2 (default) | The last video's thumbnail with its length, the red record button on its corner, the video's date in the head. | The state in the head (Recording, Paused, Live on …), the big time, pause and stop. |
| 4x2 | The thumbnail on the left; on the right the video's name, length, size and date, and record. | The engine's composed frame on the left (`preview.jpg`, every 2 s); on the right the state, the time, pause and stop. |

The state is `GET /api/capture/status`: every second while something
records and the desktop is visible (as the top-bar chip), every 15 s
otherwise, and at once on `capture:changed` (sent by the window, the chip
and the widget). While recording only the time and the state are redrawn.

Record starts the whole screen straight from the card
(`POST /api/capture/start` with the window's saved settings: frame rate,
cursor, microphone and desktop sound, quality) when the saved source is the
screen without the webcam. A window or a region source, or the webcam
bubble, need the window: the widget opens it with `{ record: true }` and it
starts there with its settings (picking the window or the region first, as
its Record does). A refused start (a remote client, no X11) shows the
server's message as a toast. Pause and stop are `/api/capture/pause` and
`/api/capture/stop`; there is no pause while live.

The last video is the newest of `GET /api/capture/recordings`, its picture
`/api/capture/media/thumbs?id=…&n=1`; a tap opens the window on the Library
and plays it (`{ play: id }`). Empty: "No videos yet"; the server away:
"Capture not available". No settings.
