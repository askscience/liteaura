# Desktop widgets

Widgets are small live cards on the desktop, under the windows, and on the
phone's home screen above the apps: the clock and weather, what Music is
playing, the video to continue, today's events, open tasks, CPU and memory.
Any plugin can offer some; the user picks which ones to place, where, and how
big, within the sizes each widget allows.

| Module | Role |
|---|---|
| `web/js/widgets/widgetHost.js` | The layer, mounting, edit mode, the widget panel, saving |
| `web/js/widgets/widgetGrid.js` | Pure rules: sizes, the cell grid, collisions, free spots, the stored shape (tested by `web/js/tests/widgetGrid.test.mjs`) |
| `web/js/widgets/coreWidgets.js` | Widgets with no plugin: the clock with the weather |
| `web/ui/components/widget.js` | Content pieces for widgets: `widgetHead`, `widgetMeter`, `widgetEmpty`, `widgetRow`, `widgetStat`, `widgetTiles`, `widgetAction` |
| `web/css/widgets.css` | The cards, edit mode, the bar, the panel, the phone block |

## Where they show

- **Desktop.** `#desk-widgets` sits in `#app` just before `#tile-grid`, at the
  same level, so windows cover it. Cells are 92 px with 14 px gaps; the
  number of columns and rows follows the screen. In the free "Windows"
  layout the widgets stay under the windows; with tiles, or a fullscreen
  window, a workspace that holds a window hides the layer (`is-covered`) and
  the widgets stop polling. On a
  smaller screen than the one a layout was made on, widgets that no longer
  fit flow into the first free spot (`arrange()`): a view, the stored layout
  is not rewritten.
- **Phone.** `launcher.js` puts the block from `phoneWidgetsElement()` on
  the first page of the home screen (Home: nothing else, the recent files
  being Files' own widget; with none, an *Add widgets* button that enters
  edit mode with the list open, `editWidgets(true, { panel: true })`; the
  apps are on the next page): four columns as wide as the screen, as many
  rows as needed. The phone has its own layout.
- Not in the wearable face or the window overview.

## Managing them (as in KDE)

- **Edit mode**: right-click the empty desktop (or a widget) → *Edit
  widgets*; on a phone, press and hold the home screen or a widget. The
  windows step aside, the grid shows as dots, and a bar offers *Add
  widgets*, the layout mode and *Done* (Escape also leaves).
- **The widget panel** (*Add widgets*): every widget of the core and of the
  installed plugins (open or not), with a search, category chips (the plugins'
  categories) and the sizes each allows. Drag one onto the desktop (the drop
  spot shows dashed, red where it does not fit) or click it to place it in
  the first free spot. On a phone it is a bottom sheet and a tap adds.
- **On a widget** in edit mode: drag to move; the round handle bottom right
  resizes, snapping to the widget's allowed sizes and never past its
  largest (the badge reads e.g. `2×2 · max 4×2`); the bin removes it, the
  cog opens its settings when it has any. Widgets never overlap: a drop
  that does not fit is refused.
- **Right-click a widget** (outside edit mode): its settings, *Remove*, and
  *Edit widgets*.

## Same on every workspace, or one per workspace

The bar's layout button (desktop only) switches between **Same on every
workspace** (one shared layout, the default) and **Different on each
workspace**. Per workspace, layouts are saved by the workspace's **number**
(1, 2, 3…): the second workspace shows layout 2 whatever windows it holds,
and removing a workspace lets the next one take its number. Switching to
per-workspace copies the shared layout into each existing workspace that has
none yet; switching back keeps the per-workspace layouts stored for later.

## Saving

One per-user preference, `desktop.widgets` (`getWidgetStore()` /
`setWidgetStore()` in `preferences.js`, synced to `/api/preferences`):

```json
{
  "mode": "shared",
  "shared": [{ "id": "w…", "plugin": "music", "widget": "now-playing", "x": 0, "y": 0, "w": 4, "h": 2, "config": {} }],
  "ws": { "2": [] },
  "phone": []
}
```

`x`, `y`, `w`, `h` are cells; `config` is the widget's own settings
(`ctx.setConfig`). `normalizeStore()` drops anything malformed.

## Writing a widget (plugins)

A plugin declares its widgets in `web/widgets.json`:

