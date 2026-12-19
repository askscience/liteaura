# Desktop search

The launcher's search field looks beyond the plugin list: it finds the home's
files and folders, and what the plugins hold (notes, and the other plugins as
they join), as the user types. One full-text index per user lives in the
server's database; the user decides in Settings what goes into it, and the
server enforces that choice before anything is stored.

## What the user sees

- **Launcher** (`web/js/launcher.js`): typing filters the plugins at once, as
  before. From two characters the index answers too
  (`GET /api/search/local?q=`, 160 ms after the last key). The answers fill a
  results block in every launcher style, grouped by where they come from
  (Notes, Files...), at most six per source, as **cards**: photos, videos,
  PDFs and documents show their picture on top (drawn by Files'
  `renderFileThumb`), then a line with the source (the folder for a file)
  and when it changed, the title, and either a passage with the matched
  words or the subtitle. The command palette lays the same cards down as
  rows. Arrows and Enter work as for the plugins. The plugins are found by
  their name in the user's language too (Posta finds Mail).
- **Phone**: the search field stays on top of both home pages (see
  desktop.md, Phone); typing hides the pages and shows the matching apps,
  then the result cards, two per row.
- **Opening a result**: a file opens in its app (`pluginForFile`, Files when
  none); a folder opens in Files (`openWithPlugin({ dir: true })`); a plugin's
  item opens its window with the item's `open` args (`openPluginWith`), so
  Notes opens on the right note.
- **Settings > Search**, a section of its own (`web/js/settings/search.js`;
  Appearance > Launcher links to it):
  - the whole search on or off;
  - the home's files: off, names, or names and contents;
  - hidden files;
  - folders left out;
  - one row per plugin that takes part: off, titles, or titles and contents;
  - the number of items in the index, and a button that rebuilds it.

## Settings

The same search field finds the settings by their name, so "tema", "tap to
click" or "whisper" opens Settings on that field.

- **Order.** In every launcher style the matching plugins come first, then
  the settings found (one group, "Settings"), then the files and what the
  plugins hold. Grid and mosaic switch to this order while a query is typed
  (`is-searching` on `.lg-wrap`/`.lm-wrap`): the open windows and recent
  files step out and only the matching plugins stay.
- **Asking.** `GET /api/settings/search?q=` from two characters, with the
  files' request and whatever Settings > Search says (the settings are not
  personal data: they are always searched). At most six answers, each with
  its section, the label's i18n key, the label in the request's language and
  where it is (`Appearance · Theme & colours`); a section matches on its own
  name (`Music` opens the Music section). Accents and case do not count, and
  the English name works in every language.
