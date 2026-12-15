# Shared UI components

**The UI is shared.** Every plugin window is built from this library
(`web/ui`) and laid out by the [Window layout](#window-layout) below, so
all windows look and behave as one system. Music, Clock and Reader are the
reference windows: their window bar holds the sections as a `segmented`
switch with an icon on every option (Music's Library / Radio / Discover),
then the `searchBar`, then the actions as `toolButton`s with at most one
labelled button. Copy their structure, not a neighbour's private look-alike:
no custom tab strips, hand-made pills, private buttons or private search
inputs. When a window needs a control the library lacks, add it here (and
to the inventory below) and use it from there; never ship a private copy.

All first-party window controls come from `web/ui/index.js`. Plugin code owns
its data, actions and domain content. The UI library owns reusable controls,
keyboard and touch interaction, theme tokens and responsive control sizing.
Settings and the plugin manager use the same library.

Import relatively from a served plugin entry point:

```js
import {
  element, toolbar, toolButton, menuButton, input, field, select,
  controlGrid, controlCard, dial, mediaCard, heroBanner, shelf, shelfCard, modal, placePopover, tabStrip, tab,
} from '../../ui/index.js';
```

The import depth must match the served module URL. See the existing plugin
entry point when adding a module; source directories and installed URLs are
not always identical.

## Component inventory

| Purpose | Public exports | Contract |
|---|---|---|
| Actions | `button`, `iconButton`, `toolButton`, `menuButton` | Shared theme, focus, disabled state and motion. Give icon actions a translated `label`. |
| Domain actions | `controlButton` | An unskinned native button with `type="button"` and the shared interaction marker, for keys, cells and other domain layouts. |
| DOM construction | `element(tag, className, text)` | Routes button/input/textarea/select creation through the shared factories; adds layout classes without removing `.ui-*` classes. Replaces plugin-local `h`/`el` implementations. |
| Form controls | `input`, `textarea`, `select`, `selectControl`, `slider`, `checkbox`, `toggle`, `toggleRow`, `searchBar` | `select()` returns a wrapper with `.select` and `.setOptions()`. `selectControl()` returns the actual select for compact toolbars and has `.setOptions()`. Both use the same in-page popup. |
| Labels | `field({ label, control, hint, htmlFor })` | Associates the label with the control, including a wrapped select. Generates a control ID when needed. |
| Numeric dials | `dial` | One control for Image adjustments and Studio parameters: pointer drag, wheel, arrow keys, Home/End, reset, ARIA values and cleanup. |
| Pane stack | `paneStack(root, { panes, compactWhen, onChange })` | A window's panes (a list, a detail, an editor) side by side while wide, one at a time while narrow or on a phone: the floor stays, the others slide in over it with an icon-only Back in their `[data-pane-bar]`. `show(id)`, `back()`, `reset()`, `isStacked()`, `top()`, `destroy()`. See [Panes](#panes). |
| Resize handle | `resizeHandle({ root, pane, prop, min, max, key, label })` | Drag a column edge: a thin strip over the end edge of `pane` (placed in `root`, so a scrolling pane does not carry it) sets the custom property `prop` on `root` in px, clamped to `min`…`max` (`max` may be a function of the root's width), remembered under the localStorage `key`. A hairline in the accent shows on hover and drag; double-click restores the CSS width; arrow keys move it 16 px. Hidden while the root is a stacked `paneStack` or the pane takes no room. Mail's rail and list use it. |
| Pull to refresh | `pullRefresh(scroller, onRefresh)` | A touch screen pulls a list down past its top to reload it: a spinner follows the finger and turns until the promise settles. Returns the remover. Plugins' stage uses it; lists that poll (Mail, Updates) should. |
| Back registry | `pushBack(handler)`, `popBack()`, `backDepth()` | One "go back" for the phone: panes, modals, sheets and floating panels register while open; `phoneShell.js` pops the newest before going home. |
| Layout | `toolbar`, `row`, `stack`, `controlGrid`, `controlCard`, `controlGroup` | Shared arrangement; callers supply content and translated labels. `toolbar(children, { className, label, compact, fold })` supports domain layout hooks; `compact: true` folds the row like a window bar. |
| Selection | `chip`, `segmented`, `swatches` | Chip state has `aria-pressed`; segmented choices support roving keyboard focus and a selection indicator. An option given an `icon` shows it alone on a phone. `swatches` is the same for colours: round swatches (`{ value, color, label }`), an option without a `color` being the "none" choice. |
| Surfaces | `card`, `panel`, `section`, `disclosure` (a section that opens and closes, with head actions), `divider`, `modal`, `sheet`, `tooltip`, `confirmDialog`, `promptDialog`, `formDialog`, `menuSurface`, `menuItem` | Reuse shared surfaces and dialog focus/lifecycle handling. |
| Tabs | `tabStrip`, `tab` | A window's tab strip (Terminal, Browser): `tabStrip({ label, className })` is the window's top bar (`data-window-bar`, `data-compact="off"`); `tab({ label, title, active, onSelect, onClose, closeLabel, leading, className })` is one tab — flat mono capitals, the active one a pill, its close shown on hover, on the active tab and on focus (always on touch). The owner re-renders the strip from its tab list; domain classes go in `className` as layout hooks. |
| Media lists | `mediaCard` | Shared keyboard-activatable artwork card used by Radio and YouTube; accepts title, subtitle, source, position, duration and action. Optional `prefix` retains domain layout hooks. |
| Media home (showcase) | `heroBanner`, `shelf`, `shelfCard` | The "Vetrina" home of Music and Videos. `heroBanner({ items })` is the big banner on top: a picture (or, with `cover`, square artwork on a blurred copy of it) under a scrim, kicker, title, meta and pill actions; several items rotate with dots and an 8 s timer that pauses on hover, focus and reduced motion. `shelf({ title, items, size })` is a titled horizontal row with previous/next buttons (hidden on a phone, where the row scrolls by touch); `size` is `wide` (16:9), `poster`, `square` or `round`. `shelfCard({ title, subtitle, src, badge, duration, progress, live, onClick, onMenu })` is its card, with a source badge, duration, watch progress and a more button. |
| Widget content | `widgetHead`, `widgetMeter`, `widgetEmpty`, `widgetRow`, `widgetStat`, `widgetTiles`, `widgetAction` | The inside of a desktop widget ([widgets.md](widgets.md)): `widgetHead({ icon, label, trailing })` is the small caps line on top, `widgetMeter(v)` a thin progress bar (`.set(v)`, 0 to 1), `widgetEmpty({ icon, text, action })` the centred empty state with an optional pill, `widgetRow({ art, icon, title, subtitle, trailing, onClick })` a list row with artwork, `widgetStat({ value, label, icon })` a big number (`.set(value, label)`), `widgetTiles(items, { columns })` a grid of round tiles with a picture, an icon or initials (contacts, bookmarks), `widgetAction({ icon, label, onClick, tone })` one big round icon-only action (`accent`, `danger`, `neutral`). The card body has `.ui-widget`; `ui-widget--bleed` drops the padding for a picture, `.ui-widget-scrim` holds text over it. |
| Data and feedback | `list`, `listItem`, `stat`, `badge`, `avatar`, `keyValue`, `toast`, `notify`, `spinner`, `skeleton`, `progress`, `emptyState` | Reuse these instead of introducing independent status, loading or empty-state systems. |
| Autocomplete | `autocomplete(input, { source, render, onPick, query, debounce, minChars, label })` | Suggestions under a text input (a combobox): debounced async `source(query, { signal })`, stale answers dropped, the first match active, arrows move, Enter/Tab pick, Escape closes the list but not the dialog around it. `render(item)` gives `{ title, sub, avatar: { name, src } }`; `onPick(item, input)` edits the input (Mail's recipients replace the address being typed). A body-level `listbox` placed with `placePopover`, above modals. Returns `{ close, refresh, isOpen, destroy }`. |
| Popover geometry | `placePopover(popup, anchor)` | Measures the visible viewport, clamps width, chooses above/below placement and limits scrolling height, including a soft keyboard. Call after showing the popup; placement follows scrolling/rotation and releases its observers on close. |
| Motion | `transition`, `disposeMotion`, `revealRegion`, `enterSurface` | Finite, cancellable transitions that respect reduced motion. |
| Timelines | `timeline`, `secondsScale`, `beatsScale`, `formatTimecode`, `wireZoomGestures`, `snapTime`, `bandRuns` | Tracks, clips, ruler and playhead for any editor (Capture's editor). Drag moves a clip (across tracks of the same kind), its edges trim it, things dragged in from outside drop on a track or below the last one, the ruler and empty lanes seek; Ctrl+wheel and every kind of pinch zoom around the pointer (`wireZoomGestures`, also used by Studio's arranger). Only clips in view are laid out. A scale is seconds/timecode or bars/beats; ticks never crowd at any zoom. See [Timelines](#timelines). |
| Audio | `waveform`, `drawWaveform`, `levelMeter`, `meterFrac` | A min/max waveform in a canvas (Studio's `[[min,max]]` or Capture's `{rate,min,max}` peaks; one column per pixel, transients kept; the ink is the canvas colour). The mixer meter Studio introduced: instant attack, ~20 dB/s release, 1.5 s hold, latching clip light; `--meter-bg` tints the well. |
| Quiet mode | `setQuiet(on, owner)`, `isQuiet()` | Do not disturb while something records the screen: notification banners are held and shown when the last owner releases it, so they never end up in a video. |
| Do not disturb | `setDoNotDisturb(on)`, `isDoNotDisturb()` | The user's switch in the notification center: banners are not shown (critical ones still are) but are still recorded. |
| Notification targets | `notify({ plugin, open, action, onOpen, core, section, history })`, `isOpenable(opts)` | A notification with a target opens it on click, from the banner and from the notification center. Give every notification that is about something a target; `history: false` for prompts and progress lines. See [desktop.md](desktop.md#notification-center). |

`toolButton(icon, label, onClick, options)` is the compact icon action. Options
include `danger`, `className`, `variant`, `disabled` and `iconSize`.
A `button()` given both an `icon` and a `label` is marked `.ui-btn--labelled`
and its label becomes its accessible name: on a phone the text steps back
and the icon stands alone, round (see [Phone](#phone)). Give every action
an icon; a text-only button is for the rare case there is no honest icon.
`menuButton({ icon, label, text, onClick, className })` adds the shared menu
chevron and menu ARIA attributes. Its `.caption` is available for an account
name. `menuSurface({ className, onEscape })` and `menuItem({ label, onClick,
disabled, className })` provide a shared menu with arrow/Home/End navigation.
Call `.focusFirst()` after showing and positioning the surface; Escape restores
focus. The owner updates `aria-expanded` when opening/closing its menu.
A menu longer than its max-height scrolls: every direct child of `.ui-menu`,
`.ctx-menu` and the top-bar menus keeps its height (`flex-shrink: 0`), so a
heading or label with an ellipsis is never squeezed under its capitals. A
plugin that needs an inner scrolling list gives that list its own
`max-height` instead of relying on the menu to shrink it.

Do not assign `className` after creating a shared control: that discards its
base classes. Use `classList.add()` for layout hooks. If a reusable component is
missing, add it to this library and migrate similar implementations together.
Editor canvases, spreadsheet cells, audio timelines, terminal output and map
rendering remain domain content.

`await confirmDialog(message)` returns a boolean; `await promptDialog(message,
initialValue)` returns a string or `null` when cancelled. Both use the shared
modal, preserve focus and fit the viewport. Use them instead of blocking native
`window.confirm`/`window.prompt`. Capture any editor selection before awaiting a
dialog; focus moves into the dialog while it is open.

`await formDialog({ title, note, fields, submit, danger, onSubmit })` is the
same modal with several fields (`type: 'text' | 'password' | 'toggle' |
'segmented' | 'select'`, the last two with `options`; each with `label`,
`value`, `hint`, `autocomplete`, `maxlength` and an `onInput(value, values,
controls)` hook). A field with `when(values)` is shown only while it returns
true, re-checked on every change (the child's birth date in Users › Add). `before` puts nodes above the fields (Trophies' suggestions and picture grid), `className` styles the dialog and `onOpen(controls)` runs once it is shown. It resolves to the values or `null`. An async
`onSubmit(values)` that returns a string keeps the dialog open and shows that
string as the error under the fields (a wrong password, a taken name), so the
person can correct it without starting over. Settings › Users and the Account
password row use it.

## Window layout

Every window is laid out the same way; Music is the reference. The window
bar (the direct child marked `data-window-bar`, merged into the title bar)
holds, in this order:

1. **The sections**: the window's top-level switch (`segmented`, an icon on
   every option) — Music's Library / Radio / Discover, Clock's Alarms /
   Timers. A filter of the current list that changes what the whole window
   shows (Notes / Archive / Trash, All / Reading / Finished) is a section
   too. A window whose sections are many or nested keeps them in its rail
   instead (Photos, Tasks), never in both places.
2. **The search**: one `searchBar`, `flex: 1 1 auto; max-width: 420px;
   margin-left: auto` from the window's wrapper class, its placeholder
   saying what it searches. Not in a list column, not on a row of its own
   under the bar. In a compact bar (700px or less, or a phone) the bar
   never wraps: `responsive.css` lets the search shrink to a short pill
   (64px at least) before any action folds, so a window needs no rule of
   its own for that. A window with many sections may instead collapse its
   search to the magnifier until it is used (Reader, Files).
3. **The actions**: `toolButton`s, the primary one first. At most one
   labelled button (`button({ icon, label })`, e.g. New note) when the
   window has an obvious primary action; the rest are icons with a
   tooltip. They fold into the bar's More menu when narrow.

A window whose bar would not fit on a phone keeps the actions it needs
most and lets the rest fold: mark the switch `data-keep` when its sections
are the main way around (Music, Clock, Monitor, YouTube), or
`data-foldable` when a few pinned actions matter more (Calendar keeps New
event and its month arrows, the view switch folds whole into More).
Contextual tools of one section (Monitor's process search and Tree) sit in
the bar too, shown only while that section is open. Document windows
(Word, PDF, Impress, Calc, Studio) start their bar with the document menu
and title instead of sections; a view switch they have is a `segmented`
with icons as well. A window whose top bar is a `tabStrip` (Browser,
Editor, Terminal) keeps its address or tool row under the strip.

The bar's inset is the core's, not the window's: `tiles.css` gives every
merged bar (tab strips aside) the same vertical padding and right inset,
and an 8px gap while the window is wider than 700px, so a window's own bar
rule cannot leave its search touching the edge. Sections never wrap onto
two lines in a bar.

No control label wraps, anywhere: `responsive.css` keeps every `.ui-btn`
label and every `segmented` option on one line in every language. A row of
segments that runs out of room wraps whole segments onto the next line; a
label with really no room ends in an ellipsis. Do not add per-window
`white-space: nowrap` fixes for a translation that wraps: the shared rule
already covers it, and a label that needs more room needs a shorter
translation or an icon-only control.

The body has **no page title**: no large heading naming the window or the
current section ("Notes", "Library", "Today", "Recordings"), and no mono
count kicker beside it ("5 BOOKS"). The selected section in the bar or the
rail already says where you are; counts go in the rail next to the section
(`badge`) or nowhere. What a body may show is content: the title of the
open item (an album, an article, a note), an empty state, a pane's
`[data-pane-bar]` with its Back. A list pane starts with the list.

The responsive harness flags a heading of 20px or more in a window body
outside an open item's view.


With the top bar split, the bar's start shows the focused window's menu, built
from its window bar (web/js/hudWindowMenu.js): its sections, its search and
every labelled action, the folded ones too. Give every icon-only action an
`aria-label` or `title` (the shared buttons do) and keep section switches as
`segmented`, and the menu needs nothing from the plugin.

## Search

`searchBar()` renders a soft pill in the grey of the window bar's own buttons
(the editorial `--ed-pill`): the input is bare and `.ui-search` itself carries
the plate and the radius. The magnifier is a quiet glyph at the start
(`.ui-search-action` — not a button: it returns the caret to the input and is
kept out of the tab order). Selected, the pill turns to the sheet's surface
with a 1px ring in the accent colour drawn inside its edge. Pass `onClear` and a
clear button sits at the end; it shows only while the field has text (the
input's placeholder is hidden).

The pill is 34px by default — the same height as the icon buttons it sits beside
in a window's toolbars — and flat, so its shadow cannot bleed out of the row.
A page-level search opts into a larger one the way Radio does:

```css
.radio-tile .ui-search {
  --search-size: 38px;
}
```

Themes and windows re-skin the field through `--search-plate` (default
`--ed-pill`), `--search-plate-hover` (default `--ed-pill-hover`),
`--search-plate-focus` (default `--bg-elevated`) and `--search-shadow`, instead
of restyling the inner input; window CSS adjusts only the wrapper
(`.browser-address .ui-search { flex: 1 1 auto }`,
`.files-search.ui-search { --search-plate: var(--files-btn) }`).

## Dials and lifetime

```js
const brightness = dial({
  label: t('plugin.image.dial.brightness'),
  min: -100, max: 100, step: 1, value: 0, resetValue: 0,
  onInput: value => preview(value),
  onChange: value => save(value),
});
// A server/automation update repaints silently.
brightness.setValue(25);
// When removing the owning view:
brightness.destroy();
```

Drag and wheel changes call `onInput`; pointer release and the wheel debounce
call `onChange`. Discrete keyboard/reset changes commit directly when
`onChange` exists, otherwise call `onInput`. `format(value)` customizes the
readout and accessible value text. `onCancel` optionally handles Escape.
Home/End move to the range limits; Delete/Backspace and double-click reset.

Call `destroy()` on dials and segmented controls when removing their view, and
on dialogs when their owner is destroyed. Use `createResources()` for owned
listeners, observers and timers. The shared select dismisses when its anchor is
removed, the window resizes, or the visual viewport changes.

## Responsive layout

`ui.css` supplies component geometry, themes supply tokens/skin, `flow.css`
supplies common motion, and `responsive.css` loads last to enforce sizing and
reachability. Theme overrides must preserve these interaction contracts.
Neither a plugin stylesheet nor a theme restyles a shared control's own classes
(`.ui-input`, `.ui-search`, `.ui-select`, `.ui-dial`): the look, metrics, focus
ring and font of those belong to the library and the tokens behind it, so one
window can never drift from the rest. Size and arrange a control from its
window's wrapper class instead (`.browser-address .ui-search { flex: 1 1 auto }`,
`.radio-tile .ui-search { margin: … }`).

Each `.tile` is a named `plugin-window` inline-size container. Use
`@container plugin-window (...)` for pane changes: a small floating/tiled window
needs the same adaptation as a phone. Use viewport height queries for short
landscape screens and `pointer: coarse` for touch target sizing. Do not hide
commands just because a window is narrow.

A direct child marked `data-window-bar` merges into the core title bar, and the
tile manager makes it a compact toolbar (`compactToolbar`, `web/ui/compact.js`):
in a window up to 700px wide, or on a phone, every `.ui-btn` with an icon drops
its text (the label becomes its tooltip and accessible name), menu captions and
status text step back, and the trailing actions that still do not fit move — as
the same elements — into one shared "More" menu (⋯) at the end of the bar. Nothing
is removed and no bar scrolls sideways. Actions fold from the end of the bar
backwards, so put the primary ones first; mark an action `data-keep` to pin it,
and mark a bar `data-compact="off"` when its children are tabs rather than
actions (the browser and terminal strips). A group of buttons folds as its
buttons; a box marked `data-fold` lets the folding reach inside it at any depth
(PDF's clusters within clusters), and anything marked `data-foldable` folds
whole, as it is: a plain button (PDF's zoom readout), a segmented switch (the
Word, PDF and Studio views), a select (Impress's theme, Word's font and size)
or a labelled field (Studio's tempo). The document title in a compact bar
gives way down to 40px before anything else has to fold. A row whose tools are not `.ui-btn`
names them with `compactToolbar(row, { fold: '<selector>' })` (PDF's
formatting row). A window applies the same helper to a
secondary row it owns (`compactToolbar(row)`, as Word's formatting row does), and
may move contextual actions onto its window bar while the bar is compact
(`bar.__compact.isCompact()`, the `compact:change` event). The Browser, whose window bar is its tab strip, keeps its address
row to one line the same way and moves its page actions into its own menu. Desktop-wide bars are untouched. Tab strips that opt out keep the
scrolling row below. Inputs and
selects inside toolbars use compact widths instead of full-form width. Settings
keeps its rail, stage and manifest while the window is wide, drops the manifest
below 1080px, turns the rail into a horizontal scrolling strip below 820px, and
keeps an icon-only rail below 560px — the tabs stay named through
`aria-label`/`title`, and the active one keeps its accent treatment. Mail adapts
its panes, Files keeps its places available in a horizontal strip, and
PDF/Impress move thumbnail rails above their content on narrow windows. Large
document surfaces scroll inside their own pane, rather than expanding the whole
window.

Set `min-width: 0` and `min-height: 0` on flex/grid content panes; give the actual
content pane `overflow: auto`. Keep long labels breakable and use
`minmax(0, 1fr)` or `minmax(min(100%, <minimum>), 1fr)` for responsive grids.
Dialogs use dynamic viewport height and safe-area padding. A custom body-level
menu must use `placePopover()` instead of copying fixed-width coordinates.

Phone switching and workspace suspension persist across portrait/landscape
rotation on coarse-pointer phone screens. Stored desktop workspace layouts are
retained. The virtual keyboard has compact geometry for short landscape screens.

## Panes

A window with more than one pane — a rail or list and a detail, a detail
and its editor — hands them to `paneStack` once, at mount:

```js
const nav = paneStack(shell, {
  panes: [
    { id: 'list', el: listEl },                 // the floor
    { id: 'reader', el: readerEl },             // slides in over it
  ],
  compactWhen: ({ width, phone }) => phone || width <= 700,   // the default
  onChange: ({ id, stacked }) => {},
});
row.addEventListener('click', () => { select(item); nav.show('reader'); });
```

While the window is wide the owner's own grid lays the panes out and
`show()` is a no-op. Narrow, or on a phone (`html[data-phone]`), the root
(`.ui-panes.is-stacked`) becomes a column: the floor (`.ui-pane.is-floor`,
the first pane given) fills it, a sibling that is not a pane — a strip of
folders or sections — keeps its height above it, and every other pane is
absolute, full-size, off to the right until `show(id)` slides it in
(`.is-open`, the motion language's easing, none under reduced motion). A
pane other than the floor gets an icon-only Back prepended to its
`[data-pane-bar]` (mark its header row; `back: false` opts out). Escape, the
phone's Back and a swipe in from the left edge pop the top pane through the
back registry; focus moves into the pane and returns to the opener. The
root dispatches `pane:change`. Call `destroy()` in unmount.

Keep the owner's CSS to layout: the stack owns the sliding, the plate and
the Back. The Plugins window (stage → manifest, stacked under 1080px), Chats
(list → messages, always stacked), Mail, Files, Settings, Calendar and the
other windows use it; see each window's docs.

## Phone

On a phone (`html[data-phone='1']`, see [desktop.md](desktop.md#phone-shell))
every window reads like a phone app, through rules that live in the library
rather than in each window:

- **An action is an icon.** A `.ui-btn--labelled` button (icon + label)
  shows the icon alone, 44px round; a `segmented` option with an icon does
  the same; a menu trigger drops its caption; the Cancel / OK of
  `confirmDialog` and `promptDialog` are two round icons. A text-only button
  is the small size with a 44px hit area; mark one `data-text-ok` only when
  it is genuinely text (a terminal key, a tab).
- **One pane at a time** — [Panes](#panes).
- **No title bar.** `css/mobile.css` hides a title-only `.tile-header` and
  the window controls of a merged one; the window's toolbar keeps the row.
  Close and Focus are gestures on the switcher's carousel: a card swiped up
  closes, swiped down goes in focus (the edge it heads for says which).
- **No bottom action bar.** A window's actions live in its top toolbar, the
  same row it shows on the desktop folded to icons; what does not fit goes
  into the toolbar's More menu (`data-keep` only on the primary action). The
  content reaches the bottom edge, above the shell's safe-area inset. A
  player (media, read-aloud) is content and may sit at the bottom.
- **Back** closes what is open on top before leaving the window.

The responsive harness (below) sets `data-phone` on its phone viewports and
fails a window that still shows a text button, a title bar or a bottom
action bar there.

## Fonts and embedded content

The default UI font is `system-ui`; theme body/display tokens use the operating
system font stack. Editorial and monospace surfaces use generic local stacks.
The Appearance and Word font pickers can still select installed host fonts from
`/api/fonts`. If that list is unavailable, only generic local families are offered.
Do not add Google Fonts, remote font stylesheets or webfont downloads to plugin UI.

Received HTML email is embedded content: preserve its original typography and
styles. Do not inject UI fonts into its iframe. Likewise, a browser page or a
user-authored document is distinct from the surrounding application controls —
and a web-app plugin (`kind = "web"`) owns the whole surface inside its frame,
including its typography.

## Verification

Run `scripts/test-web.sh` for syntax, unit and plugin smoke checks. The additional
`scripts/test-responsive-ui.mjs` suite serves source files through an isolated
local fixture server with fake API responses, mounts actual window modules and
core chrome, and checks phone portrait/landscape, desktop and narrow desktop tiles.
It checks overflow, clipped controls, every settings section, touch/mouse select
menus, email typography and external font requests; on the phone viewports it
loads `css/mobile.css`, marks the document `data-phone`, and fails on a
library button showing text (`textButtons`) or a title bar (`titleBar`). The virtual keyboard
uses its core frontend; Hello has no window.

The browser suite is optional tooling, not an application build dependency. With
Playwright and its Chromium browser installed in a tooling directory:

```sh
SHINY_PLAYWRIGHT_MODULE=/path/to/node_modules/playwright/package.json \
  node scripts/test-responsive-ui.mjs
SHINY_UI_THEME=ink SHINY_PLAYWRIGHT_MODULE=/path/to/node_modules/playwright/package.json \
  node scripts/test-responsive-ui.mjs settings plugins mail
```

`SHINY_UI_SCREENSHOTS` may name an existing output directory. The suite uses
fixtures, so it does not certify live mail servers, media playback, native kiosk
browser embedding, or every possible document. Changes to a plugin's source
must also reach the installed copy before a running installation can load them:
the baseline root (`SYSTEM_PLUGINS_DIR`, the repo's `data/plugins`) is scanned
first, but a same-named plugin in `PLUGINS_DIR` (`~/.local/share/shiny/plugins`
in a kiosk install) **overrides** it, and the override is what gets served. Do
not restart the user's kiosk to refresh source.

## Timelines

```js
import { timeline, secondsScale } from '../../ui/index.js';
const tl = timeline({
  makeScale: (zoom) => secondsScale({ pps: zoom }), zoom: 40,
  tracks: [{ id: 'v1', label: 'Video', kind: 'video', height: 56 }],
  items: [{ id: 'c1', track: 'v1', start: 0, end: 4, label: 'Intro' }],
  renderItem: (body, item, { width }) => { /* thumbnails, waveform */ },
  onMove: (id, { start, track }) => save(...),
  onTrim: (id, { start, end, edge }) => save(...),
  onSeek: (t) => player.seek(t),
});
host.appendChild(tl.el);
tl.setPlayhead(t, { follow: true });
```

The owner keeps the data: the timeline moves an item while it is dragged and
reports the result in `onMove`/`onTrim`; the owner saves and calls
`setItems` with what the server returned. `minStart`/`maxEnd` bound trims (a
clip cannot reach before its media's start), `canDrop` says which tracks
accept an item, `markers()` draws marks and ranges (`className: 'is-cut'`
hatches a range proposed for removal), and an item with `ghost: true` draws
dashed (a proposal not yet accepted).

Editing tools: `mode()` answers `select`, `razor` (a click calls
`onRazor(id, t, e)`), `slip` (a drag calls `onSlip(id, { delta })` and leaves
the clip in place) or `slide` (a drag moves the clip on its track and calls
`onSlide`); trims report the `mode` too, so the owner can turn an edge drag
into a ripple or a rolling edit. `groupOf(id)` lists items that move with a
dragged one (linked clips, the rest of the selection): they move by the same
delta and `onMove` gets `{ delta, group }`. `snap(t, item)` decides where an
edge lands (`snapTime(t, points, tolerance)` picks the nearest point in
reach). `setBand([{ from, to, state }])` draws a render bar under the ruler
(`ready`, `busy`, `queued`, `partial`, `failed`; neighbours in the same
state join, see `bandRuns`). `headWidth` sets the track head width. Items
with `locked: true` cannot be dragged.

Drops from outside (a media bin, the Files window): `acceptDrop(e, track)`
says whether the drag may land on that track (`null` is the strip below the
last track, shown with `newTrackLabel` while something is dragged over the
timeline, where a drop means "make a new track"); `onDrop({ track, t, event })`
takes it, `t` already snapped. A line and a tinted lane show where it would
land. Only the drag's types are readable during `dragover`, so the owner
remembers what it started dragging.

