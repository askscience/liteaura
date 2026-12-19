# Screenshot window

`web/plugin.js` builds the window; `web/editor.js` the editor; the capture
flows live in `web/capture.js` (shared with `web/hud.js`).

## Layout

- **Window bar**: capture the whole screen (`ui/monitor`), a region
  (`ui/marquee-rect`), a window (`ui/window`, then click it), and the delay
  menu (`ui/history`: no delay, 3 s, 5 s, 10 s). Icon buttons only.
- **List pane** (the floor of a `paneStack`): no page title, it starts with
  the shots, newest first: thumbnail, what was captured (whole screen,
  region, or the window's title), time, output size, a check when saved.
  Right click: Edit, Copy, Save, Open in Image, Delete. Pull to refresh.
- **Editor pane**: a bar (`[data-pane-bar]`) with the shot's description and
  Copy, Save, Open in Image, Delete; the tools row (crop, arrow, rectangle,
  highlighter, pen, text, pixelate, colour and line width, undo, redo); the
  canvas.

Wide, the panes sit side by side; at 700 px or narrower, and on a phone, the
editor slides in over the list with the shared Back. On a phone the capture
buttons stay in the window bar (there is no bottom action bar) and every
action is a round icon.

## Editing

- Drag on the canvas with the arrow, rectangle, pixelate or crop tool; draw
  freehand with the pen and the highlighter; click with the text tool, type,
  Enter (Esc cancels).
- A crop shows as a dimmed frame and is applied on export; a click with the
  crop tool (no drag) removes it.
- Line widths scale with the shot (thin, medium, thick); the highlighter
  defaults to yellow.
- Every change is saved after half a second (PUT of items and crop); Copy,
  Save, Open in Image and switching shots save first.
- Undo / redo: buttons, Ctrl+Z, Ctrl+Shift+Z, Ctrl+Y.

## Capturing from the window

The window hides itself while the screen is read, then opens the new shot in
the editor. A shot taken with Print Screen elsewhere joins the list and
shows a notification with Edit and Copy.

## The assistant

`screenshot_*` outcomes reload the list; a shot the assistant annotated or
saved is reloaded in the editor (unsaved local edits give way, with a
toast).

## Widget

`web/widgets.json` offers one desktop widget, `shot` ("Screenshot"), drawn
by `web/widget.js` with `web/widget.css` (prefix `screenshot-w-`). Sizes:

| Size | Shows |
|---|---|
| 1x1 | One round capture button: the whole screen, or a region or a window (the widget's settings). |
| 2x2 (default) | The last shot's thumbnail over three round buttons: whole screen, region, window. |
| 4x2 | The thumbnail on the left; on the right what was captured (the window's title, Region, Whole screen), when and how big, and the three buttons. |

The buttons run capture.js `takeScreenshot`, the same flow as the window
and Print Screen: the region is dragged over the frozen screen, the window
is clicked, and the notification with Edit and Copy follows. The thumbnail
opens the shot in the window's editor (`openInWindow`). The last shot comes
from `GET /api/screenshot/shots?limit=1` (with `/api/screenshot/status`,
cached) once a minute while the desktop is visible, on `screenshot:taken`
(a shot from anywhere, shown at once) and on `screenshot_*` assistant
actions. Without a screen to read, from a remote client or with the server
away the buttons are off and their tooltip (and the 4x2 text) says why.
Empty: "No screenshots yet". The settings (edit mode or the widget's
context menu) pick the 1x1 button, saved in `config.mode`.