- **What matches.** Every word typed must start a word of the label (in the
  user's language or in English), of the heading above it or of its section,
  and at least one must start a word of the label itself: "output engine"
  finds the speech output's engine, "appearance" finds the section, not its
  fifty settings. The exact name ranks first, then names that start with the
  query.
- **Who sees what.** A child's account gets no Assistant, Voice, Images,
  Remote or System settings; Users only for an administrator; Touch Bar only
  on a desktop with one (the launcher drops it).
- **Opening one.** The launcher opens Settings on the section
  (`openCoreWindowSection`), then `revealSetting(section, label)` in
  `settingsWindow.js` finds the field by its label on screen, picks the page
  of a paged panel that holds it, scrolls it to the middle and rings it in
  the accent for a moment (`.settings-found`).
- **No list to keep.** The server reads the settings from the Settings
  sources themselves (`src/services/settings_index.rs`): the sections from
  `web/js/settingsWindow.js`, and in each section's file and the
  `./settings/` files it imports every label written as a literal
  `t('key')` in `field(`, `sliderField(`, `heading(`, `pageHeading(`,
  `toggleRow({ label: … })`, `switchRow(` or `choice(` (a local helper
  ``const tr = (key…) => t(`prefix.${key}`)`` counts too). A setting gets
  the heading of the list that places it. The list is read again when one
  of those files changes, so a new setting is found as soon as it is
  written that way.

## Privacy and defaults

The defaults are light: file and folder names, no hidden files, no contents,
and each plugin at the level its manifest declares (`search = "titles"` for
Notes; a plugin with private data, such as mail, declares `"off"` and the
user turns it on). Contents are read only at the "contents" level.

The choice is the `search.settings` preference (`web/js/preferences.js`
`getSearchSettings`, read on the server by
`src/services/local_search/settings.rs`):

```json
{ "enabled": true, "files": "titles", "hidden": false,
  "exclude": ["Documents/Private"], "plugins": { "notes": "contents" } }
```

Saving it through `PUT /api/preferences` applies it before the request
returns: a source turned off is emptied, a source turned down to titles loses
its bodies, and the whole search off empties the user's index. A refresh in
the background then adds what is newly allowed. Updates a plugin sends are
filtered the same way: nothing is stored for a source that is off, and no
body below "contents". The index never leaves the computer.

## The index

`migrations/015_local_search.sql`:

| Table | What it holds |
|---|---|
| `search_items` | One findable thing per row: `user_id`, `source` (`files` or a plugin name), `item_key` (a path, or the plugin's id), `kind`, `title`, `subtitle`, `body`, `open` (JSON), `stamp` (last change, Unix seconds). |
| `search_fts` | FTS5 over title, subtitle and body (`unicode61 remove_diacritics 2`, prefixes of 2 and 3), kept in step by triggers. |
| `search_sources` | What each source was indexed with: the plugin version and the user's level (or the files settings). A different fingerprint rebuilds the source. |

A query becomes every word as a quoted prefix (`"fattura"* "gen"*`), so user
input is never FTS syntax. Ranking is `bm25` with the title weighted 10, the
subtitle 4 and the body 1, then the newest first. The passage comes from
`snippet()`, the matched words between `\u0002` and `\u0003`.

## Keeping it current

Nothing runs for a user who never searches. A search, or the settings page,
starts a refresh in the background (searches within 30 seconds share one
check):

- **Files** (`files.rs`): the home is walked without following links, at most
  150 000 entries and 16 levels deep, skipping caches, version control, build
  output, the trash and folders left out. Each entry's modification time is
  compared with the index and only what changed is rewritten; what is gone
  leaves. The walk runs again when the last one is ten minutes old.
- **Contents** (`extract.rs`): plain text and code as they are; HTML and XML
  without tags; OpenDocument, Word, Excel, PowerPoint and EPUB through their
  XML parts; PDF through `pdftotext` when poppler is installed. Files over
  8 MB keep only their name; at most 48 KB of text is read and 32 KB kept.
- **Plugins**: when a plugin's fingerprint is missing (first search, a new
  version, a new level), the server asks it for one user's full list
  (`/_shiny/search-items`) and replaces its part of the index. While it runs,
  the plugin sends what changes (`POST /api/search/items`).

`GET /api/search/local/status` reports the counts per source, the plugins
that take part with their default level, and whether a refresh is doing real
work (`indexing`). `POST /api/search/local/rebuild` forgets the user's index
and builds it again.

## A plugin that takes part

1. Declare the default level in `plugin.toml`:

   ```toml
   search = "titles"   # or "contents", or "off" for private data
   ```

2. Register a provider that returns one user's items
   (`shiny_plugin_sdk::search`):

   ```rust
   builder.search(crate::search::all);

   pub async fn all(ctx: Arc<PluginCtx>, uid: String) -> Result<Vec<SearchItem>, AppError> {
       // every item of `uid`
   }
   ```

   An item is `SearchItem::new(key, kind, title).subtitle(..).body(..)
   .open(json!({ .. })).updated(secs)`. Always send the body; the server
   drops it when the user does not allow contents.
   The plugin does not know the reader's language, so a subtitle holds
   names, dates, numbers and signs, never words (`♪ 12`, not "12 tracks").

3. After each write, send the change without waiting for it:
   `search::put_soon(uid, vec![item])`, `search::remove_soon(uid, keys)`.
   Both do nothing under an older server or in tests.

4. In the window, open the item from its `open` args: read
   `window.__pendingPluginFocus` when the window mounts and listen to
   `plugin:focus` (see `plugins/notes/web/plugin.js` `showNote`).

When the core itself writes a plugin's tables (the trip and diary routes write
Traveler's), it calls `local_search::invalidate(state, user, plugin)`: the
next refresh asks that plugin for its full list again.

A plugin built before the desktop search answers 404 to the full-list call;
the server records it and asks again after the plugin's next update. Notes is
the reference (`plugins/notes/src/search.rs`).

## Source map

| File | Role |
|---|---|
| `src/services/local_search/mod.rs` | Refresh, plugin lists and updates, settings changes, the search |
| `src/services/local_search/settings.rs` | The `search.settings` preference and its defaults |
| `src/services/local_search/store.rs` | Tables, FTS query, grouping per source |
| `src/services/local_search/files.rs` | The home's walk and diff |
| `src/services/local_search/extract.rs` | Text out of files |
| `src/api/local_search.rs` | The HTTP routes |
| `src/services/settings_index.rs` | The settings read from the Settings sources |
| `src/services/settings_search.rs` | Matching a query to settings |
| `src/api/settings_search.rs` | `GET /api/settings/search` |
| `crates/shiny-plugin-protocol` | `SearchItem`, `SearchItemsRequest/Reply`, `SearchUpdate`, `paths::SEARCH_ITEMS` |
| `crates/shiny-plugin-sdk/src/search.rs` | Provider, `put`/`remove` and their `_soon` forms |
| `web/js/launcher.js` | Results in the launcher, settings first |
| `web/js/settingsWindow.js` | `revealSetting`: a found setting brought into view |
| `web/js/settings/search.js` | The settings group |
| `tests/local_search.rs` | End to end with the Notes plugin |
