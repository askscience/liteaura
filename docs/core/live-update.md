# Live update

An update shows without a restart. Four pieces take part; each one is small
and can be read on its own.

## What changes on disk, and who notices

| Changed on disk | Who notices | What happens |
|---|---|---|
| A plugin's code (`plugin.toml`, the cdylib, `migrations/`, `skills/`) | `application::plugin_watch` every `PLUGIN_WATCH_SECS` (10), or `POST /api/plugins/rescan` | The plugin is registered again: migrations run, the old library is retired (kept mapped, never `dlclose`d), its tools and routes are replaced, the router is rebuilt. Files that are refused (a library built for another host) are not tried again until they change. |
| A plugin's `web/` | The page, through the `digest` in `GET /api/plugins` and `/api/system/version` | The window's module URL changes (`plugin.js?v=<digest>`), so the next import loads the new code. A visible window is rebuilt in place only when its surface has `saveState()`/`restoreState()`; otherwise on close and reopen. |
| The core `web/` tree | The page, through `web` in `/api/system/version` | The desktop is stashed in `sessionStorage` and the page is reloaded once, **never in sight** (see [Unseen](#unseen)); every window comes back, also with "Remember my workspace" off. |
| `/usr/bin/shiny` (the server) | The Plugins window's Updates section after apt (`binaryReplaced` in `/api/system/version`) | `POST /api/system/reexec`: the server drains, closes its pool and `exec`s the new binary in the same process with the listening socket inherited (`SHINY_LISTEN_FD`). The pid does not change; the port never closes. |
| `/usr/bin/liteaura` (the kiosk shell) | The shell itself (`liteaura_core::binary`) | It exits with code 44 when the page posts `liteaura:locked`; the session script relaunches it at once, behind the locked screen. |

## Fingerprints

`src/plugins/digest.rs` hashes relative path, size and mtime of every regular
file — no content is read, so a walk of a thousand files costs a few
milliseconds. A plugin has a *code* digest and a *web* digest, combined into
the `digest` the page sees. The server binary's fingerprint (`build` in
`/api/system/version`) is taken once at startup; the file on disk is compared
with it to tell a replaced binary (`binaryReplaced`).

## The page: `web/js/liveUpdate.js`

- Every 20 s, and when the document becomes visible, it reads
  `/api/system/version` and compares with the last answer.
- `api.js` dispatches `server:unreachable` when a request cannot reach the
  server at all. The module then shows one "Reconnecting…" toast and polls
  every second; when the server answers again it dispatches
  `server:reconnected` (streams that need it reconnect on their own) and
  compares at once.
- A changed plugin digest → `invalidatePluginCatalog()` at once (a closed
  window opens with the new code), and `plugins:changed` with
  `detail.updated = [names]` when it can go unseen; `tiles.js` does the rest.
- A changed `web` digest → `stashDesktopForReload()` then the reload, when it
  can go unseen. `preferences.getWorkspaces()` returns the stash exactly once
  in fresh mode, and `app.js` skips the fresh-mode plugin reset for that boot.
- A changed `build` alone changes nothing on the page.

## Unseen

Nothing reloads under someone's hands: no timer, no notice. An update (a
package upgrade replacing `/usr/share/shiny/web`, a plugin from the
catalogue) waits until the screen is locked and resting on its clock (not
while the password is being typed) or the page is hidden, and nothing is
playing. A remote browser tab therefore reloads only while it is out of sight.

On the kiosk the reload itself never reaches the glass either. The shell
advertises `__liteauraCaps.stage`; the page posts `liteaura:stage` instead of
reloading, and the shell (the stage view in `crates/liteaura/shim/liteaura.cpp`):

1. loads `/?stage=1` in a second view **underneath** the app view. In stage
   mode `app.js` boots only language, theme, appearance and background and
   shows the lock screen at rest (`lockScreen.showStageLock`); the view takes
   no input, is muted, and its bridge forwards nothing but
   `liteaura:stage:ready`;
2. on that message raises the stage view over the app view and reloads the
   app view below it;
3. takes the stage view away when the reloaded app has restored its own lock
   from the server and posts `liteaura:stage:ready` in turn.

What is on screen throughout is a live lock screen, old then new (about two
seconds in between, measured). Unlocking before step 2 aborts the stage and
the update waits for the next lock; a stage that is not ready, or an app that
does not come back, within 25 s is dropped; the page tries a staged reload
twice, then reloads plainly behind the lock.

## The server swap

`application::reexec`:

1. `POST /api/system/reexec` (loopback only, never from a remote client)
   sets `AppState::reexec`; `main` waits until no assistant turn is running
   (`TurnRegistry::running`, at most ten minutes).
2. The ordinary shutdown path runs: stop accepting, drain for up to 10 s,
   stop workers, close the pool.
3. The listening socket, dup'd at startup, loses close-on-exec and the
   process `exec`s `exe_path()` (the `/proc/self/exe` link with its
   ` (deleted)` suffix stripped) with `SHINY_LISTEN_FD=<fd>`.
4. The new `main` finds the variable, takes the socket with
   `inherited_listener()` instead of binding, and continues. Connections
   that arrived during the swap waited in the kernel's accept queue.

Child processes (speech sidecars) survive the `exec`; the new server finds
them on their ports as it does at any start.

## The Updates section

After a successful apt job the Plugins window's Updates section
(`web/js/systemUpdates.js`) calls
`/api/plugins/rescan`, then `/api/system/reexec` when the `liteaura` package
was upgraded or the server reports `binaryReplaced`, and writes each outcome
to the job log: which plugins were loaded again, which are shadowed by a copy
of the user's own (`overridden`), that the server switches when the assistant
is idle, that the shell relaunches at the next lock.

## A page that stops answering

The kiosk shell (`crates/liteaura/src/watchdog.rs`) runs `"1"` in the app view
every 10 s. When no answer has come for 60 s (at least 3 pings), it kills that
view's renderer (only a `QtWebEngineProcess --type=renderer` descended from the
shell) and the ordinary crash path loads the app again; with no renderer to
name it loads the start URL. At most one recovery every 180 s; a new document,
a dead renderer or a shell that itself stalled for 20 s restarts the count.
After a crash the shell turns the Touch Bar light back on, since the new page
only sends changes.

This covers a renderer seen after updates staged behind the lock screen: it
kept running its timers but got no replies, input or frames, so the lock
screen froze and keyboard and touchpad did nothing until it was restarted.

## Limits

- A plugin library must be **replaced, not rewritten**: write the new file
  under another name and rename it into place (dpkg, the plugin installer and
  `scripts/install-plugin-dev.sh` all do). `cp new.so old.so` rewrites the
  file the server has mapped and crashes it (reproduced: segmentation fault on
  the next shutdown).

- A plugin with background work must stop it in `on_unload`, or two copies run
  after a reload (the loader keeps the old library mapped).
- A reload `dlopen`s the new library under a fresh name, a hard link
  `.lib<name>.so.<nanos>` removed right after (`reload_path` in
  `src/plugins/loader.rs`). glibc hands back the library it already loaded for
  a name it has seen, so reopening the same path after an upgrade kept running
  the old code while the digest reported the new one. The first load of a path
  opens it directly.
- The loader keeps at most 100 retired libraries per process; past that a
  restart is needed (the next server swap does it).
- A window without `saveState()` shows the old code until it is reopened.
- An assistant answer in progress is never cut: the swap waits for it.
