# Kiosk shell (`liteaura` / `liteaura-mac`)

The web UI is normally rendered by a native shell rather than a browser tab —
this is what gives Shiny real child browser web views, trackpad gestures, the
macOS Touch Bar and a kiosk that survives crashes.

Source: [`crates/liteaura/`](../../crates/liteaura),
[`crates/liteaura-mac/`](../../crates/liteaura-mac),
[`crates/shiny-server-mode/`](../../crates/shiny-server-mode),
[`scripts/shiny-session`](../../scripts/shiny-session),
[`scripts/liteaura-compositor.sh`](../../scripts/liteaura-compositor.sh).

---

## `liteaura` (Linux)

A Qt 6 + QtWebEngine window, a Wayland client of the session's compositor
(sway, `QT_QPA_PLATFORM=wayland`). It renders the app and owns
the **Browser** plugin's tabs as real child web views at the page's true origin.

| Module | Role |
|---|---|
| `main.rs` | Window, args, event loop. |
| `config.rs` | Command-line/env config (`LITEAURA_*`). |
| `display.rs` | Applies the interface scale the server persists (`/api/display`). |
| `browse.rs` | Child web views for Browser tabs; request interceptor hookup. |
| `downloads.rs` | Download manager plumbing. |
| `filter.rs` | Loads the compiled ad-filter cache the server shares and asks the engine per request. |
| `gestures.rs` | Reads the touchpad evdev stream and dispatches the `trackpad:gesture` lifecycle (`begin`/`update`/`end`/`cancel`); speeds the pump up to ~16 ms while a swipe is live. |
| `host.rs` | Host shims (page/app integration). |
| `keys.rs` | The page-view key filter's accelerators: defaults, `setShortcuts` parsing, the `shortcut` event's DOM key. |
| `shim.rs` | Compatibility shims. |
| `bench.rs` | Benchmarks. |

### Startup