```json
{
  "widgets": [
    { "id": "now-playing", "icon": "ui/music", "sizes": ["1x1", "2x2", "4x2", "4x4"], "default": "4x2",
      "name": "Now playing", "description": "The song or station playing, with its controls" }
  ]
}
```

`sizes` are `<columns>x<rows>`; the largest is the maximum. `name` and
`description` are fallbacks for `plugin.<name>.widget.<id>.name` /
`.description` in the plugin's catalogue. `GET /api/plugins` returns the
array as `widgets` when `web/widget.js` exists too, and the panel lists it
whether or not the plugin's window is open.

`web/widget.js` is loaded once a widget of the plugin is placed (with the
plugin's digest as a cache key, so an update remounts it):

```js
import { widgetHead, widgetEmpty } from '../../ui/index.js';
import { apiFetch } from '../../js/api.js';
import { t } from '../../js/i18n.js';

export default {
  'now-playing': {
    mount(el, ctx) {
      // el: the card's body (.ui-widget); add ui-widget--bleed for a picture.
      // ctx.size {w,h}; ctx.config / ctx.setConfig(patch); ctx.open(args)
      // opens the window (args go through openPluginWith / plugin:focus);
      // ctx.visible() and ctx.onVisible(cb) → off: poll only while visible.
      // cb(true) also comes again when the shell returns to the front
      // (focus, page shown; at most every 5 s): reload then, so changes
      // made elsewhere (the API, another device) show at once.
      // config(next) is called after every ctx.setConfig (e.g. from the cog).
      // To drive the plugin without its window (Music's play and next), load
      // the window's module: (await import('../../js/tiles.js'))
      // .loadPluginModule(name) imports it without mounting, the same module
      // the window uses later.
      return { resize(size) {}, config(next) {}, unmount() {} };
    },
    // Optional: entries for the cog and the right-click menu.
    settings(ctx) { return [{ label: '…', checked: true, onClick() {} }]; },
  },
};
```

Draw a layout per size (the card is a size container: `cqw` / `cqh` work),
keep buttons icon only, and put every string in the plugin's catalogue. A
widget that throws shows "Widget not available" without touching the rest.

**Start from the example.** The `hello` plugin carries a small, commented
widget (`plugins/hello/web/widget.js`, a greeting and a counter with a
setting) and its README walks through every file: `widgets.json`,
`widget.js`, `widget.css`, the strings and the test.

### Shared pieces (`web/ui`)

Build the inside from the shared pieces, so every widget looks the same and
follows the theme (`../../ui/index.js`):

| Piece | Use |
|---|---|
| `widgetHead`, `widgetRow`, `widgetEmpty`, `widgetMeter` | The small caps line on top, list rows with artwork, the empty state, a progress bar |
| `widgetStat` | A big number with a label (unread mail, waiting updates) |
| `widgetTiles` | Round tiles with a picture, an icon or initials (contacts, bookmarks) |
| `widgetAction` | One big round icon-only action: record, capture, play (`tone`: accent, danger, neutral) |
| `iconButton` | Every smaller button; give it a `label` (tooltip and screen readers) |
| `fitRows(list)` | After drawing a list, drop the rows that do not fit the card |
| `widgetStylesheet(import.meta.url, id)` | Load the `widget.css` beside the widget module, with its version, once |
| `widgetRecent(spec)` | A whole "recent documents" widget (2x2 rows, 4x2 two columns, 4x4 a big preview): Word, Impress, Calc, Editor and PDF give it only their data and pictures. `widgetTime()` and `editedLabel()` read and print the times |

A plugin's own `widget.css` keeps a prefix (`<plugin>-w-`) and adds only what
is its own. Colours come from the theme tokens (`--text`,
`--text-secondary`, `--accent` with `--accent-contrast` on it), never a
fixed white on the accent: the dark themes use a light accent.

### Talking to the window

A widget reads the plugin's HTTP API (`apiFetch`) and listens to the events
the window already sends (`<plugin>:changed`, `agent:actions` for what the
assistant did). To act in the window it opens it with arguments
(`ctx.open(args)`, the same hand-off as `openPluginWith`): `{ doc_id }`,
`{ new }`, `{ play }`, `{ record }`. When a window is open, the hand-off
arrives as `plugin:focus`; when not, it waits in `__pendingPluginFocus` for
the window's mount. A hand-off can come from anywhere (the assistant, a
link), so a window never does something risky on it alone: Terminal types
a `{ run }` command but presses Enter only when the hand-off carries a
one-time token the Command widget minted in this page.

