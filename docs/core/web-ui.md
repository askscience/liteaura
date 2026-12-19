# Web UI

The frontend is a **no-build ES-module app** served from `web/`. There is no
bundler: [`web/index.html`](../../web/index.html) loads the shell CSS, a
synchronous theme bootstrap, and then the module graph under
[`web/js/`](../../web/js). Static shell assets are served with
`Cache-Control: no-cache` (revalidated, 304 when unchanged), so a server
restart or source edit is picked up on the next reload. API and SSE responses
stay `no-store`.

---

## Boot sequence

1. **Theme bootstrap** (inline script in `index.html`) reads the stored theme
   from `localStorage` (`ui.theme.name`), validates it against the cached theme
   index, sets `data-theme` on `<html>`, and points `#theme-tokens` /
   `#theme-components` at the right CSS — before first paint, to avoid a flash.
   [`early-i18n.js`](../../web/js/early-i18n.js) tags the same element with the
   stored interface language (`lang`, `data-locale`, `dir`) in the same pass.
2. The **boot splash** (`#boot-screen`) is painted; `web/js/bootScreen.js` fades
   it once the app or the sign-in screen is ready. A 15 s timeout is the safety
   net.
3. `web/js/app.js` (module entry) boots: interface language
   (`initI18n()` — see [interface language](i18n.md)), session/auth,
   preferences, theme loader, UI library, then the desktop shell.
4. `web/js/bootScreen.js`, `web/js/session.js` and `web/js/auth.js` decide
   between the **sign-in screen** and the desktop.
5. Active plugins are loaded dynamically (see below) and their window surfaces
   mounted.


---

## Module map (`web/js/`)

The shell is split by concern. Grouped:

### Language

| Module | Role |
|---|---|
| `i18n.js` | Translation runtime: `web/i18n/*.json` catalogs, `t()`/`tp()`, `data-i18n*`, `<html lang>`/`dir`, `locale:change`. See [interface language](i18n.md). |
| `early-i18n.js` | Tags `<html>` with the stored interface language before first paint. |

### Desktop & windows

