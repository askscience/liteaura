# Desktop (window manager)

Shiny's desktop is a Hyprland-style window manager that runs entirely in the
browser. `web/js/desktop.js` exposes the stable API; `web/js/desktop/workspaces.js` owns the *state* — workspaces, focus, fullscreen
and the tiling layout — while `web/js/tiles.js` owns the *DOM*: it mounts one
tile window per plugin surface and asks `desktop.js` how to arrange them. The
two are deliberately separate: layout math never touches plugin markup, and
plugin markup never decides where it goes.

The desktop is scoped per traveler (see [web-ui.md](web-ui.md) and
`web/js/preferences.js`): with `session.remember` on, workspaces, focus,
fullscreen and floating-window geometry are all restored per account; with it
off (the default) a sign-in starts fresh — see [Preferences](#preferences). On
a phone-shaped screen, including touch landscape
(`MOBILE_QUERY`) the whole workspace system stands down and the
desktop becomes a single column of windows — a *view* over the stored
arrangement, never a rewrite of it.

## Module map

| Module | Role |
|---|---|
| `web/js/desktop.js` | Workspaces, focus, fullscreen, layout engine, keybindings, workspace bar |
| `web/js/tiles.js` | Plugin-window DOM, core windows, window chrome, catalogs |
| `web/js/fullscreen.js` | Real (browser) fullscreen, dedicated workspace, chrome reveal |
| `web/js/fullscreenBubble.js` | Top-bar bubble for a fullscreen window (close / exit) |
| `web/js/coreWindows.js` | Registry of built-in windows (`settings`, `plugins`) |
| `web/js/overview.js` | Window overview: a grid of the open windows (three-finger swipe up); on a phone, the switcher's 3D carousel |
| `web/js/overviewGrid.js` | The overview's card geometry (grid, phone carousel, card swipes) and per-motion easing (pure, tested) |
| `web/js/launcher.js` | Full-screen plugin launcher (three-finger swipe down) |
| `web/js/gestures.js` | Trackpad gesture → desktop action vocabulary |
| `web/js/gestureTransition.js` | Progress-driven transitions: commit/rollback decision, settle animation |
| `web/js/desktop/workspaceSlide.js` | Workspace carousel (finger-driven and discrete switches) |
| `web/js/contextMenu.js` | Right-click / long-press menus and the popup engine. On a touch screen only one finger held still opens a menu: while two or more fingers are down (a pinch or a two-finger pan in a map, a game, a photo) and for 600 ms after they lift, every `contextmenu` event is dropped |
| `web/js/nativeOccluders.js` | Core HTML surfaces that must punch through a native page's mask |
| `web/js/viewport.js` | Breakpoint queries (phone / mobile portrait and landscape) |
| `web/js/phoneShell.js` | Phone: home screen, the bottom bar (home, switcher, chat and voice by gesture), Back goes home |
| `web/js/controlCenter.js` | Phone: the host status chips and bar actions in a sheet |
| `web/js/wearable.js` | The wearable face: clock over the full-screen dot grid, no windows, always listening for the wake word |
| `web/js/widgets/widgetHost.js` | Desktop widgets under the windows and on the phone home, see [widgets.md](widgets.md) |
| `web/js/preferences.js` | Per-user storage for all of the above |

## Wearable face

Settings → Desktop → **Wearable** (`ui.wearable`, per user, server-backed;
`getWearable` / `setWearable` in `preferences.js`) replaces the whole desktop
with a face meant for a watch, on any screen — desktop, phone or watch.
`wearable.js` owns it:

- **The face.** The user's wallpaper (`#background`) under the voice bar's dot
  grid stretched over the screen — `mountVoiceDots(host, { face: true })`:
  dots sized to the screen, semi-transparent, faded by a circular vignette
  inscribed in the screen, a tool's mark drawn in blocks of dots. It is the
  same renderer, signal and effect (`orb_effect`, `orb_react`) as the voice bar.
  On top: the time large, the date small under it and the weather, from
  `hudLeft.js` (`getWeatherState`, `weather:update`) and `clockShared.js`.
- **No windows.** `html[data-wearable]` hides `#app` and every body-level piece
  of the desktop (`css/wearable.css`): windows keep running hidden, so plugins
  work in the background; the Browser keeps its native pages off screen
  (`wearable-active` on `<body>`). Trackpad gestures and the workspace
  shortcuts are ignored. Dialogs, toasts and the lock screen stay above.
- **The assistant is told.** `getDesktopSnapshot()` sends `wearable: true` with
  no windows and no focus scope; the server swaps the desktop block for
  `WEARABLE_BLOCK` (no `show_plugin`, no window talk, short spoken replies).
- **Always listening.** Whenever the voice state returns to idle (and every
  5 s as a safety net) the wake listener is armed again — not while a turn
  runs, a reply plays, the keyboard is open or the screen is locked; a
  microphone that will not open is retried with a back-off up to a minute. A
  tap on the face listens once.
- **Settings.** One icon button opens a panel made for a round face: it
  covers the face and keeps its content inside the inscribed circle (70% of
  the short side). The wallpapers are a row of round swatches
  (`BACKGROUND_PRESETS`, `uploadBackground` from `background.js`); the AI
  model (`loadAiModelChoices` from `settings/assistant.js`), the theme and the
  animation (`orbEffectOptions` from `voiceDots.js`) are rows that step to the
  next choice on a tap — no menus; two icons close it or leave the face. The
  same helpers Settings → Appearance and Assistant use.

## Phone shell

On a phone the desktop reads like a mobile OS. Everything is a *view*: the
stored desktop preferences are never rewritten, and they come back with the
screen.

- **Effective preferences** — `effectiveImmersive()` and `effectiveLauncher()`
  (`preferences.js`) put the bar on top in the rail style — which
  `css/mobile.css` lays flat on the edge, no rounding and no gap under it —
  unscaled and never hiding, and the launcher in its grid style.
  `<html data-mobile="1">` marks the layout (`MOBILE_QUERY`); the matching
  Settings rows rest (`.settings-desktop-only`).
- **Status bar and control centre** — the top bar keeps time, weather and the
  control button; the app icons are not there (the home screen opens apps,
  the switcher moves between them). The host's status chips and the bar
  actions move, as the same `#hud-top` node, into a sheet that unfolds from
  the bar (`controlCenter.js`).
- **One window at a time** — windows fill the screen from the status bar to
  the bottom bar (`tile-grid--phone`, `css/mobile.css`). `showPhoneWindow()`,
  `showPhoneHome()` and `stepPhoneWindow()` (`tiles.js`) drive it, and
  `<html data-phone-home="1">` marks the home screen.
- **Home** — with no window on screen the launcher is the home screen; it
  stays up until a window takes the screen (`data-launcher-home`). It has
  the search on top, fixed, and two pages side by side that a swipe turns
  (`buildPhoneHome` in `launcher.js`, `.lp-*` in `css/mobile.css`): **Home**,
  only the user's widgets (recent files are Files' Recent widget, there if
  added; with no widget the page offers *Add widgets*, which opens the list),
  and **Apps**, every plugin's icon; two
  dots under them say which page shows (and turn it on a tap). Typing hides
  the pages: the apps whose name matches, then the search results as cards.
  While the widgets are being edited the pages hold still.
- **The bottom bar** (`phoneShell.js`, `<html data-phone="1">`) — one thin
  strip along the bottom edge with a line in it and no buttons; the voice bar
  does not show on a phone, the bar carries its actions. A tap goes home
  (while the assistant listens, it stops listening), a press and hold opens
  the switcher (the overview), a swipe up opens the chat, a swipe up and hold
  listens once. A drag left/right is the workspace carousel's gesture for
  windows (`beginPhoneSlide()` in `tiles.js`): the window on screen follows
  the finger while the next/previous one comes in beside it, and a release
  past half-way, or a flick, switches (`shouldCommit`), otherwise it springs
  back. With
  the AI off a swipe up goes home and a swipe up and hold opens the switcher.
  The assistant's actions come from `app.js` (`setPhoneBarActions`); the line
  takes the assistant's colour while `<html data-voice>` is busy.
- **No title bar** — `css/mobile.css` hides a title-only `.tile-header`
  and the window controls of a merged one, so the window's own toolbar is
  the top row and a title-only window gains the row. Close and Focus are the
  switcher's card swipes (below); full screen is a no-op on a phone. Settings →
  Appearance → "Window titles on a phone" (`phone_titles`, `data-phone-titles`)
  puts the bars back.
- **Back** — with a window up, the browser's Back (Android's back gesture)
  first closes whatever is open on top — a pushed pane, a sheet, a dialog,
  the switcher — through the back registry (`web/ui/backStack.js`), and only
  then goes home: one history entry is held and given back on the way home.
  A swipe in from the left edge (`EDGE_PX`, `EDGE_BACK_PX`) is the same Back.