## The widgets

| Plugin | Widget | Sizes | What it shows |
|---|---|---|---|
| core | `clock` | 2x1, 2x2, 4x2 | The time and the weather, with four days at 4x2 |
| browser | `bookmarks` | 2x2, 4x2, 4x3 | Your bookmarks as tiles, with a search that opens the browser |
| calc | `recent` | 2x2, 4x2, 4x4 | Your latest spreadsheets: tap one to open it, or start a new one |
| calculator | `calculator` | 2x2, 2x3, 4x3 | A pocket calculator right on the desktop; tap the display to continue in the window |
| calendar | `today` | 2x2, 2x3, 4x3 | Today's events and the next few days, each in its calendar's colour |
| capture | `rec` | 2x2, 4x2 | Start and stop a screen recording, see it live and play the last video |
| clock | `alarms` | 2x1, 2x2, 4x2 | The next alarm with its switch, running timers you can pause and the stopwatch |
| contacts | `favorites` | 2x2, 4x2, 4x4 | Your favourite contacts as round tiles; tap one to open it |
| editor | `recent` | 2x2, 4x2, 4x4 | The files you opened last: tap one to edit it, or start a new file |
| feeds | `headlines` | 2x2, 4x2, 4x4 | The latest headlines from your feeds; tap one to read it |
| files | `recent` | 2x2, 4x2, 4x4 | The files you worked on last and their folders, with the free space on the disk |
| happywalk | `play` | 2x2, 4x2 | Your cases so far over a view of the city, and one tap back into the game |
| hello | `hello` | 2x1, 2x2 | A greeting and a counter: the example widget to copy when writing your own |
| impress | `recent` | 2x2, 4x2, 4x4 | Your latest presentations with their covers: tap one to open it, or start a new one |
| mail | `inbox` | 2x1, 2x2, 4x2, 4x4 | Unread mail and the latest messages, with a button for a new one |
| monitor | `system` | 2x1, 4x1, 4x2 | Processor and memory use right now, with their last minute; disk, temperature, network and battery at the large size |
| music | `now-playing` | 1x1, 2x2, 4x2, 4x4 | What Music plays, with its controls and what comes next |
| notes | `note` | 2x2, 4x2, 4x4 | One note on the desktop, written and ticked right here; the most recent or the one you choose |
| notes | `recent` | 2x2, 4x2, 4x4 | Your latest notes, pinned first; a tap opens one in Notes |
| oorbit | `play` | 2x2, 4x2 | Your planet: its era, its people and how close the next age is, with one tap back to it |
| pdf | `recent` | 2x2, 4x2, 4x4 | Your latest PDFs: tap one to read it |
| photos | `frame` | 2x2, 4x2, 4x4 | Your photos one after another, from all of them, an album or this day in past years |
| reader | `reading` | 2x2, 4x2 | The book you are reading, how far you got, and a button to go on where you left off |
| recorder | `record` | 1x1, 2x2, 4x2 | A big record button, the time while recording and the last memo to play |
| screenshot | `shot` | 1x1, 2x2, 4x2 | Capture the whole screen, a region or a window, and open the last shot |
| studio | `projects` | 2x2, 4x2 | Your latest projects and your last render, ready to play |
| tasks | `todo` | 2x2, 2x4, 4x2 | Your open tasks, the ones due first; tick them off right here |
| terminal | `command` | 2x2, 4x2, 4x4 | Your favourite commands: a tap runs one in Terminal and the output shows here |
| traveler | `trip` | 2x2, 4x2, 4x4 | Where you are, how far you went today and how fast, with your last diary entry |
| updates | `updates` | 1x1, 2x1, 2x2 | How many system updates are waiting, with a button to install them |
| videos | `continue` | 2x2, 4x2 | Pick up the videos you stopped halfway |
| word | `recent` | 2x2, 4x2, 4x4 | Your latest documents: tap one to open it, or start a new one |

Each plugin's `docs/window.md` (or README) has a *Widget* section with what
each size shows, where the data comes from and what a tap does.
