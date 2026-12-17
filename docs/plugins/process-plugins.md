# Process plugins and the plugin catalogue

A plugin can run in two ways:

| `runtime` in `plugin.toml` | What ships | Runs |
|---|---|---|
| `dylib` (default) | `libshiny_<name>_plugin.so` | inside the server, loaded with `dlopen` |
| `process` | `bin/<name>` | as its own process, started by the server |

A library plugin shares the server's memory and its Rust ABI (see
[runtime-abi.md](runtime-abi.md)): it only works with the exact server build it
was compiled with, and a crash in it takes the server down. A process plugin
talks to the server over a private Unix socket with a versioned protocol, so:

- a plugin built for an earlier release keeps working with later servers, as
  long as they still speak its protocol version;
- a crash costs only that plugin, which the server restarts;
- it can be published, installed, updated and removed on its own.

Every plugin is a process plugin except **terminal**, **updates** and
**installer**: they manage the server itself, ship in the Debian package and
stay libraries.

A process plugin need not be written in Rust: the plugin builder's Python
kit speaks the same protocol ([builder.md](builder.md#python-plugins)).

Source: [`crates/shiny-plugin-protocol`](../../crates/shiny-plugin-protocol/src/lib.rs)
(the contract), [`crates/shiny-plugin-sdk/src/process.rs`](../../crates/shiny-plugin-sdk/src/process.rs)
(plugin side), [`src/plugins/process.rs`](../../src/plugins/process.rs) (server
side), [`src/plugins/catalog.rs`](../../src/plugins/catalog.rs) (catalogue).

## Writing one

Nothing changes in the plugin's code: the same `impl Plugin` serves both
runtimes. A process plugin crate adds a binary target and a one-line `main`:

```toml
# Cargo.toml
[lib]
name = "shiny_word_plugin"
crate-type = ["rlib"]

[[bin]]
name = "shiny-plugin-word"
path = "src/main.rs"
```

```rust
// src/main.rs
fn main() {
    shiny_plugin_sdk::process::run(shiny_word_plugin::WordPlugin::new());
}
```

```toml
# plugin.toml
runtime = "process"
```

`scripts/plugin-to-process.py <name> <crate::Type> [--idle]` does all three.
`--idle` uses `process::run_with` with `idle_stop`: the server stops the
process after ten idle minutes and starts it again on the next request. Leave
it out when `on_load` starts background work (mail sync, a scheduler, audio),
or keep it and answer the server's idle question
([Staying up, waking up](#staying-up-waking-up)).

Inside the process, all plugin code (tools, routes, hooks, SQLite) runs on the
plugin's **single** runtime thread, as it does for a library plugin
([runtime-abi.md](runtime-abi.md)). The Tokio runtime `run` builds only accepts
connections and hands requests to that thread, so it has two workers, not one
per CPU core. CPU-heavy work belongs in `tokio::task::spawn_blocking`, which
has its own pool.

The process runs in the **server's working directory** (relative paths keep
their meaning) with these variables:

| Variable | Value |
|---|---|
| `SHINY_PLUGIN_SOCKET` | the socket to listen on (the SDK does it) |
| `SHINY_PLUGIN_NAME` | the plugin's name |
| `SHINY_PLUGIN_DIR` | its install directory |
| `SHINY_HOST_EXE` | the server executable (to find helpers installed next to it) |
| `SHINY_HOST_URL` | the server's API on loopback, for [host calls](#host-calls-push-notifications) |
| `SHINY_HOST_TOKEN` | this process start's host-call token (names the plugin) |

Its stdout and stderr go to the server log, prefixed with `[<name>]`.

## The protocol

HTTP/1.1 on the Unix socket. Two kinds of request reach the plugin:

- **Control calls**, `POST` with JSON under `/_shiny/`: `hello` (handshake:
  the server sends its protocol range and config, the plugin answers with the
  chosen version and its tools, routes, skills, persona and context lines),
  `load`, `unload`, `user-registered`, `tool`.
- **Route requests**: the user's request, forwarded unchanged with the route's
  tag in `x-shiny-route-tag`. Identity and path parameters travel in the same
  `x-shiny-*` headers a library plugin reads.

Compatibility rules (written in the protocol crate, which is the promise):

- each side speaks a range of versions; the handshake picks the highest shared
  one, and a plugin with no shared version is not loaded;
- additive changes keep the version: new optional fields with
  `#[serde(default)]`, new control paths a peer may answer with 404; unknown
  fields are ignored on both sides;
- a breaking change raises `PROTOCOL_MAX`, and the server keeps the earlier
  versions for several releases before raising `PROTOCOL_MIN`.

## Host calls: push notifications

A process plugin can tell the user's desktops "show this now" instead of
leaving the event in its database for a top-bar module to poll:

```rust
use shiny_plugin_sdk::host::{self, Notice, NoticeKind};

let notice = Notice::new(user_id, NoticeKind::Alarm, "Wake up")
    .body("Alarm for 07:00")
    .keys(Some("plugin.clock.ring.alarm"), Some("plugin.clock.ring.alarmAt"))
    .params(serde_json::json!({ "time": "07:00" }))
    .sound("bell")                                  // a tone id
    .open_with(serde_json::json!({ "ring": id }))   // clicking opens the window
    .dedupe_key(format!("ring:{id}"));              // shown once per key
match host::notify(&notice).await {
    Ok(receipt) if receipt.delivered > 0 => { /* on screen somewhere */ }
    Ok(_) => { /* no desktop of that user is open: keep it for later */ }
    Err(error) => tracing::warn!("{error}"),        // older host, refused, rate-limited
}
```

- **Kinds**: `Alarm` and `Timer` ring until the banner is closed (the Clock's
  tones: `classic`, `chime`, `digital`, `gentle`, `bell`), `Reminder` chimes
  once and stays, `Info` is silent and fades.
- **Text**: `title`/`body` are plain text; `keys` names catalogue keys under
  `plugin.<name>.` in the plugin's `web/i18n`, with `params` and `count`
  (plural), so the desktop shows the user's language. The plain text is the
  fallback. No long dashes, as everywhere in user-facing text.
- **Click**: `open_with(args)` opens the plugin's window and dispatches
  `plugin:focus` with `{ name, ...args }`; `window.__pendingPluginFocus` holds
  the same object for a window that mounts a moment later.
- **Dedupe**: desktops show one notice per `dedupe_key` within ten minutes,
  so resending after a restart is harmless.
- **Limits**: title 200 characters, body 1000, args 4 KB, request 16 KB; a
  burst of 20 notices per plugin, then one every three seconds.

How it works: the server starts each process with `SHINY_HOST_URL` and a
fresh `SHINY_HOST_TOKEN`; `host::notify` posts to
[`POST /api/notify`](../api/README.md#plugin-notifications) with the token in
`x-shiny-plugin-token`. The server names the plugin from the token (a plugin
cannot speak as another), accepts it only from the machine itself, checks
the notice and relays it as a `notify` event on `/api/events` to the
desktops of `user_id`. Nothing is stored: `delivered` says how many desktops
got it.

On the page, `web/js/pluginNotify.js` first offers each notice to the
plugin's top-bar module as a cancelable `plugin:notify` window event; a
module that draws its own banner (the Clock, with Stop and Snooze) calls
`preventDefault()`. Otherwise core shows it, and it lands in the
[notification center](../core/desktop.md#notification-center): a click on
the banner or its row opens the plugin's window with the notice's
`action.args`. A module that draws its own banner should pass `plugin` (and
`open` or `action`) to `notify()` so its notices open the same way.
`plugin:notify-state`
(`{ connected }`) tells modules when the stream (re)connects, so they can
catch up on anything pushed while it was down.

**Older servers** do not set the variables: `host::available()` is false and
`host::notify` returns an error. A plugin that must also run there keeps its
polling top-bar module and turns the poll off only when
`GET /api/system/version` lists `"plugin-notify"` in `data.capabilities`
(Clock, Tasks and Contacts do this). A library plugin has no host calls.

### Staying up, waking up

Before an idle stop the server asks the process (`/_shiny/idle`) whether it
may stop. The SDK answers from two switches:

- `host::keep_awake(true)`: do not stop now (a timer is about to fire);
- `host::wake_at(Some(unix_ms))`: once stopped, start the process again at
  that time (`on_load` runs as after any start).

Contacts uses `wake_at` to keep its idle stop and still announce birthdays
at 08:00. A process built with an older SDK answers 404 and is stopped as
before.

A process that has not served a user request (a route or a tool) since it
started has an idle stop of at most 90 seconds, whatever it asked for: every
process plugin is started at boot to learn its tools and routes, and an
on-demand one should not then sit idle for its full idle stop. The first
request switches it to its own idle stop. A process woken by `wake_at` that
needs longer asks with `keep_awake`.

## Desktop search

A plugin can offer its items (notes, mails, documents) to the launcher's
search: `search = "titles"` in `plugin.toml` (the default level; `"off"` for
private data), `builder.search(provider)` for one user's full list (asked on
`/_shiny/search-items`), and `shiny_plugin_sdk::search::put_soon` /
`remove_soon` after each write (`POST /api/search/items` with the host
token). The server keeps only what the user allows. See
[desktop-search.md](../core/desktop-search.md).

## Lifecycle

The server's supervisor (`src/plugins/process.rs`):

- starts the process when the plugin loads, waits for its socket and says
  hello; tools and routes register from the answer;
- restarts it after a crash (backoff 1 s, 2 s, 4 s...), replaying `on_load`;
  more than three crashes in a minute and it stays down until reinstalled;
- stops it when idle, if the plugin asked for that and does not object
  (`/_shiny/idle`), and starts it again at the time it named;
- on uninstall or replacement, calls `unload`, then SIGTERM, then SIGKILL;
- stops every plugin process before the server exits or re-executes itself.

A plugin also exits on its own when its parent changes or its socket is
removed, so none outlives the server.

Measured on the development machine (release build): about 5 MB of memory per
idle process, 13 ms from start to ready, under 1 ms per call.

## Packaging and publication

`scripts/stage-plugin.sh <name> <dest>` lays out one plugin as the server
loads it. `scripts/build-plugin-archives.sh` makes one
`<name>-<version>-linux-<arch>.tar.gz` per process plugin (all of them, or
those named in `PLUGIN_NAMES`) and an `index.json` of what it built.

**A plugin is published when its `version` in `plugin.toml` goes up on
`main`**, not with a server release. Raising the version is the act of
publishing, so:

- work in progress goes to `main` **without** touching the version: nothing
  is published and nobody receives it;
- when the plugin is good to ship, raise its version (and note it in the
  CHANGELOG): the push publishes it and every server picks it up within six
  hours;
- a plugin that only needs rebuilding (the SDK it is built with changed) is
  published the same way: raise its version.
- a **new** plugin has no published version, so its first push would publish
  it: while it is in development, put `publish = false` in its `plugin.toml`.
  It then lives on `main` without being offered or packed
  (`scripts/plugin-catalog.py`, `scripts/build-plugin-archives.sh`); remove
  the line when it is ready.
- a plugin whose window is a game built for the web keeps its build output
  out of the repository and brings `plugins/<name>/scripts/build-web.sh`:
  the publish workflow runs it before packing (it needs the
  `wasm32-unknown-unknown` target and the `wasm-bindgen` CLI the game
  pins). A Godot game brings `plugins/<name>/scripts/export-web.sh`
  instead: the workflow fetches Godot `GODOT_VERSION` (set at the top of the
  workflow) and its web export templates, caches them, runs the script and
  refuses to pack the plugin without `web/game/build.json`.

On such a push `.github/workflows/publish-plugins.yml`:

1. reads the published catalogue and finds the plugins whose version in the
   repository is newer (`scripts/plugin-catalog.py pending`);
2. builds only those, in the image the server is built in, and makes their
   archives;
3. merges them into the catalogue (`plugin-catalog.py merge`) and signs it
   with the LiteAura archive key (`index.json.sig`);
4. uploads archives, `index.json` and `index.json.sig` to the rolling GitHub
   release **`plugins`**:
   `https://github.com/askscience/liteaura/releases/download/plugins/index.json`.

A server release (`publish.yml`, on a `v*` tag) no longer builds plugins.
The Debian package ships only terminal, updates and installer, plus
`/usr/share/shiny/default-plugins`, the list every account gets.

### `min_host`: a plugin that needs a newer server

A plugin's executable only needs the protocol, but its window is built from
the server's UI modules (`../../ui/index.js`, `web/js`, the core
stylesheets). A plugin version that uses something added to the server after
its last release must say so in `plugin.toml`:

```toml
min_host = "0.3.1"   # the first server release that has what this version uses
```

The catalogue then offers that version only to servers at 0.3.1 or newer.
It keeps the previous version for the others: an index may list several
versions of one plugin, each server takes the newest it can run
(`Index::offers`), and `merge` drops a version once no server would pick it.
A plugin without `min_host` is offered to every server that speaks its
protocol.

Servers up to 0.2.9 do not know `min_host`. They read
`https://askscience.github.io/shiny/plugins/index.json`, which every release
republishes unchanged from `packaging/plugins-legacy/` (the signed 0.2.9
catalogue): they keep the plugins of their release until the server is
updated.

### Replacing a plugin

A plugin can take over from another one, under a new name:

```toml
name = "music"
replaces = ["radio"]   # plugins this one takes over from
```

`scripts/build-plugin-archives.sh` copies the list into the index entry and
`scripts/plugin-catalog.py` checks it (other plugins' names only). On a
server that understands the field (`src/plugins/catalog.rs`):

- where the new plugin is offered, the plugin it replaces is not offered any
  more (`Index::offers_for`);
- the background maintenance installs the new plugin wherever the old one is
  installed, and treats it as a default where the default list still names
  the old one; a user who removed the old plugin does not get the new one;
- installing the new plugin (by maintenance or **Install**) carries every user's
  activation of the old plugin over (`carry_activation`; a choice the user
  already made for the new plugin wins), then uninstalls the old plugin. Its
  database tables stay, so the new plugin's migrations can read them. A copy
  shipped in the package (system only) is left in place. If a takeover is cut
  short, the next maintenance run finishes it.

Each step is logged to the plugins directory's event log as
`catalog-replace-*`. Servers that predate the field ignore it: give the new
plugin a `min_host` of the first release that has it, and keep the old
plugin's catalogue entry (`merge` keeps it while an older server would pick
it). Data the old plugin kept in the browser, not in its tables, is the new
window's to migrate. A plugin installed by hand from an archive does not
retire anything; only the catalogue path does.

### Checklist: a plugin's UI changes or its version goes up

Every published plugin keeps three things current, so the Plugins window
and the desktop never show something stale:

1. **A widget.** Each plugin with a window has a desktop widget
   (`web/widget.js`, `web/widgets.json`, see
   [widgets](../core/widgets.md)). A new feature worth seeing at a glance
   goes into the widget too.
2. **Screenshots.** When the window's look changes, retake
   `store/screenshots/` (2 or 3, the first is the hero picture). Take them
   headless on a demo server with realistic, non-personal content: English
   UI, light theme, 1440×900, JPEG around 250 KB.
3. **What changed, in every language.** With each version bump, rewrite
   `store/changes.json` for the new `version`: one to three short lines,
   in all 26 interface languages, English required. The window shows them
   only for the version they name, so a bump without this file updated
   shows no changes.

A push with new screenshots, changes or meta texts republishes the store
page on its own; the plugin's archive is rebuilt only when its version goes
up.

### Store pages

Each plugin has a store page in the catalogue, published **without** raising
its version (a push that touches `plugins/*/store/**` or
`plugins/*/web/i18n/**` is enough):

- `plugins/<name>/store/changes.json`: what changed in a version, a few
  short lines in every interface language (English required):

  ```json
  { "version": "0.1.9", "changes": { "en": ["Recent documents in a desktop widget"], "it": ["…"] } }
  ```

  The window shows them only for the version they name, so write the next
  version's changes with the bump that publishes it.
- `plugins/<name>/store/screenshots/*.jpg|png|webp`: two or three real
  screenshots of the window, in name order (the first is the hero picture);
  about 1440×900, at most 4 MB each (aim for 250 KB).
- the localized description and summary come from the plugin's
  `web/i18n/<code>.json` (`plugin.<name>.meta.description|summary`).

`scripts/plugin-catalog.py store <index.json> <out-dir> <base-url>` builds a
bundle per published plugin (`<name>-store-<sha>.json`: texts, changes and
the screenshots' URLs, sizes and SHA-256) and the pictures
(`<name>-shot-<sha>.<ext>`). It points the index entries at the bundles
(`"store": {url, sha256, size}`, which servers that predate it ignore) and
prints the plugins whose page changed (`--check` only prints). The publish
workflow runs it on every publication and uploads the files next to the
archives.

The server fetches a bundle after the index, checks it against the SHA-256
the signed index gives, and caches bundles and pictures by hash in
`<plugins dir>/.catalog-store/`. `/api/plugins/catalog` gives each plugin's
description, summary and changes in the request's language (its base
language, then English), and its screenshots' hashes.
`GET /api/plugins/catalog/screenshot/:sha256` serves a picture after checking
it.

## The catalogue

The Plugin manager's **Explore** view lists what the catalogue offers for
this server: matching architecture, a shared protocol version and a server
new enough (`min_host`). **Install** and **Update** download the archive, check
it against the SHA-256 in the signed index and install it with the ordinary
installer. **Remove** uninstalls it.

The index is trusted only after `gpgv` checks its signature against
`/usr/share/keyrings/liteaura-archive.gpg`, the key APT already trusts.
Archives come only from the release hosts over HTTPS.

In the background (20 s after start, then every six hours; two minutes after
a failure) the server installs the default plugins this account never had and
updates installed ones the catalogue has a newer version of. A default the
user removed is not installed again (`.catalog-seeded.json` in the plugins
directory).

| Variable | Default | Use |
|---|---|---|
| `SHINY_PLUGIN_INDEX_URL` | the `plugins` release URL | another catalogue; a `file://` one needs no signature (a local build) |
| `SHINY_PLUGIN_KEYRING` | `/usr/share/keyrings/liteaura-archive.gpg` | the key the index is checked against |
| `SHINY_DEFAULT_PLUGINS_FILE` | `/usr/share/shiny/default-plugins` | the default list |
| `SHINY_PLUGIN_AUTO_UPDATE` | on | `0` stops the background installs (a machine running its own builds) |

## Development

```sh
cargo build --release -p shiny-word-plugin
scripts/install-plugin-dev.sh word        # copies bin/word and the rest
```

To move a development machine from library plugins to process plugins in
one step (install every rebuilt plugin, turn off catalogue auto-updates,
restart, report what started), run `scripts/switch-to-process-plugins.sh`
from a terminal outside LiteAura after a release build. It is a one-time
step: its catalogue settings go in the systemd drop-in
`~/.config/systemd/user/shiny.service.d/30-plugin-catalog.conf`, which
survives logins (`~/.config/shiny/env` belongs to the session script, which
sets `SERVER_PORT` there at every login). Later plugin builds need only
`scripts/install-plugin-dev.sh <name>` and a rescan, no restart.

A running server loads the new executable when it rescans the plugin
(`POST /api/plugins/rescan`, or the next start). To try the whole catalogue
locally:

```sh
LITEAURA_VERSION=0.3.0 PLUGIN_BASE_URL=file://$PWD/out scripts/build-plugin-archives.sh out
SHINY_PLUGIN_INDEX_URL=file://$PWD/out/index.json shiny
```

`python3 scripts/test-plugin-catalog.py` tests the catalogue script (what is
pending, how versions are merged and dropped).