- **Phone apps** — one pane at a time, icon-only actions, the bottom action
  row: see [ui-components.md](ui-components.md#phone) and
  [Panes](ui-components.md#panes).
- **Compact app bars** — see `compactToolbar` in
  [ui-components.md](ui-components.md#responsive-layout).

## Window lifecycle

A *window surface* is a module with a small, stable contract. `tiles.js` calls
it lazily, once per window, and only while the surface is wanted.

```
mount()        → HTMLElement     create (or return) the window's root element
unmount()      → void            tear the element down and drop listeners
getElement()   → HTMLElement|null the currently mounted element
wireEvents()   → void            one-time global listeners (optional)
contextMenu(ctx) → Entry[]       app entries spliced into the window menu (optional)
selectSection(id) → void         deep-link a section (optional, core windows)
```

### Plugin surfaces

A bundled plugin with a window ships `plugins/<name>/web/plugin.js`, which
`tiles.js` imports dynamically (`import(\`../plugins/${p.name}/plugin.js\`)`).
The import specifier is *relative on purpose*: a root-absolute `/plugins/…`
would resolve against the kiosk proxy origin and the window would never mount.
Only plugins whose session-active set includes them **and** whose catalog entry
has `surface: true` are loaded. `refreshCatalog()`:

1. calls `refreshActivePlugins()` (`web/js/activePlugins.js`) for the session set;
2. fetches `/api/plugins` for the catalog (description/category/version/digest/surface);
3. dynamically imports each wanted surface, stores the module, calls
   `wireEvents()`;
4. unmounts and forgets surfaces that are no longer wanted;
5. re-delivers the last `agent:actions` payload if a surface was wired late, so
   a plugin activated in the same agent response as its tool call still sees it.

`refreshCatalog()` also prunes `openWindows` (below) for plugins that are no
longer active and turns `catalogReady` on after its first pass.

`deactivatePlugin(name)` POSTs `/api/plugins/deactivate`, then writes the
`plugins.changed` localStorage stamp and dispatches `plugins:changed`.
`activatePlugin(name)` does the same against `/api/plugins/activate` and adds
`detail.opened` so the desktop **opens and reveals** the new window — switch to
the workspace holding it — without focusing it (see [Focus mode](#focus-mode)).

### Open windows

A plugin being **active** is not a window. `tiles.js` keeps `openWindows`, the
set of plugin windows open **in this session**:

- `initTileManager()` seeds it from the saved workspaces;
  `preferences.js` returns none when `session.remember` is off, so a fresh
  session starts empty even if an earlier sign-in left windows behind.
- `openPluginWindow(name, { focus })` adds to it (the tray, the Plugins page,
  the launcher, the AI's `show_plugin`); `closePluginWindow(name)` removes from
  it.
- AI activation never opens a window: `plugin_activate` refreshes the catalog,
  and whether a window appears is the user's decision (or an explicit
  `show_plugin`). A tool whose result *is* the window's content — a browser
  page, a video, a radio player — still surfaces that window through its
  artifact, as the plugin's own contract documents.
- `surfacePlugins()` is `openWindows` filtered to active plugins with a
  surface — the list the tiling layout, workspace bar, `desktop_*` tools and
  fullscreen machinery all see. No such list is consulted until
  `catalogReady`, so a saved workspace is never pruned against a half-loaded
  plugin set.
- Closing a web app forgets its surface (`forgetWebAppSurface`): the cached
  iframe and its control stream are dropped and reopening builds a fresh one.
  Native surfaces keep their module (an ES module is a singleton) and rebuild
  their element.

Deactivation prunes `openWindows` too, so a deactivated plugin's window leaves
the grid and `ensureWindows()` drops it from the saved workspaces.

`closePluginWindow(name)` — the window's **X**, the context menu's "Close
window" — removes the name from `openWindows` and the saved workspaces, tears
the surface down, exits fullscreen when needed and POSTs
`/api/plugins/window/closed` so a Craft app's MCP engine stops gracefully. It
never touches `enabled`: deactivate stays in the Plugins page, both context
menus and the AI tools, and the tray can reopen a closed-but-active window.

The tray (`web/js/hudPlugins.js`) works like a dock. It shows the plugins the
user keeps in the bar, `hud.pinned` in the user's preferences (an array of
names in the order they were added; until the user changes it,
`DEFAULT_PINNED_PLUGINS` in `preferences.js` stands in), then, after a
separator, every other plugin whose window is open (`windows:changed`), which
leaves the tray when its window closes. A plugin without a window shows only
when kept. The underline means running: the window is open, or a windowless
plugin is on. "Keep in the bar" is in the launcher's and the tray's
right-click menus and in the Plugins window ("In the bar");
`setPluginPinned()` saves it and fires `hud:pinned`, which repaints the tray.

Opening and closing move in the user's motion language
([web UI → Motion languages](web-ui.md#motion-languages)). `renderTiles()`
plays `windowEnter()` for a window that appears after the desktop's first
laid-out render (the boot restore does not animate); a name whose element is
still loading waits in `awaitingEntrance` for the render that lays it out, and
the entrance runs after the grid is unhidden, so the first window of an empty
desk animates too. Fluid grows the window out of its tray button; depth sends
the other windows a step back while it lands. `closePluginWindow()` and
`closeCoreWindow()` first play `windowExit()` (fluid falls back into the tray
button) and only then run the teardown above (`animateClose`); a second close
while one plays is ignored. Nothing animates while the overview owns the tiles,
in the phone layout, for a window that is not on screen, or with reduced motion.

### Core windows

Built-in windows live in `web/js/coreWindows.js`:

```js
export const CORE_WINDOWS = {
  settings: { title: 'Settings', icon: 'ui/settings', load: () => import('./settingsWindow.js') },
  plugins:  { title: 'Plugins',  icon: 'apps/plugins', load: () => import('./pluginsWindow.js') },
};
```

They behave exactly like plugin surfaces once opened (tile, focus, fullscreen,
workspaces, context menu) but are *opened/closed* instead of
activated/deactivated. `openCoreWindow(name)` adds the name to `coreOpen`,
lazily imports the module through `ensureCoreSurface()` and re-renders — focusing
only when the window was **already open**, i.e. when the call is an explicit
"bring it forward" rather than an open.
`openCoreWindowSection(name, section)` additionally calls `selectSection()`.
`closeCoreWindow(name)` exits fullscreen first (core windows have no
`plugins:changed` signal), unmounts the surface and re-renders. Core windows are
listed in `surfacePlugins()` even while their module is still importing, so a
restored window is never pruned from its saved workspace before it mounts.

### Window chrome

`ensureWindowChrome(el, name)` runs once per element and prepends:

- the tier-0 **ambient glow** (`installGlow`, see [themes-icons.md](themes-icons.md));
- a `.tile-header` holding `.tile-header-controls` — **close** (`closePluginWindow`
  for a plugin window, `closeCoreWindow` for a core window; never a
  deactivation), **full screen** (`toggleWindowFullscreen`) and **focus**
  (`ui/eye` → `togglePluginFocus`, the focus-mode toggle; a core window takes
  part in focus mode like any other);
- a centered `.tile-header-title` (or, when the plugin nominates a top bar with
  `data-window-bar`, `tile-header--merged` merges the controls into that bar);
- a `.tile-resize` grip (visible only in the Windows layout).

Injected chrome is marked `data-window-chrome` and the guard keys off that
marker, not off the `.tile-header` class — a plugin bar that reuses the class
name can no longer make the host believe chrome already exists and skip the
close/fullscreen buttons. A merged bar drops its own background: the header
paints the row's plate once, and a bar repainting glass over it reads as a
differently toned patch beside the controls in glass themes.

`syncWindowChrome()` mirrors the in-app fullscreen state onto the full button and
the focus state onto the eye (`is-active`, `aria-pressed`, and the
`tile--plugin-focus` class on the tile). `repaintWindowFocus()` re-applies just
that chrome for a focus-only change, which deliberately skips the layout pass.
The title bar doubles as the drag handle in Windows layout; `DRAG_IGNORE`
keeps controls, inputs and ARIA roles from starting a drag.

### Native pages and masks

The Browser renders its pages as native items above the app webview
(`crates/liteaura`), so core HTML can only appear over a page when its rect is a
hole in the page's mask: the shell then draws the app view's own pixels for that
rect over the page (a patch, redrawn only when the app changes) and lets the
presses through. `web/js/nativeOccluders.js` owns that list: the chat
panel, top and workspace bars, virtual keyboard, navigation HUD, travel panel,
tile overlay, and the shared menus/modals/sheets/floating
windows/toasts/notifications. It also watches those roots so a delayed
`.hidden` class clears the hole immediately. The Browser adds its own popovers
and higher floating windows. A new modal or actively-used fixed surface belongs
in this registry; persistent non-modal chrome (voice bar, artifact dock,
insight cards, transcript) stays out because a hole takes the page's pointer.
The one exception is the voice bar riding a split bar's dock, which comes up
with the dock when summoned from the edge. A piece of the bar that is sliding
in is cut where it will come to rest, not where it is mid-slide.

A page sends the app no pointer events, so the shell says where the pointer
is over a page: a `native:pointer` window event with `detail: { x, y }` in
client pixels, on entering and then at most ten times a second while it
moves. `fullscreen.js` reads it like a move of its own, which is what lets a
bar brought up from the edge step away again once the pointer is back on the
page. Intellihide re-checks what covers the bar when a window's animation
ends, not only when the DOM changes.

## Tile grid

`#tile-grid` is the fixed desktop surface under the HUD. Windows are
`.tile[data-plugin]` children with the same element identity across renders:
`renderTiles()` reconciles in place rather than wiping and re-appending, because
detaching a tile reloads any `<iframe>` inside it (a YouTube player would
restart). Classes on the grid select the layout:

| Grid class | Meaning |
|---|---|
| `tile-grid--master` | Tiling: master pane + stacked windows |
| `tile-grid--columns` | Legacy flex-wrap column layout |
| `tile-grid--windows` | Floating, draggable, resizable windows |
| `tile-grid--single` | Exactly one visible window |
| `tile-grid--phone` | Phone breakpoint: one window at a time |

`renderTiles()` also detects newly-opened names (`opening`) and calls `bumpZ`
*before* layout so a reopened window lands on top; toggles `tiles-active` on
`<body>`; renders the workspace bar; and re-emits `artifact:dock`. It does **not** focus the window it just opened — an open
raises a window, it never chooses it (see [Focus mode](#focus-mode)). Workspace
switches slide (see [Workspace slide](#workspace-slide)). While the overview or a
slide owns the tiles, `renderTiles()` waits: both pin tiles with their own
inline styles and re-render when they let go.

## Layouts

`getDesktopLayout()` (from `web/js/preferences.js`) returns the merged,
clamped layout config; `setLayout(patch)` persists and notifies. The default is:

```js
const DEFAULT_DESKTOP_LAYOUT = {
  mode: 'master',       // Tiling | 'columns' | 'windows'
  master_ratio: 0.7,    // master fraction (0.25–0.85)
  orientation: 'left',  // 'left' | 'right' | 'top' | 'bottom'
  gap: 8,               // desktop breathing room, px (0–40)
  stack_weights: {},    // pluginName -> relative stack track size
};
```

`gap` is the desktop's single spacing value. `applyDesktopGap()` writes it to
`<html>` as `--desktop-gap` on every layout change, and CSS spends it on:

- the gaps between windows (`#tile-grid`), on every breakpoint;
- the top bar's own margins and the space to the workspace switcher
  (`#hud-header`, `--hud-header-pad`);
- the window-to-screen edges (`#tile-grid` insets), whose top edge is
  `--hud-header-total` — the bar band the themes build from the same gap.

Dragging the slider therefore re-frames the whole desktop live, with no
re-render; the settings page calls `setLayout()` so splitter handles follow.

`applyLayout(grid, items)` removes the previous layout classes, clears the
splitter overlay, then branches:

- **Windows** (`mode === 'windows'`) — `applyWindowsLayout()` sets
  `display:block` and positions each `.tile--window` in pixels from
  `getWindowsGeom()`. Geometry is `{ x, y, w, h, z }` per plugin, clamped to
  `WIN_MIN_W = 280`, `WIN_MIN_H = 200` and the grid box. Each window carries a
  stacking order (`z`); `bumpZ(name)` raises one without a DOM pass and persists
  on a 250 ms debounce (`saveGeomSoon`/`flushGeom`). Dragging is compositor-only
  (`transform: translate`, one rAF per frame) and resizing writes width/height;
  both commit on pointer-up. `wireWindowInteractions()` raises on pointerdown.
- **Tiling** (`mode === 'master'`) — the focused window (or the first) is the
  **master**; the rest are the **stack**. Orientation `top`/`bottom` puts the
  master on a full-width row and the stack in columns; `left`/`right` puts the
  master in a full-height column and the stack in rows. `master_ratio` sizes the
  seam; `stack_weights` sizes each stack track.
  A click on a window does not move the focus here (it would swap the
  windows): it marks the window **active** (`markActive()` in
  `desktop/layout.js`), which takes `tile--focused` and the top bar's window
  menu until the focus itself changes. A click inside a window's frame counts
  too: the page's `blur` with an `<iframe>` focused names the window.
- **Columns** (`mode === 'columns'`) — falls back to the CSS flex-wrap layout
  in `web/css/tiles.css`; `applyLayout` just marks focus.
- **Fullscreen / single** — when a window is fullscreen, or only one is visible,
  the grid becomes a single 1×1 track and the visible tile gets `.tile--full`.

A phone screen in portrait or touch landscape forces `mode: 'columns'` in `getDesktopLayout()` without
touching the stored value, so the choice returns with the screen.

### Splitters

In Tiling mode an invisible overlay (`grid.__splitterLayer`) hosts drag handles:

| Handle | Drag axis | What it changes |
|---|---|---|
| Master seam | across the split | `master_ratio` (clamped 0.25–0.85) |
| Stack gap *i* | along the stack | the two adjacent `stack_weights` |

`SPLITTER_MIN_HIT = 12` keeps a grab area even on a thin gap; `STACK_MIN_SIZE
= 80` is the smallest a stacked window may shrink to. The overlay is rebuilt by
`buildSplitters()` and re-positioned on resize by `repositionSplitters()`.

## Workspaces

A workspace is `{ id, windows: [pluginName], focus, fullscreen, name?, home? }`. The
manager tracks `workspaces`, `activeWs`, and caches the active workspace's
`focus` / `fullscreen` (focus *mode* is global — see [Focus mode](#focus-mode)).
`home` is only on a dedicated fullscreen workspace: the workspace its window came
from, so leaving fullscreen hands it back (see [Real fullscreen](#real-fullscreen-and-the-bubble)).

- `ensureWindows(names)` migrates a first load (one workspace with everything),
  prunes deactivated surfaces, repairs the fullscreen rule and adds newly
  opened windows to the active workspace. `renderTiles()` calls it only after
  `catalogReady` (the first active-set + catalog pass), so saved workspaces are
  never pruned against a half-loaded plugin set; an empty `names` still leaves
  the structure alone, because closing a window already removed it from the
  saved arrangement (`closeWindow`).
- `reconcile()` enforces the **fullscreen rule**: a fullscreen app must live in
  a workspace by itself. A stray window that breaks the rule is moved to a
  shelter workspace; a fullscreen app whose workspace no longer holds it is
  forgotten; a dedicated workspace (`home`) whose window is gone is dropped.
  Several workspaces may be sealed at once, one fullscreen window each. It is
  idempotent and runs from every mutation and render.
- `workspaceLock(ws)` returns the plugin that seals a workspace (its fullscreen
  app) or `null`. A sealed workspace accepts nothing else and its app cannot
  leave, so no window can ever be tiled behind a fullscreen one. It holds for a
  workspace that is not on screen too.
- `hasFullscreenWindow()` is true while *any* workspace still holds a fullscreen
  window — the condition fullscreen.js uses to keep real browser fullscreen.
- `workspaceLabel(wsOrIndex)` names a workspace; a dedicated fullscreen
  workspace is just the app's name ("Youtube", not "Workspace 3 — Youtube").
- `activeWindowNames(allNames)` lists the active workspace's still-existing
  windows in order. On a phone it returns every name (one column, no workspaces).

### Mutations and helpers

| Function | Effect |
|---|---|
| `createWorkspace()` | Push an empty workspace and switch to it |
| `removeWorkspace()` | Merge the active workspace into a neighbour (refuses the last) |
| `dropWorkspace(id)` | Drop an *empty* workspace (fullscreen.js cleanup) |
| `switchWorkspace(dirOrIndex)` | `'next'`, `'prev'` or a 0-based index. Going `'next'` past the last workspace makes **one** new, empty workspace when the one being left holds windows; from an empty last workspace it wraps to the first, so repeated swipes never pile up empty workspaces. `'prev'` from the first wraps to the last |
| `workspaceStepFrom(dir)` | Where a ±1 step lands: `{ to, create }` or null (`workspaceStep()` in `workspaceRules.js`) |
| `moveWindow(name, toId)` | Move then focus; refuses into/out of a sealed workspace |
| `moveWindowByIndex(name, idx)` | `idx` may be `'new'`; out-of-range auto-creates (capped at 9) |
| `focusWindow(name)` | Make it the **active** window, switching workspace if needed, and raise |
| `revealWindow(name)` | Put it on screen (switch workspace) *without* making it active — the open path |
| `closeWindow(name)` | Close a window: remove it from every workspace, drop its focus/fullscreen and focus mode, repair the fullscreen rule and persist the new arrangement (a no-op in fresh mode) |
| `cycleFocus(names, dir)` | Rotate focus through the active workspace |
| `toggleFullscreen(name, force)` | Low-level in-app fullscreen pointer (see `enterWindowFullscreen`) |
| `isolateInNewWorkspace(name)` | Desktop half of fullscreen: a dedicated workspace that records `home`; returns its id |
| `restoreFromNewWorkspace(name)` | Undo the isolation via `home`: hand the window back, drop the dedicated workspace |
| `setPluginFocus(name, on)` | Add/remove a plugin from focus mode (see below) |
| `togglePluginFocus(name)` | The eye button's action: on ⇄ off |
| `isPluginFocused(name)` | Read the focus set |
| `reconcilePluginFocus(openNames)` | Drop focus entries whose window is gone, then repaint |

`getDesktopSnapshot()` (1-based indices) is sent to the AI on every request so
it knows which windows live in which workspace — and, in `focused`, whether the
turn runs in focus mode. The `windows` it lists are also what the Craft MCP host
follows: every Craft app the user has open keeps its app tools in the turn (see
[agent.md](agent.md)). The `workspace_*` and `desktop_*` tools are applied back
through `agent:actions` (`wireAgentActions`); focus mode is not among them,
because the AI cannot change it.

### Workspace bar

`renderWorkspaceBar()` draws `#workspace-bar`: a window of workspace numbers,
`workspace_dots` of them at a time (Settings → Desktop, "Workspaces in the bar",
1–9, default 3; stored in the desktop layout preference). When there are more
workspaces than that, two arrows (`.workspace-bar-arrow`, ‹ › or ˄ ˅ on a
vertical bar) page through them one number at a time; an arrow with nowhere to
go stays in place, dimmed, so the numbers never shift under the pointer. The
window follows the active workspace (it sits last, so the ones before it stay in
view) and keeps a page you scrolled to until the active workspace changes
(`barWindow()` in `web/js/desktop/workspaceRules.js`, pure and tested). New and
Remove workspace are in the desktop context menu and on `Alt+N` /
`Alt+Shift+N`. Each dot is the workspace number, or the **app's own icon** for a
dedicated fullscreen workspace (`.is-app`); the active dot carries `.is-active`,
and a dot whose workspace holds a focused window carries `.is-focused` (accent
border + accent glyph — derived from the global focus set, not stored on the
workspace). The bar is always visible on a wide screen (even with no windows)
and hidden on a phone. It is re-rendered on
every `desktop:changed` event.

## Focus mode

Two different things are called "focus", and they are deliberately separate:

| | Active window | Focus mode |
|---|---|---|
| State | `focus`, a single name, per workspace | `focusedPlugins`, a set, **global** |
| Set by | a click, a raise, fullscreen, "bring to front" | **only the user**: the eye button or the two context menus |
| Class | `tile--focused` | `tile--plugin-focus` |
| Means | which window is on top | which plugins the user is working with |

**Focus mode is never automatic.** Opening a plugin, clicking its window and
fullscreening it all leave the focus set alone — and the AI has no tool to change
it either, only to suggest it. Several plugins can be focused at once.

It is global rather than per workspace on purpose: it is a *working set*, not a
place on screen, so the AI knows about it whichever workspace happens to be up.
It is persisted on its own key (`desktop.plugin_focus` via
`getPluginFocus`/`setPluginFocus` in `preferences.js`) and pruned against the
window list in `renderTiles` — never against an empty list, which would wipe it
before the plugin set has loaded. `reconcilePluginFocus(openNames)` is the only
way in.

Where it shows, all in the **theme's whole accent palette** rather than the
single accent the user picked (the colour is what marks focus):

- the window frame — `--focus-ring`, a conic wheel built in
  `web/ui/appearance.js` from the swatches of Settings → Appearance. It starts at
  the **bottom-left** corner and blends colour into colour; painted on
  `.tile--plugin-focus::before` as a **1px** band, with the tile's own border
  transparent so no single colour sits in front of it. Its stops are literal
  angles, and nothing about the frame depends on `calc()` or on an animated custom
  property resolving: a frame whose background fails to parse is not a subtly
  wrong frame, it is no frame at all (that is exactly how it shipped invisible
  once);
- the entrance, 1.1 s — a comet on `::after` (`tile-focus-sweep`: a 2px band
  with a white head and an accent tail that fades behind it, glowing through
  `drop-shadow`) laps the contour once from the bottom-left corner and thins to
  nothing; the frame fades in behind it (`tile-focus-in`, 260ms late); and the
  tile's own shadow blooms in the accent (`tile-focus-bloom`) and settles into
  a soft glow (`--focus-glow`) that stays while the window is in focus. The
  glow is listed after `--window-shadow`, which is why that token is an empty
  shadow (`0 0 #0000`) rather than `none` when window shadows are off. Comet
  and bloom are decoration only: if the animated custom properties are
  unavailable the frame is still there. Reduced motion shows the frame and the
  glow without the entrance;
- no other window border is coloured: the active window has none (it reads by
  its title and stacking), so a coloured frame always means focus mode;
- the tray underline (`.hud-plugin-btn.is-focused .hud-plugin-line`) —
  `--focus-bar`, the same palette laid out straight;
- the workspace dot of any workspace holding a focused window
  (`.workspace-bar-dot.is-focused`).

Clicking the eye again unfocuses. The set reaches the backend in the `desktop`
snapshot (`focused`), where it **scopes and enforces** the turn:

- `prepare_agent` narrows the prompt's plugin skills to the focused plugins and
  adds an always-present `Focus mode: ON|OFF` line to `## Context` plus a
  `## Focus mode (ON)` block, so the model never has to infer the state;
- `agent_tools::execute_action` enforces the scope, and it does so **surgically**:
  - a **plugin tool** is checked at the dispatch point, where the registry has
    already named its owner (`focus_blocks_plugin`): a focused plugin's own tools
    always run — that is what focus mode is for — and another plugin's do not;
  - **core actions** are checked against an explicit list of desktop actions
    (`FOCUS_MODE_BLOCKED_CORE`: `show_plugin`, `desktop_focus`,
    `desktop_fullscreen`, `workspace_*`, `plugin_deactivate_all`). The list is
    explicit on purpose: any other core tool *fails open*, so the model can never
    be locked out of something it needs. `web_search` and the plugin lifecycle
    (`plugin_activate` / `plugin_deactivate`) are never blocked — refusing
    activation deadlocked a focused-but-inactive plugin once already;
  - a tool name the model **invented** is not focus mode's business: it reaches
    its own "unknown action" error, so the model corrects the name instead of
    concluding that focus mode is in its way (this is what made it tell the user
    to leave focus mode while Word was focused);
- a **Craft app's MCP tools** follow the open windows like any other plugin's
  tools, and focus mode narrows them the same way: with nothing focused every open
  app is served, with focus mode on only the focused ones keep a server
  (`src/plugins/craft_mcp.rs`). Each app's server is **live** (acting on the
  window) when the app's page exposes the documented control API — the shell
  attaches it through `plugins/craft_control.rs` — and headless otherwise;
- only the user changes focus mode (the eye button, the two context menus). The
  model can only SUGGEST it, which is what the refusal tells it to do.

`tests/focus_mode_scope.rs` proves the rule against the real thing: it loads the
cdylibs from `data/plugins`, asserts every registered tool names its owner, walks
all of them (19 plugins, 331 tools) checking that each plugin's own tools pass
while it is focused and another plugin's do not, and then dispatches for real —
`doc_create` reaches the word plugin while word is focused, `calc_list` is
refused while it is not.

The AI's skills are scoped the same way, so what the prompt promises and what the
dispatcher allows are the same set.

With nothing focused the skills cover the whole active set, as before.
`show_plugin` and `desktop_focus` are *not* focus mode — outside focus mode they
only bring a window to the front, and inside it they are gated as described
above.

## Sign-in and lock screen

The sign-in screen and the lock screen are one stage, the **gate**
(`web/js/gate.js`, `web/css/gate.css`): the time set very large in the theme's
display face (an accent colon, AM/PM as a mono suffix), the date as a mono
kicker, the weather and the brand, beside an
editorial panel (a numbered kicker, the profile index in display type with
arrow pills, a password on a hairline with a round accent "go"). It is opaque:
nothing of the desktop shows through.

- **Shared pieces.** `gateChrome(host)` fills a `[data-gate-aside]` box with
  the brand, clock, date and weather and keeps them current; `gateEnter`,
  `gateExit`, `gateReveal` (a panel step arriving) and `gateShake` (a wrong
  password) move it in the motion language: kinetic wipes behind masks and
  rolls the clock's digits, fluid rides the springs, depth comes out of a blur,
  follows the pointer and leaves through the viewer.
- **Nothing moves while nobody is there.** The stage has no endless
  animation of its own, and the lock screen's swipe hint stops after 30
  seconds without input (`<html data-gate-rest>`, set by `gateChrome`) and
  starts again on the first touch, key or pointer move. An unattended gate
  gives the compositor no frame to draw.
- **Weather.** The top bar's (`weather:update`); the last reading is kept
  unscoped (`gate.weather`, six hours) so the sign-in screen has one before any
  session exists.
- **Sign-in look.** The theme is global; the accent, gradient and motion are a
  user's own. `gateLookFor(user)` reads them from that profile's scoped
  preferences on this device and `applyGateLook()` applies them without storing
  anything: the screen opens in the last signed-in profile's look and takes the
  look of whichever profile is pointed at or picked. `auth.js` keeps every id of
  the old form (`#login-btn`, `#login-password`, …) as its contract.
- **Lock screen** (`web/js/lockScreen.js`). Settings → Account → Lock screen:
  on/off, *Ask for the password*, and *Lock after* an amount in seconds or
  minutes (10 s – 24 h) or *Never* (`lock.screen` → `{ enabled, password,
  idle }`, `idle` in seconds, 0 = never; `getLockScreen()` /
  `setLockScreen()`, `lock:settings`). It locks after the idle time (a
  suspend shows up as a jump in the idle clock; input the app's DOM cannot see
  — same-origin frames are hooked, the Browser's native page reports its
  navigations, playing media counts, and with the focus outside the DOM the
  wait is tripled),
  before a suspend from the power menu, from the power menu's **Lock**, on
  `Super+L` / `Ctrl+Alt+L`, and on a `lock:now` event. Once the stage covers
  the desktop, `#app` is made inert and invisible and `body.lock-active` sends
  the Browser's native page away; keys typed on the stage never reach the
  desktop's shortcuts. The kiosk shell gives the keyboard back to the app view
  on `liteaura:locked`, and whenever it hides a page view that had the focus:
  Qt Quick hands a hidden item's focus to nobody, so a lock that came up over a
  focused Browser page used to wake on the mouse but take no key. A phone (or any coarse pointer) swipes up to wake — the
  stage follows the finger and leaves from there; a desktop wakes on a mouse
  move, a click, a scroll or a key. With the password off that unlocks; with it
  on the panel asks for it, checked by `POST /api/auth/verify-password` (PAM or
  the stored hash, throttled server-side, no new session). Esc or 30 s alone
  return to the quiet clock. With the lock screen off nothing runs.

## Keyboard shortcuts

`wireShortcuts()` binds these on `document` (`Alt` is the "Super" mod). Keys are
ignored while a text field is focused, and `Ctrl`/`Meta` combos are left to the
browser — except `Ctrl/Cmd+Shift+V`, which opens the Clipboard menu
(`web/js/clipboardMenu.js`; see `docs/core/clipboard.md`).

| Shortcut | Action |
|---|---|
| `Alt+Enter` | Toggle real fullscreen for the focused window (`app:fullscreen-toggle`) |
| `Alt+1`…`Alt+9` | Jump to workspace 1–9 |
| `Alt+H` / `Alt+L` | Cycle focus to the previous / next window |
| `Alt+,` / `Alt+.` | Previous / next workspace |
| `Alt+N` | New workspace |
| `Ctrl+Alt+↑` / `Ctrl+Alt+↓` | Window overview / plugin launcher (the vertical swipes; `gestures.js`) |
| `Ctrl+Alt+←` / `Ctrl+Alt+→` | Next / previous workspace (the horizontal swipes) |
| `Alt+Shift+N` | Remove the active workspace |
| `Ctrl/Cmd+Shift+V` | Open / close the top-bar Clipboard menu (copied-items history) |
| `Super+L` / `Ctrl+Alt+L` | Lock the screen, when the lock screen is on (`lockScreen.js`) |

`Alt+Enter` only announces the gesture; `fullscreen.js` owns the action, so the
shortcut and the window's own button agree. The same operations are reachable
from the context menu and the Settings → Desktop page, and are mirrored for the
AI through `desktop_fullscreen`, `desktop_focus`, `workspace_create`,
`workspace_remove`, `workspace_switch` and `workspace_move`.

## Real fullscreen and the bubble

`web/js/fullscreen.js` implements the user-facing fullscreen, which is more than
the browser API. `enterWindowFullscreen(name)`:

1. calls `isolateInNewWorkspace(name)` — a brand-new dedicated workspace, which
   becomes the in-app fullscreen state (`ws.fullscreen`) and records `ws.home`;
2. adds `body.fs-active` for the workspace on view and announces
   `fullscreen:change`;
3. requests real fullscreen on `document.documentElement` **synchronously** from
   the user gesture — but only when the document is not fullscreen already. A
   rejection is not an error: the state above *is* the effect, the browser
   request only takes the OS chrome away with it.

Every fullscreen window owns its own dedicated workspace (already a per-workspace
field), so **any number of windows can hold fullscreen at once, one workspace
each**. `body.fs-active` — the hidden top bar, the pinned `#tile-grid`, the
missing title stripe, the bubble — follows the window that owns the workspace on
view (a `desktop:changed` listener re-syncs it), so switching between those
workspaces shows each full-bleed and gives the normal workspaces their chrome
back. Real browser fullscreen is kept until `hasFullscreenWindow()` goes false,
and entering a window while another is already fullscreen requests nothing at all:
leaving and re-requesting is a race the browser always wins (the exit lands after
the request, and the late `fullscreenchange` would tear down the new window —
`onFullscreenChange()` therefore also ignores an exit it asked for itself).

The two body classes look interchangeable and are not. `fs-active` is the
workspace-scoped state — *this* workspace holds a fullscreen window — and it is
the one every layout rule keys off: the `#tile-grid` inset, the side-docked bar
(`data-bar-pos=left/right`), the resize grip and `wireWindowInteractions`' drag
lock. `fullscreen-active` is only the browser's own fullscreen: the document has
it, so it survives a workspace switch, and it must never take the chrome away —
keying the grid inset off it left the windows of every other workspace sitting
under their (visible) top bar. `web/js/tests/fullscreen.test.mjs` pins both halves
of that split.

While a top-docked fullscreen window is up, the top bar is away whatever
`autohide_bar` says; it comes back from the top edge once the pointer insists
there, and `#tile-grid` slides down by `--hud-header-total` so the app's own top
bar is never covered. A window put in fullscreen by its content (a browser
video, `{ media: true }` on `app:fullscreen-window`) also gets `fs-media` on the
body: a split bar's bottom dock does not come back over it, so nothing slides
up over the video. `exitWindowFullscreen()` acts on the window that owns the
workspace on view: it hands the workspace back through
`restoreFromNewWorkspace(name)` (which reads `ws.home`, so it also works after a
reload) and leaves real fullscreen only when the last fullscreen window is gone.
Escape, the button, and the browser's own exit all funnel through
`onFullscreenChange()`; Escape ends the fullscreen of the window on screen and
leaves the fullscreen windows of other workspaces alone. The AI's
`desktop_fullscreen` reaches the same code through `app:fullscreen-window`, so the
AI and the button can never disagree about what fullscreen means (and an AI action
with no user gesture still gets the effect).

The window gives up its own title-bar stripe (`body.fs-active .tile--full >
.tile-header { display: none }`), except a *merged* bar that is really the
plugin's toolbar. Its close / exit controls move into `#fullscreen-bubble`
(`web/js/fullscreenBubble.js`), a glass pill on the left of the top bar that
rides the same top-edge reveal. `build(name)` renders **Close** and
**Exit full screen**, reusing `closePluginWindow` / `closeCoreWindow` /
`exitWindowFullscreen`.

### Chrome reveal

`fullscreen.js` also owns the desktop-wide bar/voice-bar autohide. Cached
immersion settings (`getImmersive()`: `autohide_bar`, `bar_position`,
`autohide_orb`, `orb_position`, `phone_titles`) are published to `<html>` by
`applyImmersive()` as `data-bar-pos`, `data-orb-pos`, `data-orb-attached`,
`data-autohide-bar`, `data-autohide-orb` and `data-phone-titles` (Settings →
Appearance → "Window titles on a phone": the phone's title bars back).

**Hiding the bar** is one choice with three values, `bar_hide` (Settings →
Appearance → "Hide the dock"): `never`, `auto` (away until the pointer insists
at its edge) and `intelli` (intellihide: away only while a window covers it).
`autohide_bar` is kept as the stored flag and is true for both hiding modes, so
`data-autohide-bar='1'` still gives the bar's band to the windows and draws the
hidden state; `setImmersive()` keeps the two in step whichever one a caller
sets, and a profile from before the mode reads its old flag as `auto`.
`data-bar-hide` carries the mode itself.

A split bar's two halves are set apart: `bar_hide` and `bar_scale` drive the
top half (and every other position), `dock_hide` and `dock_scale` the bottom
dock (Settings → Appearance shows "Hide the bottom dock" and "Bottom dock size"
only while the bar is split, and names the bar's own rows after the top dock).
A profile from before these reads the bar's values for the dock.
`applyImmersive()` publishes them as `data-autohide-dock` / `data-dock-hide`
and `--hud-dock-scale` / `data-dock-scaled`; `--hud-dock-total` is the dock's
band at its own size.

Intellihide is decided in `evalReveal()`: `coveredBars()` measures each half
of the bar where it would be shown (`homeRect()` takes the slide-away
transform back out of its children's rects, times the bar's `scale`) and
checks it against every laid-out, non-hidden `.tile`, with a few pixels of
slack. Each half has its own reveal class: `fs-top` for `#hud-header` and
`fs-dock` for a split bar's `#hud-dock`, so a window under the top edge hides
only the top half, and each half follows its own mode (`hideModes()`). The
pointer also brings back only its own half: `barEdgeWithin()` names the edge it
is near (`top` or `bottom` on a split bar, `bar` on any other position), the
dwell is armed for that edge (`edgeDwell`), and crossing to the other edge
forgets it; the top edge summons `fs-top`, the bottom edge `fs-dock`. A
fullscreen window still hides the bar whatever the mode, and a
`MutationObserver` on `#tile-grid` (inline geometry, classes, children —
opening, closing, dragging and resizing a window) re-checks once per frame
while the mode is on. With a tiling layout the windows fill the grid, so the
bar is away whenever a window is open; the floating `windows` layout is where
it shows between them.

The reveal reads the pointer from the app's own document, and two kinds of
surface send it nothing: a web app's iframe and a Browser page, which is a
native view the shell draws above the app. Two rules keep the bar from
sticking there. `onPointerOut()` treats a pointer that leaves the document for
an iframe (`relatedTarget` is the frame) or for a native view (`relatedTarget`
is null) as gone, so a bar summoned at the edge steps away once the pointer
moves onto such a page instead of staying up on a stale last position (the
reported case: a window restored from fullscreen, the pointer going down from
the bar straight onto the page). And while a half of the bar is hidden,
`nativeOccluders.js` keeps an `EDGE_STRIP` (4 px) hole open in every native
page along the edge it comes back from (`hiddenBarEdges()`: the docking edge,
both edges for `split`), so the pointer resting at the screen's edge still
reaches the app (only the edges whose half actually hides); the watcher refreshes the mask when the reveal classes change
and when the bar's slide ends.

The top bar docks at `top` (the default), `left`, `right`, `bottom`, `center`
or `split`.
The side docks fill the edge — the rail is `flex: 1 1 auto` and the control
cluster is pushed to the far end — the way the horizontal rail fills the width;
before that a side dock was a short pill at the top of an otherwise empty column.
A `bottom` bar is the `top` row docked to the lower edge (safe-area padding
included), it slides away through the bottom edge, and it reserves
`--hud-header-total` at the bottom of `#tile-grid` instead of the top — the
desktop's own top edge comes back to the plain `--desktop-gap`, so the windows
never leave room for a bar that is no longer up there. A
fullscreen window hides the bar **at every dock** — top, bottom, left, right or
centre — and it comes back from that edge once the pointer insists there
(`body.fs-top`), whatever the desktop-wide autohide preference says; only the
`top` dock also pushes the fullscreen window down by `--hud-header-total`, since
only a bar above it would cover the app's own toolbar.

A **`split`** bar is cut in two. `#hud-header` stays on the top edge with the
clock, the weather and the status chips, and `web/js/hudDock.js` moves the
voice bar, the plugin tray (`.hud-group--apps`) and `#plugins-btn` into
`#hud-dock`, a `.hud-header-main` pill centred on the bottom edge. The voice
bar is the pill's first icon, an icon-sized square (32 px) before the plugin
tray that keeps its own look, border and dots; its rounding is
`orb_radius` (0–50, a circle by default, `--voice-roundness`), Settings →
Appearance → "Assistant button roundness", shown only while the bar is split
(the Plugins button joins the tray's group, so `isles` draws
them as one island and `strip` turns the dock into a second flush strip). The
elements are moved, not copied: a comment marker stays at each one's place in
the single bar, and every other position puts it back there, so listeners,
menus, the native-view occluders and the Touch Bar mirror (which observes both
roots) keep working. `effectiveOrbPosition()` reports `dock` for a split bar
and `orbIsAttached()` is true, so the voice bar hides and reveals with the bar.
The pointer at either the top or the bottom strip brings both halves back,
the dock's own mode (`dock_hide`) or a fullscreen window takes it away through
the bottom edge, and each half hides on its own (`fs-top` / `fs-dock`, below).
The dock scales by `dock_scale`, apart from the top half.
While a fullscreen window's chrome is revealed, the window gives up the dock's
band at the bottom as well as the bar's at the top, so neither covers the
app's own toolbars. The desktop leaves both bands
(`--hud-header-total` at the top, `--hud-dock-total` at the bottom of
`#tile-grid`; a half that hides gives its band to the windows), the status
dock hangs above the dock's centre, and the chat thread keeps clear of it. On a
phone `effectiveImmersive()` forces `top`, so the split never reaches it.

The free start of a split bar's top half shows the **focused window's menu**
(`web/js/hudWindowMenu.js`, `.hud-group--window` right after the time group,
an isle of its own in `isles`, left out in `capsule`). The trigger is the
window's icon and name; it follows `desktop:changed`, `windows:changed`,
`window:active` (a click on a tiled window) and a click that raises a
floating window. The menu is read from the window when it
opens, never declared by the plugin: the sections (a `.ui-segmented` or the
tabs of a `.ui-tabstrip` in its `[data-window-bar]`, the current one checked),
a Search row that focuses the bar's search, every labelled button of the bar
including the ones `compactToolbar` folded into "More" (`overflowList()`), then
Full screen and Close. A row closes the menu and clicks the window's own
control, so a control with its own popover opens it in the window. A window
with no window bar gets only the window rows.

How it looks is a setting, `window_menu` (Settings → Appearance → "Window menu
in the top dock", shown only while the bar is split; `data-window-menu`):
`off` leaves the start empty; `single` is the one item above; `menubar` is a
row of menus as on a Mac. In `menubar` the window's name opens Search, Full
screen and Close; a "Sections" menu holds the sections; then every labelled
action of the window bar is an item of the row (`.hud-window-menubar`). An
action item presses the window's control after `anchorNextMenu()`
(contextMenu.js), so a menu that control opens with `openContextMenu` within
the next 800 ms comes up under the row's item. A `MutationObserver` on the
window bar keeps the row in step (toggled, disabled, hidden controls), and the
actions that do not fit fold, from the end, into a last "More" menu.

The bar's **style** is a separate choice (`bar_style`, Settings → Appearance →
"Top bar style"), published as `data-bar-style` and drawn entirely by
`web/css/barStyles.css` (loaded after the theme's `app.css`). The DOM and the
behaviour above stay the same, so every style docks to every position:

- `rail` (the default) — the classic single pill; the stylesheet adds nothing;
- `isles` — three pills along the edge: time (`.hud-group--time`), apps
  (`.hud-group--apps`, centred, magnifying under the pointer) and status
  (`#hud-top`). The two groups are `display: contents` in every other style, so
  they cost nothing there;
- `strip` — a thin (32 px) edge-to-edge strip flush with the edge; the plugin
  tray is set in type (each button's `data-label`) with an accent rule under the
  running plugins, and the voice bar rides it as a slim pill;
- `capsule` — at rest only the clock, the running plugins and the battery; the
  rest unfolds on hover, while keyboard focus is inside, or while one of its
  menus is open, and folds back a moment after the pointer leaves.

The shape changes follow the motion language (`--bar-morph`,
`--bar-morph-ease` per `data-motion`). On a side dock, in every style, the
clock keeps a compact time and the status chips stack their number under the
icon.

The top bar's own menus (clock, weather, and the systray chips: sound, network,
Bluetooth, battery, power, clipboard) share `createMenu()`
(`web/js/menuFactory.js`), which calls `placeMenu()` (`web/ui/popover.js`): a
menu hangs under its chip and **flips above it** when it would not fit below — a
bar docked at the bottom edge would otherwise open every menu off-screen.

The voice bar **is `#sphere-container`**, and the element is all of it: its body
is the accent (Settings → Appearance "Voice bar colour"), its border is the
setting, its audio-reactive shadow is its own `box-shadow`, and the only thing
inside it is the step line's text. There is no wrapper and no second element
carrying the bar. It positions itself (`position: fixed`) per `data-orb-pos` —
`bottom-center` (the default), `bottom-left`, `bottom-right` or `top-left`:

- the bottom corners are the edge it **holds alone**: aligned to `--desktop-gap`
  on that side, with the width and height picked in Settings;
- `top-left` **rides the top bar's row** at its start: the rail's height and
  rounding (`--voice-radius`, the rail's own pill), one `--voice-slot` wide
  (`min(40vw, 220px)` with the step line), and — unlike a free corner — it
  follows the bar, going down to the bottom edge when the bar docks there. The
  row gives up the slot plus its own gap, so the two read as one row, and the
  bar hides and reveals with the bar it rides (`data-orb-attached`, below);
- one edge cannot hold both bars, so `effectiveOrbPosition()` renders a
  bottom-docked voice bar in the bar's row while `bar_position` is `bottom`.
  The stored preference is untouched: moving the top bar back restores the chosen
  corner.

The **status dock (`#artifact-dock`) is a sibling**, not a wrapper: it is fixed
too and hangs clear of the bar's box (its own height on the free dock, the rail's
height while riding the row), so a taller bar or a changing dock never pushes the
other around.

Reveal/keep proximity and the voice-bar hot zone follow the docking edge: the
horizontal bar reveals from the top or bottom strip, a side dock from its own
side, and a free voice bar from its configured corner (`ORB_ZONE` deep,
`ORB_HALF` wide). At the bottom the strip covers the voice bar that sits on it
too (`bottomVoiceBarGap`) — reaching the bar that is *there* is reaching the
edge. The fullscreen bubble (app name, close / exit fullscreen) is a child of
the row, so every edge that can hold the bar holds the way out of fullscreen
with it. A voice bar riding the row has no hot zone of its own: it
reveals with the bar (`body.fs-top`), which is what `data-orb-attached` drives in
`fullscreen.css` — its own autohide switch does not apply there.

While the chat is open (`body.compose-active`) the thread gives up the band the
bar holds rather than letting the bar cover its foot: the top bar's row while
the bar rides it (`--hud-header-total`), the bar's own box when it docks to the
bottom (`--voice-bar-height` plus its offset), the left dock's column when the
row is there — `text-input.css`. On phones the panel owns the bottom and the bar
stands down for it instead.

The bar's look is settings too (`applyImmersive()` publishes each as `data-*`
on `<html>` / a CSS variable):

| Setting | Values | Effect |
|---|---|---|
| `orb_width` / `orb_height` | 64–400 px / 24–72 px | Published as `--voice-bar-width` / `--voice-bar-height` and applied to the bar where it holds an edge alone. Riding the top bar's row the bar takes the rail's size instead, so the panel hides these two there. |
| `orb_style` | `bar` (default), `dark`, `light`, `accent` | The bar's plate. `bar` follows the theme: the same glass plate the top bar's rail wears (`--surface`, the glass hairline, the glass blur), with the dots in the theme's `--text`. `dark` and `light` are that plate in a fixed tone whatever the theme (light dots on dark, dark dots on light — `--voice-plate*` in `sphere.css`). `accent` fills the body with the colour below, the dots in `--accent-contrast`. In Settings this is **Voice bar style** (Top bar · Dark · Light · Accent). |
| `orb_color` | `accent`, `palette` | With the accent plate: the theme accent, or `--focus-bar`, the same multi-accent gradient the focus-mode window frame uses. The panel shows **Voice bar colour** only while the style is Accent. |
| `orb_border` | `none`, `hairline`, `palette` | The bar's own border — a line on the bar, not what makes it exist. The hairline is the accent's contrast ink on the accent fill and the plate's own line otherwise; `palette` copies the focus-mode ring (`--focus-ring`, a conic gradient) through a masked pseudo-element, because a border cannot hold a gradient. |
| `orb_effect` | `glyph` (default), `eq`, `ripple`, `firefly` | How the dot grid inside the bar moves ([`voiceDots.js`](../../web/js/voiceDots.js)). **Glyph**: a dot-matrix display — the level scrolls by like a scope, a running tool draws its own 5-row mark dot by dot (`voiceDotGlyphs.js`, matched by tool prefix), thinking hops three dots. **Equaliser**: columns mirrored from the centre; a scanner sweeps for tools and the grid flashes on each new one. **Ripple**: a halftone that swells with the voice (leaning with the pan) and rings on every peak; a comet runs round the edge for tools. **Fireflies**: sparks as many as the level, gathered toward the pan; a snake roams for tools and a burst marks each new one. The panel previews the pick live on a looped demo exchange. |
| `orb_react` | `voice`, `tools`, `both` (default) | What the dots follow: the audio (`voice:level` while listening or speaking), the assistant's work (`agent:step` from `dockStep.js`, which carries the running tool's `action` — the server sends it with the SSE `step` event), or both — tools win while they run. |

The dots are the bar's **only** effect: there is no audio shadow and no status
glyph inside it any more, and no step text above it: the dots draw each
step (the text bubble that hung above the bar is gone; the text chat shows
steps in its own pending bubble). The grid
runs edge to edge — five rows on a thin bar (more as it grows tall, pitch near
7px), half a pitch in from every side, so the rounded ends clip the corner
dots; on a side rail it runs along the bar's long side. At rest the grid
holds still: once the voice and the tools have faded out it draws one last
frame and its loop sleeps until a `voice:state`, `voice:level` or `agent:step`
event, a settings change, a resize or the page showing again wakes it (a slow
check repaints it on a theme colour change). A moving rest wave kept the page
painting, and on the Touch Bar the shell grabbing, all day. Only the Settings
preview loops on its own. The colour is the bar's
`--voice-ink`, read as the host's `color`; an unhappy mic turns the dots (or
the accent body) to `--error`.

The corners are **not** a setting: the bar uses the top bar's rounding
(`--voice-radius`, 999px — the rail is a pill).
Themes that flatten gradients scope those rules to the accent mode, so the
options keep working.

Constants:

| Constant | Value | Meaning |
|---|---|---|
| `EDGE_ZONE` | 120 px | keep a shown bar up |
| `REVEAL_ZONE` | 4 px | only the very edge of the screen summons it, so a window's own top buttons stay clickable |
| `BAR_DWELL_MS` | 700 ms | pointer must *stay* in the reveal strip |
| `ORB_ZONE` | 200 px | band along the voice bar's edge that reveals it |
| `ORB_HALF` | 340 px | …within this many px of its corner |
| `ENTER_HOLD_MS` | 1600 ms | show chrome briefly after entering fullscreen |

A fullscreen window overrides the bar's autohide for the top position; other bar
positions, and every other workspace, keep the desktop-wide preference. On touch
screens (`@media (hover: none)` in `web/css/fullscreen.css`) the bars simply
stay visible — there is no hover to bring them back.

## Overview and launcher

Both are plain web layers raised above the chrome and are opened by the native
trackpad gestures. `web/js/gestures.js` maps a `trackpad:gesture`:

| Gesture | Action |
|---|---|
| swipe left | next workspace |
| swipe right | previous workspace |
| swipe up | window overview |
| swipe down | plugin launcher |

While an overlay is open a vertical swipe only *pulls it back*; opening the
other overlay needs a fresh swipe, and a sideways swipe dismisses the overlay
before switching. `window.__shinyGesture(dir)` is a console hook for testing
without the native reader; `Ctrl+Alt+arrows` do the same from the keyboard.

Each plugin in the launcher is its icon at the full size of the tile (80px,
52px in the mosaic), with no plate, border or padding of its own: the icon
set's artwork brings its own shape. Keyboard selection gives the whole item,
icon and name, a soft `--glass-hover` background.

The launcher's search field filters the plugins and, from two characters,
finds the settings by name and asks the desktop search for files, folders and
what the plugins hold (notes and more), grouped by source: plugins first, then
settings, then the rest. What it may look in is chosen in Settings >
Search; see [desktop-search.md](desktop-search.md).

### Continuous gestures

The shell sends a swipe as a lifecycle — `detail: { phase, axis, direction,
progress, velocity }` with `phase` one of `begin`, `update`, `end`, `cancel`
(see [Trackpad gestures](../host/display-input.md#trackpad-gestures)).
`direction` is the direction the swipe began in and rides on every phase;
`progress` is signed along it (1 ≈ a full swipe, negative once the fingers
come back past the start). A detail without `phase` is the older discrete form
and runs `applyGesture(direction)`.

On `begin`, `gestures.js` picks the target — overview, launcher or workspace
slide (or, with an overlay up, that overlay's close) — and asks it for a
transition; `update`s feed the progress (coalesced to one paint per animation
frame); `end` decides. `web/js/gestureTransition.js` holds the rule
(`shouldCommit`): a release at or past half-way commits, a flick (≥ 1.2
progress/s towards the target after at least 0.12) commits early, and a flick
back always rolls back; `cancel` rolls back. The rest of the way is animated
in 250–450 ms, proportional to the distance left (shorter after a fast
release), and jumps under `prefers-reduced-motion`. Past either end the
progress is rubber-banded. Discrete callers (`applyGesture`, keys, the Touch
Bar) `play()` the very same transition, so a key and a swipe look alike.

Each surface exposes the same shape: `begin…()`, `set…Progress(p)` and
`end…(open)`, plus `overviewTransition(wantOpen)` / `launcherTransition(wantOpen)`
for an interactive change, with `open…()` / `close…()` built on top.

**Overview** (`web/js/overview.js`) shows *every* mounted window from every
workspace — the real tiles, never clones, so a running video or half-typed
document survives. At `beginOverview()` each tile is measured once and pinned
(absolutely positioned at its current rect, so every layout mode works); each
frame interpolates a transform from that rect to the tile's target (FLIP), in a
short cascade. Windows of other workspaces fly in from the side their workspace
lives on. Closing animates back and restores every tile's inline style exactly
as it was, then re-tiles.

On a desktop the windows are laid out as a grid of cards (`overviewGrid.js`
`gridLayout()`): the column count that gives the biggest cards with every window on
screen, capped at 42% of the width, and a 200 px minimum past which the grid
scrolls (wheel, or a drag on a touch screen). Rows are centred and a grid that
fits is centred vertically. Under each card a small `.overview-label` carries
the app's icon, the title, the workspace number (only with more than one
workspace) and the window's buttons, round on a plate
(`.overview-label-btn`): Focus (`.overview-label-focus`, the eye —
`togglePluginFocus`, `is-active` while focused) and Close
(`.overview-label-close`), which closes that window and lets the others close
ranks.

On a phone the switcher is a 3D carousel (`carouselLayout()` /
`carouselCard()` in `overviewGrid.js`): the window that was on screen in the
middle at about 72% of the width, its neighbours beside it, smaller and
turned toward the middle (`rotateY` about their centre), peeking in from the
edges. The label above a card is just the app's icon and name. A finger:

| Gesture | Does |
|---|---|
| sideways swipe | moves along; it settles on the nearest card, or the next one for a flick (`carouselSnap`) |
| tap | opens that window |
| swipe a card up | closes its window: the card leaves through the top and the others close ranks |
| swipe a card down | puts its window in focus for the assistant, or out of it (`togglePluginFocus`); the card springs back wearing (or losing) the focus frame |

While a card travels, the edge it heads for lights up in proportion
(`cardSwipe()`: how far, 0..1, and whether letting go acts; a flick acts
early): `.overview-edge--close`, a red glow along the top with an x, and
`.overview-edge--focus`, the focus palette (`--focus-bar`) along the bottom
with the eye. Both get `is-armed` once letting go will act. A swipe down is
an elastic that runs out before the card leaves the screen, always past the
distance that acts (`pullDown()`, a short landscape screen too). The room
between the cards (the backdrop) takes the same swipes, a touch while a card
is still leaving finishes its close first, a touch the system cancels acts on
nothing, and the left-edge Back swipe stands down while the switcher is up
(Back and Escape still close it). A window put in focus shows its frame on
its card at once, whatever the layout. Editorial and
Dusk drop their receding frame on a phone, so the carousel has the screen.

How the cards travel follows the motion language (`<html data-motion>`,
`MOTION` in `overviewGrid.js`): `kinetic` arrives fast and exponentially in a
pronounced cascade, `fluid` on a spring that overshoots a little, `depth` on
a soft curve out of a blur. Windows that were not on screen (the phone's other
windows) grow in from a little smaller as they fade in.

For theming, the document element carries `--overview-p` (0..1, every frame),
and `data-overview="opening|open|closing"`. The chrome
classes are styled structurally from tokens only (`web/css/overview.css`).
A tap on a card (released without dragging) closes the overview and then focuses it (switching to its
workspace, which slides); Escape or a click outside the windows closes. The
overview exits real fullscreen first (which it cannot represent honestly) and
blurs focus so typing cannot reach a window behind it.

**Launcher** (`web/js/launcher.js`) is a full-screen app grid over the blurred
desktop — the top-bar tray at full size, same `/api/plugins` list and same
activate/focus paths. Tapping an inactive plugin activates it; tapping an active
one focuses its window. A running app gets a dot under its name. An app that
has something waiting (unread mail, updates to install) announces the count
with a `plugin:badge` event (`{ name, count }`, 0 clears it) and its icon
wears it in the corner (`.launcher-badge`). It follows
the fingers too: `--launcher-p` (and `--launcher-over` past the ends) drives
the panel's fade and drop, with `data-launcher="opening|open|closing"`.

### Workspace slide

A workspace switch is a full-width carousel
(`web/js/desktop/workspaceSlide.js`): the current workspace's windows leave
with the fingers while the neighbour's come in from the edge, wrapping around
like `switchWorkspace`. Past a last workspace that holds windows the swipe
slides towards an empty desktop; the new workspace is only made on commit, so a
swipe that springs back creates nothing. During a swipe nothing changes state: the outgoing
tiles are pinned at their rects and the neighbour's tiles are laid out in place
by the normal layout engine, so both are on screen. A commit restores the
inline styles and calls `switchWorkspace`, whose re-render lands the windows
where they already are (a 200 ms FLIP covers any difference, e.g. a different
master pane); a rollback restores the styles and re-renders the current
workspace. Discrete switches (dots, `Alt+1…9`, `Alt+,`/`Alt+.`) animate the
same slide: `tiles.js` captures the outgoing tiles just before its re-render
and the slide pins them back to animate out. The document element carries
`data-workspace-slide` (`next` or `prev`); per frame only the tiles'
transforms change, so the compositor moves them and nothing is restyled. The
phone layout, a disabled workspace system and a single workspace do not
slide.

Native Browser pages cannot follow DOM transforms, so during a slide the
page is hidden and its picture moves in its place (see the Browser's
window.md). A floating window being dragged gets `will-change: transform`, a
compositor layer of its own, so its paint is moved instead of redone. In the
free "Windows" layout the desktop widgets stay under the windows, without
their backdrop blur, which would be redrawn every frame a window moves over
them.

Native Browser pages cannot follow DOM transforms: the Browser hides them
while `<body>` carries `overview-active`, `launcher-active` or
`workspace-sliding`, and shows them again when the class goes.

---

## Built-in windows

Settings (`web/js/settingsWindow.js`), Plugins (`pluginsWindow.js`) and Chats
(`chatHistory.js`) are built-in windows, not plugin tiles. They share the window
chrome and the UI library, and are opened from the right of the HUD.

The Plugins window (`pluginsWindow.js`, `web/css/plugins.css`) is a software
centre. The window bar holds three views as tabs (the shared `segmented`
control, with a count on Updates): **Explore**, **Installed** and
**Updates**. On the left is Search (Back when a page is open), on the right a
menu with Install from a file, Install activity and Refresh. Pages open over
a view, and Back in the bar, Escape or the phone's Back (`pushBack`) closes
them.

- **Explore** has a hero of featured catalogue apps (the shared `heroBanner`)
  on their first real screenshot. Below it come the categories as tiles, a
  grid of cards picked from the catalogue (not installed first), and the Craft
  suite. A card shows the icon, the name, one line and a round action: Install,
  Update, a ring while it downloads, or a check when it is there. A category
  tile opens that category's cards. Craft apps have their own page with Get
  all.
- **Installed** shows how many plugins there are, how many are on and their
  size, and a bar of the space by category. The updates waiting appear as a
  dark boxed list: the first three, and "See all" for the Updates tab. Then
  every installed app is a row of a boxed list, with its version, its line, a
  ⋮ menu (Open, About, In the bar, Remove) and its switch.
- **Updates** starts with the system and Ollama (`systemUpdates.js`: the
  ring, the meters and a row per package). The apps follow, each with its
  versions and a download button, then Update all, Check for updates and the
  automatic-update switch.
- **An app's page** has a 96 px icon, the name, "publisher · category ·
  version", and the one action it offers now, with a bar while it installs.
  Next come its screenshots in a row that scrolls, with arrow buttons. A row
  of facts follows: Signed, download size, version (→ the new one), category,
  status, or AI control for a Craft app. Then the description and a "What's
  new in X" box with the changes of that version. Last are its settings: AI
  control, Turned on, In the bar, Opens as, links and Remove (with a
  confirmation).

The texts, changes and screenshots come from the catalogue's store pages,
served by the server in the user's language (see
[process plugins](../plugins/process-plugins.md#store-pages)). A catalogue
summary that starts with the app's name ("Music: …") is shown without it
under the name. Screenshots are fetched with the session token from
`/api/plugins/catalog/screenshot/:sha256` into object URLs.

While the catalogue is polled during a download only the percentages (row
lines, rings, the page's bar) are patched in place. The page is otherwise
rebuilt when what it shows changes, cascading in with `listReveal()`.

Craft icons come from `/api/plugins/store/icon` (so they show before the
install); every other colour is a theme token.

## Preferences

Desktop state is stored per user via `/api/preferences`:

| Key | Effect |
|---|---|
| `desktop.layout` | `tiling` / `columns` / `windows`. |
| `desktop.workspaces` | Workspace count / assignments. |
| `session.remember` | Restore the previous desktop on sign-in. **Off (default)** = fresh session: the boot reset drops the previous activations, stops every Craft MCP server, and no window is restored; deactivating mid-session deletes the activation instead of remembering an "off". **On** = restore exactly what was left: enabled plugins plus the saved windows, positions, focus and fullscreen. |

With **remember off**, `app.js` calls `resetSessionPlugins()`
(`web/js/activePlugins.js`) before `initApp()`: the server drops this user's
`enabled = 1` session activations (`PluginManager::reset_session_activations`,
`POST /api/plugins/session/reset`) and stops every running Craft MCP server, and
`tiles.js` starts with an empty `openWindows` — no windows, no plugin surfaces
loaded beyond the session's own activations. With **remember on**, only the
windows the saved workspace list contains are reopened: a plugin being enabled
never opens a window by itself.
| `ui.theme.name` | Active theme. |
| `appearance.*` | Accent + gradient. |
| `desktop.surface.window_background` | The blurred window glow. |
| `power.*` | Power mode + low-power AI. |
| `remote.autostart` / `remote.enabled` | Remote access. |

See [`web/js/preferences.js`](../../web/js/preferences.js) and
[configuration](../configuration.md).

## Theming & notifications

Windows are styled by the active theme's tokens/components and use the shared
icon library; see [themes & icons](themes-icons.md). The top bar carries a
theme button (`#hud-theme`, `ui/contrast`) next to Settings: one tap switches to
the next installed theme through `switchTheme()`, whose view transition opens
from the button itself (`shellMotion.js`); Settings → Appearance → Theme plays
the same transition from the picker. Events use the core
notification system ([`web/ui/components/notifications.js`](../../web/ui/components/notifications.js))
and the `notify()` helper.

### Notification center

Every `notify()` call is kept, newest first, in the notification center
([`web/js/notificationCenter.js`](../../web/js/notificationCenter.js)): a
bell (`#hud-notifications`, `ui/bell`) sits before the clipboard button with
an unread count, and its popover lists the last 100 notifications grouped
into Today and Earlier. The history lives in `localStorage`
(`shiny.notifications.v1`), so a reload keeps it. Opening the popover marks
everything read; a row's x removes it, the trash icon clears them all. On a
phone the bell moves into the control centre with the rest of `#hud-top`,
and the control button shows a dot while something is unread.

A notification can say what it is about, and then a click on its banner or
on its row opens it. The targets, first match wins:

| Option | Opens |
|---|---|
| `onOpen` | a function, called on click (this page only; a row after a reload falls back to the next target) |
| `action` | an action string, dispatched as `app:notification-action` like an action button. From the history the handler gets the caller's own fields back (`tasksTaskId`, `feedsItem`, …) |
| `plugin` + `open` | the plugin's window, through `openPluginWith(plugin, open)`: `plugin:focus` with `{ name, ...open }`, also left in `window.__pendingPluginFocus` for a window that mounts a moment later |
| `core` + `section` | a built-in window (`openCoreWindowSection('plugins', 'updates')`) |

`history: false` keeps a notification out of the center: a prompt that
means nothing once answered (the assistant's approval notice), a progress
line (a browser download starting).

The bell-off icon in the popover is Do not disturb (`setDoNotDisturb()` in
the UI library, kept in `localStorage`): banners stop showing but still land
in the center, and critical ones, such as a ringing alarm, still show. This
is separate from the quiet mode screen recorders turn on (`setQuiet()`),
which holds banners and shows them when the recording stops.

Events: `app:notification-posted` (`{ id, notification }`) for every call,
shown or not; `app:notification-open` when a banner with a target is
clicked; `notifications:changed` (`{ unread }`) when the history changes.

## Source map

| Path | Role |
|---|---|
| [`web/js/desktop.js`](../../web/js/desktop.js) | Workspace/layout model. |
| [`web/js/tiles.js`](../../web/js/tiles.js) | Tile grid + window chrome + glow. |
| [`web/js/fullscreen.js`](../../web/js/fullscreen.js), [`fullscreenBubble.js`](../../web/js/fullscreenBubble.js) | Fullscreen + chrome reveal. |
| [`web/js/overview.js`](../../web/js/overview.js), [`launcher.js`](../../web/js/launcher.js) | Overview + launcher. |
| [`web/js/gestures.js`](../../web/js/gestures.js), [`gestureTransition.js`](../../web/js/gestureTransition.js) | `trackpad:gesture` mapping + progress-driven transitions. |
| [`web/js/desktop/workspaceSlide.js`](../../web/js/desktop/workspaceSlide.js) | Workspace carousel. |
| [`web/js/contextMenu.js`](../../web/js/contextMenu.js) | Right-click engine. |
| [`web/js/nativeOccluders.js`](../../web/js/nativeOccluders.js) | Core surfaces cut out of a native page's mask. |
| [`web/js/hudLeft.js`](../../web/js/hudLeft.js), [`hudPlugins.js`](../../web/js/hudPlugins.js), [`hud*.js`](../../web/js) | HUD sections + chips. |
| [`web/js/keyboard.js`](../../web/js/keyboard.js) | Virtual keyboard chrome. |
| [`web/js/gate.js`](../../web/js/gate.js), [`lockScreen.js`](../../web/js/lockScreen.js), [`css/gate.css`](../../web/css/gate.css) | Sign-in and lock screen stage; the lock screen. |
| [`web/ui/appearance.js`](../../web/ui/appearance.js) | Accent/gradient, and the focus palette (`--focus-ring`, `--focus-bar`). |
| [`web/js/settingsWindow.js`](../../web/js/settingsWindow.js), [`pluginsWindow.js`](../../web/js/pluginsWindow.js) | Built-in windows. |

Related: [web UI](web-ui.md) · [themes & icons](themes-icons.md) ·
[host panels](../host/README.md).

## Implementation boundaries

The `desktop.js` public entrypoint forwards to `desktop/workspaces.js`, which
owns workspaces, focus, fullscreen, persistence and desktop commands. A layout
controller in `desktop/layout.js` owns rendering and geometry, with floating-window
pointer handling in `desktop/interactions.js`. The controller accesses the same
session-owned state; this refactor changes no workspace or preference formats.
The fullscreen behavior suite continues to exercise the public entrypoint.