[`scripts/shiny-session`](../../scripts/shiny-session) is the session. It
starts the compositor first, through
[`scripts/liteaura-compositor.sh`](../../scripts/liteaura-compositor.sh):
sway as a kiosk (no bar, no borders, no key bindings, no Xwayland, every
output at scale 1, `liteaura` full screen by rule, the keyboard layout of
`/etc/default/keyboard`; on a T2 Mac in iGPU mode only the boot GPU's card).
sway always gets `--unsupported-gpu`: on NVIDIA's own driver it refuses to
start without it (on every other driver the flag changes nothing), and there
`WLR_NO_HARDWARE_CURSORS=1` keeps the pointer drawn right.
It exports `WAYLAND_DISPLAY`, `SWAYSOCK`, `QT_QPA_PLATFORM=wayland` and
imports them into the user manager, so the server and its plugins find the
compositor. Then it runs `liteaura` under a supervisor that tells a
deliberate quit (status 0) from a crash (non-zero → restart). Status `42` is
the **server-mode switch** (see [remote access](remote-access.md)). sway
stops with the session.

The interface scale stays the shell's own page zoom (Settings › Display), as
it was under Xorg: a fractional compositor scale would make Qt draw at 1x and
sway stretch the picture, which blurs.

The shell resolves `liteaura` via `LITEAURA_BIN`, then `/usr/local/bin/liteaura` /
`/usr/bin/liteaura`, then `PATH`.

### Environment

| Variable | Meaning |
|---|---|
| `LITEAURA_APP_ORIGIN` | URL of the local server (default `http://127.0.0.1:8080`). |
| `LITEAURA_ADFILTER_DIR` | Shared compiled ad-filter cache (per user). |
| `LITEAURA_DATA_DIR` | QtWebEngine profile root. Sessions use `~/.local/share/shiny/liteaura` (per user; two accounts must not share cookies). |
| `LITEAURA_TOUCHPAD` | Override the touchpad device (`/dev/input/eventN`). |
| `LITEAURA_BIN` | Path to the shell binary. |
| `QT_QPA_PLATFORM` | `wayland` (set by the compositor library). |
| `WAYLAND_DISPLAY`, `SWAYSOCK` | The session's sway, for the shell, the server and the plugins. |

### Browser child web views

The Browser plugin's tabs are **not** iframes. Each tab is a web view **item in
the shell's own Qt Quick scene** at the page's true origin (`browse.rs`),
composited by the same renderer as the app's own DOM, so anti-bot challenges
(Cloudflare) pass and the page follows its window frame for frame. Runtime
packages needed for that: `qml6-module-qtquick`, `qml6-module-qtquick-effects`
and `qml6-module-qtwebengine`. Ad blocking runs **in-process**: the server compiles
EasyList/EasyPrivacy into a cache the shell restores, and a
`QWebEngineUrlRequestInterceptor` asks the engine per request. There is no
filter proxy in the page path. The one thing a filter list cannot reach —
YouTube's video ads, which are served from the video's own URL shape — is a
document-start script the shell injects into every frame
(`crates/liteaura/js/youtube-ads.js`); it follows the same shield toggle and is
Linux-shell only.

A second document-start script, `crates/liteaura/js/select-menu.js`, keeps
every page's `<select>` popup closed and draws the options in the page
instead: QtWebEngine 6.8 crashes the whole shell when a native `<select>`
dropdown opens, on X11 (QTBUG-135036, fixed in Qt 6.9.2) and on Wayland
(QtWaylandClient 6.8.2) alike, so one click on
a sign-up form's country list restarted LiteAura. It takes the gestures that
open the popup (a primary mousedown; Space, Enter, F4, Alt+Up/Down), shows a
list in a closed shadow root with keyboard and type-ahead, and fires `input`
and `change` on a pick. The shell's own controls are armed by web/ui
(`useSelectMenu()`, `data-select-menu-armed`) and left to it. Drop the script
once the shell runs on Qt 6.9.2 or newer.

Tooltips (a `title` on any page, the app's or a site's) are WebEngine's Qt
Quick `ToolTip` delegate, which paints the application palette's
`ToolTipBase`/`ToolTipText` with a `Dark` border: Qt's stock yellow on a
light palette. The app sends its theme's colours with
`liteaura:theme:{"tooltipBg","tooltipFg","tooltipBorder"}` (web/js/nativeTooltips.js,
on start and on every theme change); `liteaura_qt_set_tooltip_colors` sets
those three roles and keeps them across the Browser's light/dark palette
swap (`liteaura_qt_set_color_scheme`). The application palette alone is not
enough: the Controls style hands its items the style theme's palette, so the
roles are also set on the scene window's own `palette` (a `QQuickPalette`,
reached as `quickWindow()->property("palette")`), which the tooltip popup
inherits. Only the app view may send it.

The tooltip's shape is LiteAura's own too: WebEngine looks each delegate up
by file name in every `QtWebEngine/ControlsDelegates` folder on the scene
engine's import path, first match wins, so the shell writes one
`ToolTip.qml` (`kToolTipQml`: radius 8, 1 px border in the palette's `Dark`
role, 5/10 px padding, 13 px text, a short fade, 0.7 s delay, 4 s timeout)
to `$XDG_RUNTIME_DIR/liteaura-qml/QtWebEngine/ControlsDelegates/` and puts
that root first on the import path before the scene loads. Every other
delegate still comes from Qt.

The QtWebEngine profile (cookies, local storage, cache) lives under
`data/liteaura/qtwebengine/` (`--data-dir` moves it; storage in `storage/`, HTTP
cache in `cache/`). It is configured **before** the first load: the storage name
first, then the off-the-record flag is cleared, then the paths. Qt refuses those
changes once a profile has been used — it warns about an empty storage name and
switches the profile from off-the-record to disk-based, which can drop the store
the session cookie landed in, i.e. the shell comes up looking signed out. The
same ordering rule applies to `persistentCookiesPolicy` (the kiosk's auto-login
cookie must survive a reload) and to the request interceptor, which has to exist
before the first request.

**View protocol.** The app drives the page views with `window.ipc` messages
prefixed `liteaura:view:` (JSON, parsed in `browse.rs`) and hears back through
`window.__liteauraViewEvent(event)`. Ops: `open`, `navigate`, `setBounds`,
`setVisible`, `setMask`, `back`, `forward`, `reload`, `close`, `focus`, `paste`,
`action`, `runJs`, `snapshot`, plus the page tools below. Events: `load`, `title`, `url`,
`new-window`, `fullscreen`, `context-menu`, `page-js`, `find`, `printed`,
`shortcut`, `snapshot`. The bootstrap script advertises what the shell supports in
`window.__liteauraCaps` (`print`, `viewFind`, `viewZoom`, `viewPrint`,
`viewShortcuts`, `viewSnapshot`); the Browser falls back to page scripts when a flag is missing.

