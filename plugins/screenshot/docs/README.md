# Screenshot plugin

Screenshots for LiteAura: capture the whole screen, a region or one window,
annotate the shot in a quick editor, then copy it, save it or open it in
Image. A history keeps the recent shots. The assistant can do all of it
(`screenshot_*` tools), but taking a screenshot always needs the user's
confirmation on screen.

Status: in the plugin catalogue.

## Features

| Feature | How |
|---|---|
| Whole screen | On the Wayland session, every output copied once with `wlr-screencopy` (`crates/shiny-wlcapture`) into one picture of the layout; on an older X11 host, one `GetImage` of the root window (`src/grab.rs`). Native views drawn by the shell (the Browser's page) are part of the picture. |
| Region | The whole screen is grabbed first and shown frozen over the desktop; the user drags a rectangle and the shot is cut down to it. |
| Window | A LiteAura window: the focused one (Alt+Print), the one the user clicks (the window's button), or the one the assistant names. It is raised, then its rectangle is grabbed. |
| Delay | Off, 3, 5 or 10 seconds, counted down in a badge (Esc or a click cancels). Remembered per browser. |
| Keys | Print Screen (whole screen), Shift+Print Screen (region), Alt+Print Screen (focused window), handled by `web/hud.js`, which core loads whenever the plugin is installed. |
| Editor | Crop, arrow, rectangle, highlighter, pen, text, pixelate; colour and line width; undo and redo (Ctrl+Z, Ctrl+Shift+Z / Ctrl+Y). The original is never drawn on: the edit is a list of annotations plus a crop, saved as you go. |
| Copy | The edited picture as `image/png` on the session's clipboard through `wl-copy` (`xclip` on an X11 host) on the machine; on a remote client (or without the helper) through the browser's Clipboard API. |
| Save | `~/Pictures/Screenshots/Screenshot 2026-12-05 10-04-12.png` (the XDG pictures folder when set). Never overwrites: a number is added. |
| Open in Image | Saves first when needed, then hands the file to the Image app. |
| Delete | Removes the shot from the history with its working files; a saved copy stays (the assistant can remove it with `delete_file`). |
| Notification | After a capture: the thumbnail, the size, Edit and Copy. |
| History | The 100 newest shots per user, newest first. |
| Phone | The list and the editor in a pane stack, icon-only actions, the capture buttons in the window bar (no bottom action bar). |
| Desktop widget | "Screenshot": round buttons for the whole screen, a region and a window, and the last shot's thumbnail, which opens it in the editor ([window.md](window.md#widget)). |

## Platform

The LiteAura session runs on sway (Wayland): the screen is read with
`wlr-screencopy`, found through `$WAYLAND_DISPLAY` or the lowest
`wayland-N` socket of the runtime directory. Hosts from before the Wayland
session still work through X11. With no screen at all the window says so and
only the history works. Capturing and the clipboard are refused for remote
clients (Iroh, Tailscale): they read the machine's own screen.

The region overlay and the window picker are HTML over the desktop. A
Browser page is a native view stacked above the app's HTML, so while it is
on screen it stays above the frozen picture until core lists the overlay
among the native occluders (see "Core follow-ups" below). The grab itself
always includes the page.

## Files

| Path | Role |
|---|---|
| `src/grab.rs` | One still frame of the screen: `shiny-wlcapture` on Wayland, else the X display (`$DISPLAY`, else the lowest `/tmp/.X11-unix` socket, same rule as Capture). |
| `src/render.rs` | The annotation model (`normalize`) and the rasteriser every export uses; text with an installed bold sans (DejaVu Sans Bold first, `SHINY_SCREENSHOT_FONT` overrides). |
| `src/store.rs` | History rows (`screenshot_shots`), working files, saving. |
| `src/clipboard.rs` | `wl-copy --type image/png` on Wayland, `xclip -selection clipboard -t image/png` on X11. |
| `src/routes.rs`, `src/tools/mod.rs` | The window's API and the agent tools. |
| `web/capture.js` | Capture flows shared by the window and the keys (delay, region overlay, window picker, notification, copy, save, open). |
| `web/editor.js`, `web/shapes.js` | The canvas editor and its pure rules (same numbers as `render.rs`). |
| `web/hud.js` | Print Screen keys, the assistant's confirmation, notification buttons. |
| `web/plugin.js`, `web/plugin.css` | The window. |
| `web/widgets.json`, `web/widget.js`, `web/widget.css` | The desktop widget (prefix `screenshot-w-`). |

Working files: `~/.local/share/shiny/screenshots/<user>/<id>.png` (the
original) and `<id>.jpg` (the history thumbnail of the edited picture).
`SHINY_SCREENSHOT_DATA` moves the base folder (tests).

## The assistant and images

The assistant cannot look at a screenshot: the agent runner sends tool
results to the model as text only and has no image input. The tools say so
to the model, and the skill tells it to place annotations from coordinates
the user gives or from the shot's size.

## Tests

- `cargo test -p shiny-screenshot-plugin` (rasteriser, store, tools).
- `eval "$(scripts/sway-headless.sh start)"; cargo test -p shiny-screenshot-plugin -- --ignored` grabs a real Wayland screen (a headless sway; `scripts/sway-headless.sh stop "$SWAY_TEST_DIR"` afterwards). On an X11 host, `Xvfb :99 & DISPLAY=:99` instead.
- `node plugins/screenshot/web/shapes.test.mjs`, `node plugins/screenshot/web/i18n.test.mjs`, `node plugins/screenshot/web/widget.test.mjs`.

See [routes.md](routes.md), [tools.md](tools.md) and [window.md](window.md).

## Core follow-ups

- Add `.shot-overlay` to `NATIVE_OCCLUDER_SELECTOR` in
  `web/js/nativeOccluders.js` so a Browser page lets the region overlay and
  the window picker through.
- While a native Browser page has the keyboard focus, LiteAura's key filter
  forwards Print, Shift+Print and Alt+Print as a `shortcut` view event and the
  Browser replays it as a `keydown`, so `hud.js` handles it unchanged (older
  shells keep the key in the page). A shortcut registry for plugins could
  register these keys itself through the shell's `setShortcuts` op.