| Module | Role |
|---|---|
| `desktop.js` | Desktop model: workspaces, layout, persistence, focus mode. |
| `tiles.js` | Tile grid, window chrome creation, `ensureWindowChrome`, the eye button, glow wiring. |
| `fullscreen.js`, `fullscreenBubble.js` | Fullscreen handoff and the glass exit bubble. |
| `overview.js` | Window overview (all open windows, live). |
| `launcher.js` | Plugin/app grid launcher; its search field also shows the desktop search's results (files, notes...), see [desktop-search.md](desktop-search.md). |
| `viewport.js` | Viewport/scale handling. |
| `gestures.js` | Maps `trackpad:gesture` events onto the desktop. |
| `contextMenu.js` | The single right-click menu engine. |
| `linkRouter.js` | Kiosk link routing: sends external link clicks to the chosen link-handler plugin (see below). |
| `menuState.js` | Shared menu state helpers. |
| `menuFactory.js` | The shared HUD-popup lifecycle (build once, open/close, outside click, Escape, placement). |
| `nativeOccluders.js` | Core HTML that must stay above a native page: the occluder registry, `setMask` rects and the visibility watcher (see [desktop.md](desktop.md#native-pages-and-masks)). |
| `eventBus.js` | The page's single live stream (`GET /api/events`): modules `subscribe(topic, onEvent, onState)` and every topic (HUD panels, `craft:<app>`) rides one connection, because Chromium allows six HTTP/1.1 connections per origin. Reconnects by itself. |
| `hudStream.js` | A top-bar chip's topic on `eventBus.js` plus a `status` poll while the bus is down. |
| `pluginNotify.js` | Notifications plugin processes push (`notify` topic, `POST /api/notify`): dedupes by key (`pluginNotifyModel.js`), offers each to the plugin's top-bar module as a cancelable `plugin:notify` event, else shows it with `notify()`, ringing alarms and timers (`notifySounds.js`); a click (banner or notification center) opens the plugin with `plugin:focus` `{ name, ...args }`. See [process-plugins.md](../plugins/process-plugins.md#host-calls-push-notifications). |
| `notificationCenter.js`, `notificationCenterModel.js` | The notification history behind the top-bar bell: records every `notify()` (`app:notification-posted`), opens a notification's target (`onOpen`, `action`, `plugin` + `open`, `core` + `section`) from a banner or a row, Do not disturb. See [desktop.md](desktop.md#notification-center). |
| `officeMenu.js` | Shared document-menu footer and date label for Calc/Impress/Word/PDF. |

### HUD & host panels

| Module | Role |
|---|---|
| `hudLeft.js` | Clock + weather, left HUD. |
| `clockMenu.js`, `clockShared.js` | The clock chip's popover: the time at the located place, a month of the Calendar plugin's events, and the Clock plugin's next alarm (`GET /api/clock/next`, on open, every 5 minutes and from `clock:next`; the chip shows a dot while an alarm is due within a day). Each part is left out when its plugin is not installed. |
| `hudPlugins.js` | Plugin tray, a dock: the plugins kept in the bar (`hud.pinned`), then the open windows of the others; lights the focused plugins' underline. |
| `hudDock.js` | The split top bar's lower half: moves the voice bar (as the dock's first icon), the plugin tray and the Plugins button into `#hud-dock` on the bottom edge while `bar_position` is `split`, and back into the bar for every other position. |
| `hudWindowMenu.js` | The split top bar's window menu: the focused window's icon and name at the start of the top half, and a menu read from its window bar (sections, search, actions, folded ones included) plus Full screen and Close; or, with `window_menu: 'menubar'`, a Mac-style row of menus (name, Sections, each action, More). |
| `hudAudio.js`, `audioMenu.js`, `audioShared.js` | Sound chip + menu. |
| `hudBluetooth.js`, `bluetoothMenu.js`, `bluetoothShared.js` | Bluetooth chip + menu. |
| `hudBattery.js`, `batteryMenu.js`, `batteryShared.js` | Battery chip + power quick menu. |
| `hudNetwork.js`, `networkMenu.js` | Network chip + menu. |
| `powerMenu.js`, `powerShared.js` | Power actions. |
| `hudChipsShared.js` | Shared chip rendering. |
| `hudMenuShared.js` | Shared anatomy of the Sound, Network, Bluetooth and Battery menus (`.hud-menu-*`: the hero with the state as one big value, mono labels, 40px rows with a check, slider rows). |
| `display.js` | Interface scale control. |

### Chat, voice, agent

| Module | Role |
|---|---|
| `agent.js` | Drives `/api/agent` (JSON + SSE), renders replies, answers the terminal `approval` event. |
| `chatHistory.js` | Conversation list + message bubbles. |
| `voice.js`, `transcriptGuard.js`, `textInput.js`, `sphere.js` | Voice bar, STT/TTS wiring, the compose chat panel (pending wheel + live step line, "Thinking" fold, image/song blocks, the terminal command approval card, close), the sphere. |
| `dockStep.js`, `voiceDots.js`, `voiceDotGlyphs.js`, `toolIcons.js` | The assistant's steps and the voice bar: `dockStep.js` broadcasts each step, with its tool, as `agent:step` (nothing is painted; the old text bubble above the voice bar is gone), the bar's dot grid that follows the audio and the tools (four effects, also mounted as the Settings preview), its dot-matrix tool marks, and the tool → catalogue-icon map the tool cards use. |
| `toolCards.js` | One card per finished tool call, by family (mail, files, calendar…); the `builder` family shows the plugin builder's steps: what was created or edited, the errors of a check or a build with their file and line, the installed plugin with its open arrow. |
| `pluginConsole.js` | Reports the errors of plugin windows (a module that fails to load, an exception or rejected promise from a file under `/plugins/<name>/`) to `POST /api/plugins/dev/console`, where the plugin builder reads them. |
| `askCards.js` | The cards the assistant waits on: a question, a plan to approve, a choice between options (`ask` events, answered through `/api/agent/answer`); the same renderer rebuilds them from the stored `ask` rows. |
| `thinkToggle.js` | Chat head's brain button + voice-bar menu entry: reasoning off or back to the last level (the same `ai.think` preference as Settings › Assistant › Thinking, which picks off, low, medium or high), gated by the model's capability (`GET /api/ai/thinking`). |
| `artifacts.js`, `artifactStore.js` | Artifact cards + dock. |
| `files.js` | `saveOrDownload` / `openWithPlugin` desktop integration. |
| `api.js`, `auth.js`, `session.js` | Fetch wrapper, auth, session bootstrap. |
| `gate.js`, `lockScreen.js` | The sign-in / lock stage (clock, weather, motion, per-profile look) and the lock screen ([desktop.md](desktop.md#sign-in-and-lock-screen)). |

### Settings & plugins

| Module | Role |
|---|---|
| `settingsWindow.js`, `preferences.js` | Settings window (section rail, panel stage, live manifest) + per-user preferences. |
| `pluginsWindow.js`, `activePlugins.js`, `pluginIcon.js` | Plugin manager as a software centre (Explore / Installed / Updates, app pages with screenshots and what changed), active set, icon resolution (theme icon → `icon.svg` → `icon.png`). |
| `pluginName.js` | A plugin's name on screen: a proper noun, the same in every language and place (dock, launcher, search, window titles, menus); its id with a capital, or its usual spelling (PDF). |
| `craftStore.js` | Craft App Suite catalog + the background updater (install/update via `/api/plugins/store`, including an install still missing its AI control); also toggles an app's AI control (its MCP server). |
| `webAppSurface.js` | Window surface for a framed plugin (`kind = "web"` or `"hybrid"`): the iframe that hosts its static site, the `shiny:context` hand-off (the LiteAura interface language and theme, with `color-scheme` so `prefers-color-scheme` follows), plus the page half of live AI control (detects `window[<app>].request` — looking again every 250 ms for up to two minutes after `load`, since a Craft app defines it only once its WebAssembly has started — and answers the core's control-channel proxy) and the file-input shim that gives every app's Open… the shell's picker. |
| `filePicker.js` | The shell's file picker: a compact **floating window** (`ui/floating`: the desktop's own title bar with only close, outside the tiling) browsing the user's home through the Files plugin: a pill path bar (up, then a home/folder breadcrumb that scrolls), a borderless thumbnail grid (`/api/files/thumb`, video stills from `/api/files/video-frame`, folders first, names clamped to two lines) and a footer naming the pick with icon+label Cancel/Open. Its styles are self-contained (`file-picker-*` in `css/plugins.css`): on a phone it is a bottom sheet with a grabber and no title bar, on the wearable face a full-screen panel kept inside the round screen's inscribed circle (two columns, icon-only round actions). Returns picked entries, or real `File` objects for the caller's realm. Used by `files.js`; `installFileInputShim(realm)` points every `<input type=file>` at it — the app's own window (installed in `app.js`) and each web app's frame — covering `click()`/`showPicker()` and direct or `<label>` clicks, so no plugin ever opens the engine's Qt dialog. An input marked `data-native-picker` keeps the engine dialog (the fallback when the Files plugin is not answering). A remote screen (Tailscale, the LAN, a public link; `isRemoteSession()` in `api.js`, the tab-only token) keeps the browser's own dialog for file picks, so an upload takes files from that device; the folder mode stays the shell's picker, since folders are the machine's. `pickPaths({ folder: true })` is the folder mode: only folders listed, the action reads "Use this folder" and returns the folder being browsed; `pickFolder()` wraps it and resolves a home-relative path (`''` for the home itself), `undefined` on cancel, `null` with no picker. Music's and Videos' folder settings use it. |
| `printDialog.js` | The shell's one print dialog, used by every window that prints (Browser and PDF today; Word, Photos, Files and Mail next). A **floating window** like the file picker: the first page's preview (pdf.js, with page arrows for longer documents) beside the choices — printer with its state or problem (`printerStatus`: "Out of paper", "Offline", "Ink is low"...), copies, all or some pages, colour or black & white (only when the printer has colour), paper (the server's `media_options` names), both sides (only with a duplex unit) — and a footer with the page count and icon+label Cancel/Print. On a phone it is a bottom sheet with the page on top. `openPrintDialog({ title, source, preview, onSavePdf })`: `source` is `{ path }` (a file in the home, sent with `POST /api/print`) or `{ blob, type }` (sent with `POST /api/print/document`); `preview` an API path to a PDF (a spooled page); `onSavePdf` adds "Save as PDF" as a destination. Resolves `{ job, printer }`, `{ saved: true }` or `null`. With no printers it says to add one in Scan & Print; without CUPS that printing is not available. The last printer used is remembered (`print.lastPrinter`). `spoolPath()` and `listPrinters()` wrap the matching routes ([api/print.md](../api/print.md)). Styles: `print-*` in `css/plugins.css`. Plugins import it lazily (`import('../../js/printDialog.js')`) so an older host falls back instead of failing to load. |
| `nativeTooltips.js` | Tooltips (`title`) in the theme: under LiteAura they are Qt Quick tooltips drawn by the shell, in Qt's stock yellow by default. On start and on `theme:change`/`appearance:change` it resolves the theme's opaque colours (`--surface-strong` over `--bg`, `--text`, `--glass-border`) through a 1-pixel canvas and posts `liteaura:theme:{tooltipBg, tooltipFg, tooltipBorder}`; the shell sets them in the application palette. Nothing without `window.ipc`. |
| `appSaves.js` | Follows the shell's `shiny:file-saved` reports — a web app saved through the browser APIs inside its iframe — and turns them into the toast with the real path plus the `files:external` refresh the Files window listens for. |
| `appearance.js` | Accent/gradient/theme. |
| `userProfiles.js` | Profile/persona. |
| `coreWindows.js` | Built-in windows (Settings, Plugins, Chats). |
| `fonts.js` | Installed-font picker. |
| `insights/` | Destination insight cards. |
| `touchbar.js`, `touchbarShared.js` | Touch Bar action vocabulary. |
| `gps.js`, `travelerLink.js` | The position service (device, computer GPS, hand-set) and the hand-offs to the Traveler window. |
| `keyboard.js` | Virtual keyboard (chrome). |
| `background.js` | Desktop background. |
| `bootScreen.js` | Boot splash. |

---

## The UI component library (`web/ui/`)

Plugins reuse the theme-agnostic component library for controls. Plugin-specific
CSS may arrange domain content; shared styling and motion remain in core:

| File | Role |
|---|---|
| `index.js` | Public re-exports (`icon`, `button`, `card`, `notify`, `setTileGlow`, …). |
| `theme-loader.js` | Loads the theme manifest/tokens/components and swaps them live. |
| `appearance.js` | Accent + gradient; dispatches `appearance:change`. |
| `icon.js` | Resolves an icon name via active icon set → theme override → base catalog. |
| `reveal.js` | Reveal-on-scroll helper. |
| `motion.js` | Finite, interruptible control motion (Flow, below). |
| `motionStyle.js` | The user's motion language: window, menu, list and card entrances/exits, decoded labels, rolling numbers, springs as `linear()` easings. |
| `motion.css` | The CSS half of the motion language: press feedback, active-window treatment, spoken words, voice-bar state label, depth aura, theme view transitions. |
| `components/editorial.js` | The editorial window language: `eyebrow()` (mono label), `metaLine()` (mono `A · B · C`), `largeTitle({ title, meta, scroller })` (the large title that hands over to the window bar on scroll via `--sc` on the `.tile`), `hairlineList()` / `hairlineRow()`. `button({ arrow: true })` adds the trailing → pill arrow. |
| `themeTransition.js` | `switchTheme(name, { origin })` / `nextTheme()`: a theme change through a view transition. |
| `components/button.js`, `field.js`, `card.js`, `overlay.js`, `feedback.js`, `data.js` | The `.ui-*` primitives. |
| `components/composites.js` | Higher-level composites (e.g. the artifact panel). |
| `components/notifications.js` | GNOME-style banners; clickable when they carry a target (`plugin`/`open`, `action`, `onOpen`, `core`), Do not disturb (`setDoNotDisturb`), recording quiet mode (`setQuiet`). |
| `components/glow.js` | The ambient window glow. |

See [themes & icons](themes-icons.md) for theming and icon resolution, and
[plugin authoring](../plugins/authoring.md) for the window-surface contract.

`field.js`'s `select()` deliberately never opens the platform popup. QtWebEngine 6.8
crashes the whole shell as soon as a native `<select>` dropdown opens: on X11 a SIGSEGV
in `QXcbWindow::handleNativeEvent` mid-teardown of the popup's native window, on Wayland
a segfault in QtWaylandClient 6.8.2 as the popup opens — which is what made choosing a theme or an icon set in Settings → Appearance
restart the kiosk. The component keeps the styled `<select>` as the closed field
and draws the open list itself (`.ui-select-menu`, an in-page popover). `selectControl()` returns the same shared control without a wrapper for
compact toolbars. Legacy raw selects can be armed with `useSelectMenu(el)`, but
new plugin controls should use the shared factories. The upstream fix is in Qt 6.9.2 (QTBUG-135036). Web pages in the Browser get the same treatment from the shell itself
(`crates/liteaura/js/select-menu.js`, see docs/deployment/kiosk-shell.md).

---

## Loading a plugin window

Core dynamically imports each active plugin's `web/plugin.js` from
`/plugins/<name>/plugin.js`. The default export is the window surface:

```js
export default {
  name: 'word',
  mount: mountWordTile,      // returns the window element (or null)
  unmount: unmountWordTile,
  getElement: getWordTileElement,
  wireEvents: wireWordEvents,
  contextMenu: wordContextMenu,   // optional right-click entries
};
```

`mount()` returns a `section.tile <name>-tile` carrying `data-plugin="<name>"`;
core tiles it, applies focus/fullscreen, and calls `unmount()` on window close,
deactivation or uninstall.
Window styles live in core's `web/css/tiles.css`, keyed by the plugin's class
prefix.

> **Development gotcha:** the app serves the **installed** copy at
> `data/plugins/<name>/web/`, not `plugins/<name>/web/`. Copy (or reinstall)
> after editing, or the browser keeps loading the stale file.

---

## Link routing (kiosk)

Page popups stay inside the kiosk. A window request with a real size (sign-in
and OAuth consent popups) opens as a `WebEngineView` popup layered over the
page, sharing the page's profile and keeping `window.opener`: the account flow
can post its result back to the page that opened it and close itself, which is
what Google's `gsi/transform` shim needs. Un-sized `target="_blank"` requests
are still never handed to the OS browser, so app-drawn links (`target="_blank"`
anchors from markdown, document previews, mail, help text) used to be dead: the
popup request came back as a `new-window` event for the `main` view and matched
no browser tab. `web/js/linkRouter.js`
now intercepts those clicks first: `initLinkRouter()` (called from `app.js`,
kiosk-only) installs one delegated click listener, and every external `http(s)`
link is handed to the user's **link handler** — the `browser` plugin by default,
or any installed plugin that declares the `open-urls` capability (Settings →
Browser → Links, preference `link.plugin`).

The hand-off mirrors the Files integration: core activates the target, reveals
its window (raised, not focused), sets `window.__pendingUrlOpen` and dispatches
`url:open` `{ plugin, url }`; the plugin registers with `onOpenUrl(plugin,
handler)` from its `wireEvents`. Same-origin, `#`, relative and `mailto:` clicks
keep their default behaviour, and in a normal desktop browser the router is
inert (there the anchor's own `target="_blank"` is the right behaviour). Mail's
HTML messages render in a sandboxed frame that cannot reach the app, so their
frame carries a click bridge of its own (see `plugins/mail/web/plugin.js`).

---

## CSS

Global shell styles live in `web/css/` (`app.css`, `tiles.css`, `sphere.css`,
`fullscreen.css`, `overview.css`, `keyboard.css`,
`settings.css`, `plugins.css`, `text-input.css`, `background.css`,
`boot.css`). Tokens come from the active theme (see
[themes & icons](themes-icons.md)). Vendored third-party assets sit in
`web/vendor/` (`pdfjs/`, `vosk-browser/`).

---

## No-build rationale

The module graph is plain ES modules with relative imports so the same tree
works under `liteaura`/`liteaura-mac` and in any browser, and plugins can import the
UI library relative to their own served location. There is no transpile step to
keep in sync with the server.

## Module and resource ownership

### Flow: shared layout and motion

`web/ui/flow.css` loads after theme app overrides. It defines shared interaction
structure while consuming the active theme's colors and shape tokens. The core
tokens in `ui.css` are `--motion-feedback` (120 ms), `--motion-reveal` (200 ms),
`--motion-connect` (280 ms), and `--motion-ease`. Themes may override these roles;
plugins consume them rather than define independent timings. Existing window
radius, opacity, blur, shadow, title height, font, icon and accent settings remain
authoritative. On top of these roles sits one appearance preference, the motion
language (below).

The [component inventory and responsive contract](ui-components.md) documents
all shared controls, font policy and browser verification.

The public UI entry point exports `controlGrid`, `controlCard`, `controlGroup`,
`segmented`, and `controlButton`. `controlButton()` is an unskinned button for
domain-specific layouts; ordinary actions use `button()`/`iconButton()`. First-party
plugin button builders use the shared factories. Editors, terminal rendering,
media, musical timing, and canvases retain their domain behavior.

`transition`, `enterSurface`, `revealRegion`, `disposeMotion`, `motionDuration`,
and `reducedMotion` own finite transitions. Replacement cancels old completion;
reduced motion completes pending state changes; a bounded fallback handles an
occluded renderer. Final styles belong to CSS, not a retained animation. Call
`disposeMotion(root)` on unmount and dispose `segmented().destroy()` with its
owner. Only animate small controls, selection indicators and reveal regions;
do not animate streaming content, large editor surfaces or window dragging.

### Motion languages

Settings → Appearance → **Motion** picks how the whole interface moves. The choice
is `motion` in the window-surface preference (`desktop.surface`, default
`kinetic`), published by `preferences.js` as `<html data-motion>`; nothing is
stored per plugin.

| Language | Windows | Menus & popovers | Lists, cards | Theme change |
|---|---|---|---|---|
| `kinetic` (default) | rise behind a curtain (clip-path, cinematic ease); title letters rise from their line; leave by rolling up | unroll from the chip, rows rise in a cascade | rows wiped in left to right; big numbers roll up | the new theme rises like a curtain |
| `fluid` | grow out of their tray icon on a spring with a little bounce, and fall back into it | stretch out of the chip on the spring | rows spring up | a circle opens from where it was asked |
| `depth` | arrive from depth out of a blur while the other windows step back; leave into depth | tilt up into place in perspective | rows settle out of a blur | the old desk recedes, the new one arrives |

`web/ui/motionStyle.js` is the one place these motions live, exported from
`web/ui/index.js` for core and plugins alike:

- `windowEnter(el, { from, others })` / `windowExit(el, { to, done })` — `tiles.js`
  plays them when a window opens (not the boot restore) and before it is torn
  down on close; `from`/`to` is the tray button's box.
- `surfaceEnter(el, anchor)` / `surfaceExit(el, { done })` — every HUD menu built
  with `menuFactory.js`.
- `listReveal(nodes)` — a list or grid that has just loaded (Mail rows, Files
  items).
- `cardEnter(el)` / `cardExit(el, { done })` — a live tool card in the chat, toasts.
- `decodeText(el, text)` — letters cycle through glyphs and settle left to right
  (the voice bar's state label); `rollNumber(el)` — a number counts up to its
  value (`[data-roll]` in a card).

Entrances animate towards the element's own styles and leave nothing behind;
exits hold their last frame only until `done` has hidden or removed the element.
Every helper is a no-op with reduced motion, and a watchdog settles an animation
an occluded renderer never paints. The springs are damped springs sampled into
CSS `linear()` easings and published as `--spring-bouncy|snappy|soft` (+ `-d`
durations) by `shellMotion.js`, so CSS transitions share the same curves.

`web/ui/motion.css` (loaded after `flow.css`) holds the static half: press
feedback (a squash that springs back in fluid), the active window (its mono
title at full strength in kinetic while the others dim, the others a step
back in depth), the spoken
words rising as they are said, the voice bar's state label, depth's accent aura
(`#motion-aura`, following `<html data-voice>`) and pointer parallax, and the
three theme view transitions (`<html data-vt>` while one runs).

Settings has 13 section IDs, plus Users for administrators only (Touch Bar appears only on hosts that
expose one; Users is added after Account when `/api/users/me` says the person is in `sudo`; Search, Mouse & touchpad and Keyboard follow Desktop) and direct navigation. The surface follows the Installer's
three-column grammar: a numbered section rail, the active panel on the middle
stage, and a live "at a glance" manifest, in the editorial window language
(`web/css/settings.css`): the window bar carries a mono "SETTINGS" name and one
mono "Saved automatically" status; the rail is flat (a mono number and the label
per row, the active row on the grey `--ed-pill`, no icon discs); each panel opens
with a mono "02 / 10" kicker over a large display title and a one-line
description; the manifest is mono key/value rows on hairlines; the footer is a
mono status line. Switching section cascades the panel's head and controls in
with `listReveal()`. As the **window** narrows, the manifest folds away first,
then the rail becomes a horizontal strip, then a label-only strip. Shared
control cards sit in groups defined by existing translated headings; the grid
gains a second column when the panel stage itself is wide enough. Provider, voice
engine and backdrop options reveal inside their owning card. Locale rerenders
continue to dispose previous section resources. Visible labels reuse existing
translation catalogs; new UI text must use `t()`/`tp()` keys.

Shared modal and sheet APIs retain `el`, `card`, `open`, `close`, and `isOpen`;
modal also retains `body`. Both add `destroy()` for owner teardown and accept an
optional translated `label` and `removeOnClose` for one-shot surfaces. They trap keyboard focus, restore it on dismissal,
and preserve background inert state for nested dialogs. Reopening during an exit
cannot be hidden by an earlier completion.

Public import paths remain unchanged. `settingsWindow.js` owns the window and
navigation while `settings/` contains section factories and shared controls.
`desktop.js` forwards the existing desktop API to `desktop/workspaces.js`;
`desktop/layout.js` renders geometry and splits, and `desktop/interactions.js`
handles floating-window pointer operations. `voice.js` forwards to recognition
orchestration in `voice/`, alongside capture conversion, wake matching and playback.

`createResources()` owns listeners, timers and abort controllers for a mount. It
disposes them once in reverse order and immediately cleans up resources registered
after disposal. Settings replaces its section resources on locale changes, so
polls and listeners cannot accumulate across rerenders. Existing theme tokens,
translation keys, preference formats and plugin window contracts remain intact.

Playback releases audio object URLs on completion, error and cancellation, aborts
cancelled synthesis requests, and releases microphones granted after barge-in
monitoring has already been cancelled.