| Op | Fields | Answer |
|---|---|---|
| `find` | `id`, `text`, `backwards`, `caseSensitive` | `find` event `{count, index}` (index 1-based, 0 when none is active). The same text again steps to the next match; empty text ends the find and clears the highlight. |
| `stopFind` | `id` | Same as `find` with empty text. |
| `zoom` | `id`, `factor` (1.0 = 100%), or `level` (percent), or `reset: true` | None. The page zoom sits on top of the interface scale and is kept across navigations; clamped to 25% to 500%. |
| `print` | `id`, `path` | `printed` event `{ok, path, error?}`. Chromium prints the page to a PDF (A4, Letter where the locale measures in inches). An absolute path keeps its folder, a bare name goes to the downloads folder, and an existing file is never overwritten (` (1)` is added). A print for a closed view, or a second one while the first runs, is answered with `ok: false`. |
| `setShortcuts` | `shortcuts: [{keys, action, when?}]` (no `id`) | None. Replaces the key filter's set; without `shortcuts` the defaults come back. |

**Key filter.** While a page view has the keyboard, the app's DOM never sees a
key. An application-wide Qt event filter (`LiteAuraKeyFilter`) therefore
intercepts the registered accelerators, swallows the press and its release, and
sends a `shortcut` event instead: `{action, keys, key, code, ctrlKey, shiftKey,
altKey, metaKey, repeat}` (the DOM fields let the web side replay the key).
Every other key reaches the page. Accelerators are written like `Ctrl+Shift+G`,
`Ctrl+Plus`, `Alt+Print`; `when: "finding"` limits one to a view with a find in
progress. The defaults (`keys::default_bindings`):

| Keys | Action |
|---|---|
| Ctrl+F | `find` |
| Ctrl+G / Ctrl+Shift+G | `find-next` / `find-previous` |
| Escape (only while finding) | `find-close` |
| Ctrl+Plus, Ctrl+Equal (with or without Shift) | `zoom-in` |
| Ctrl+Minus (with or without Shift) | `zoom-out` |
| Ctrl+0 | `zoom-reset` |
| Ctrl+P | `print` |
| Print / Shift+Print / Alt+Print | `screenshot-full` / `screenshot-region` / `screenshot-window` |

The Browser runs its own actions directly and replays any other one as a
`keydown` on the document, so the Screenshot plugin's Print Screen listener
handles a key typed in a page exactly like one typed anywhere else.

**File dialogs.** QtWebEngine does not answer a page's classic
`<input type=file>` by itself — the embedder has to, and the shell deliberately
leaves that to the app: the shell's own picker is `web/js/filePicker.js`, a
compact floating window (the desktop's own title bar, only a close control, and
the Files window's thumbnail grid) outside the tiling and backed by the Files
plugin, so it also works for the shell's own uploads; and
`web/js/webAppSurface.js` shims every web app's file inputs to the same picker.
That keeps one file UI, in the app's theme, instead of a native Qt dialog, and
needs no signal wiring in `liteaura`. Saving is unaffected: app downloads arrive
through `downloadRequested` and are reported back by `appSaves.js`.

---

## `liteaura-mac` (macOS)

A WKWebView shell packaged as `LiteAura.app` by
[`scripts/bundle-app.sh`](../../scripts/bundle-app.sh). The `.app` bundle is
required for macOS to grant microphone/camera access (`getUserMedia` needs
`NSMicrophoneUsageDescription` and a real bundle TCC can key a grant to).

| Module | Role |
|---|---|
| `main.rs` | App + window. |
| `browse.rs` | Child web views (WBWebView). |
| `touchbar.rs` | macOS (`liteaura-mac`): native `NSTouchBar`; buttons evaluate `touchbar:action`. Linux (`liteaura`): draws the app's Touch Bar page on the T2 panel and feeds it touches and Fn. |
| `display.rs` | Display scale. |
| `config.rs` | CLI/env config. |

Flags/env: `LITEAURA_TOUCHBAR=0` or `--no-touchbar` disables the bar. macOS has
native multi-touch gestures, so it does not use the evdev reader.

---

## Server mode

[`shiny-server-mode`](../../crates/shiny-server-mode) is the kiosk window shown
while Iroh server mode is on: it displays the link + controls and exits 0 on
Stop. [`scripts/shiny-session`](../../scripts/shiny-session) supervises the
swap.

---

## Per-user session

[`scripts/shiny-session`](../../scripts/shiny-session) is the per-user kiosk
launcher (installed by
[`scripts/install-linux-session.sh`](../../scripts/install-linux-session.sh);
started by `shiny-kiosk@<user>.service` in the default [greeter](kiosk-greeter.md)
install, or by LightDM's Wayland session entry):

1. Starts the compositor (sway, see Startup above) and exports its socket.
2. Writes `SERVER_PORT` (`8080 + uid − 1000`) to `~/.config/shiny/env`.
3. Starts the per-user `shiny.service` and the speech sidecars.
4. Waits (up to ~30 s) for `/api/voice/languages` to answer.
5. Auto-logs-in the kiosk with the loopback session token (or opens the plain
   URL if the token file is missing).
6. Loops between `liteaura` and the server-mode window; sway stops when the
   session ends.

Exit codes in that loop: `42` is the server-mode switch, `43` is a **sign-out**
(the app posts `liteaura:logout`; the supervisor exits 0 so the seat returns to
the login screen), `0` is a deliberate quit (`Alt`+`Q`, same result), and a
**signal death** (`≥128`: 139 SIGSEGV, 134 SIGABRT) is a crash. Each iteration
logs the status it got. A crash is retried up to three times, 2 s apart, with
the counter reset once the shell has stayed up for a minute — a shell crash
must not cost a full re-login, but a crash loop ends the session rather than
spinning. Every other status ends the session, which is why the login screen
appears when the shell dies in a way this policy does not retry.

---

## Related

- [Remote access](remote-access.md)
- [Display & input](../host/display-input.md) (scale, Touch Bar, gestures)
- [Multi-user Linux](multi-user-linux.md)
- [T2 Mac](t2-mac.md)

## Acceptance checks after internal refactors

Run these only in a user-arranged maintenance session; never restart the live
kiosk from its Terminal plugin. Automated tests use scratch state instead.

- Sign in through the greeter, reload, switch server mode and return, then log
  out. Verify token rotation, durable cookies, exit codes 0/42/43 and the existing
  crash-retry policy still behave as documented.
- Restore a saved workspace; exercise tiling, columns, floating windows,
  fullscreen, keyboard shortcuts, gestures and display scale. Verify themes,
  locale changes, clipboard and the virtual keyboard.
- Open every bundled plugin. Confirm Browser child views, shields, downloads and
  incognito; Terminal resize, output replay and reconnect; Files navigation; and
  save/open/export in Word, Calc, Impress, PDF, Image and Studio.
- Check Mail, Calendar, Calculator, Radio, YouTube, Traveler and Updates, including
  their agent tools. Focus each plugin and verify other plugins' tools stay
  excluded. Check plugin install/replace/remove using a disposable fixture.
- Exercise typed and spoken chat, stop/barge-in, conversation restoration and
  optional provider failures. Verify the established Whisper/Vosk fallback.
- Confirm audio, network, Bluetooth, battery, power and backlight controls on
  supported hardware. Confirm unavailable services hide their panels. Check
  remote access with host mutations refused.
- During an arranged shutdown, verify bounded server exit and clean restart;
  detached voice daemons must survive as before. Confirm saved documents,
  preferences, identity and plugin activation survive the upgrade.

Record hardware-dependent results explicitly; compilation and mocked tests do not
claim these physical-session checks have passed.

For the Flow interface, also check all five themes, both icon sets, custom fonts
and accents, interface scaling, window corners at 0/32 px, transparency, blur,
shadows and HUD placement. Test Settings in a narrow tile and wide window, every
section and direct section shortcut, long translations and RTL. Toggle dependent
voice/provider fields rapidly; reopen a dialog during its exit; check keyboard
focus and reduced motion. Menus must stay usable over Browser child views.
Typing, playback, terminal output and editor selection must remain stable while
surrounding controls change. Check frame pacing on the actual kiosk; the virtual
display acceptance run verifies behavior rather than hardware performance.
