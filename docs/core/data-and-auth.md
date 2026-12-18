# Data and authentication

Shiny is a multi-user web app on top of a single SQLite database. This document
is the authoritative description of **how data is stored** (schema, migrations)
and **how a request becomes an identity** (accounts, password hashing, tokens,
sessions, Linux-user binding and the privileged `shiny-auth` PAM helper).

Everything here is derived from the code: [`src/db/mod.rs`](../../src/db/mod.rs),
[`migrations/`](../../migrations), [`src/models/`](../../src/models),
[`src/auth/mod.rs`](../../src/auth/mod.rs), [`src/api/auth.rs`](../../src/api/auth.rs),
[`src/services/auth_helper.rs`](../../src/services/auth_helper.rs),
[`src/services/unix_user.rs`](../../src/services/unix_user.rs) and the
[`shiny-auth` crate](../../crates/shiny-auth/src/main.rs).

> **No separate `users` table.** The identity table is `travelers`; a "user",
> "account" and "traveler" are the same row. There is likewise **no
> `auth_tokens` table** — a single nullable `travelers.auth_token` column holds
> the account's durable token (one active token per account).

---

## Database

### Connection and pool

[`src/db/mod.rs`](../../src/db/mod.rs) resolves `DATABASE_URL` into
`SqliteConnectOptions`:

| Input form | Handling |
|---|---|
| `sqlite://data/traveler.db` | parsed as a sqlx URL; `create_if_missing(true)`. |
| `sqlite:relative/or/absolute.db` | filename taken after the prefix; parent directory is created. |
| bare path / other URL | passed to `SqliteConnectOptions::from_str`; `create_if_missing(true)`. |

`connected`/`connect()` opens **one** connection that is used to run migrations
and then dropped. `init_pool()` opens the real `SqlitePool` with
`max_connections(5)`. The split is deliberate: sqlx caches prepared-statement
column metadata per connection, so if the schema were altered after a pooled
connection had prepared `SELECT *`, the next row read would panic with an index
out of bounds. Migrating on a throwaway connection means every pooled connection
only ever sees the final schema ([`src/db/mod.rs:27-44`](../../src/db/mod.rs)).

Startup order in [`src/main.rs:128-135`](../../src/main.rs):

```rust
let mut migration_conn = db::connect(&config.database_url).await?;
db::run_migrations(&mut migration_conn).await?;
db::enable_wal(&mut migration_conn).await;
drop(migration_conn);
let pool = db::init_pool(&config.database_url).await?;
```

### Write-ahead log

`enable_wal()` switches the database file to SQLite's write-ahead log
(`journal_mode=WAL`). The mode is stored in the file, so the pool and every
plugin process inherit it. The server and the plugin processes all open the
same file: with the rollback journal a write in one of them (a mail sync, the
browser history) blocked every read in the others for its whole length; in WAL
readers and the writer do not wait for each other.

- The switch is **never fatal**. It needs a moment with no other connection on
  the file; when it does not get one, the server logs a warning, runs on the
  rollback journal as before and tries again at its next start.
- Connections on a WAL database use `synchronous=NORMAL` (the core pool, the
  SDK's `ctx.db()` and `ctx.pool()`): a commit no longer waits for an fsync. A
  power cut cannot corrupt the file; it can lose the last commits before it.
  On a rollback-journal database the setting stays at SQLite's `FULL`.
- Two files appear beside the database while it is open: `shiny.db-wal` and
  `shiny.db-shm`. **A copy of `shiny.db` alone is complete only after a clean
  stop**: at shutdown the server folds the log into the file
  (`db::checkpoint`, `PRAGMA wal_checkpoint(TRUNCATE)`). To copy a database in
  use, copy `shiny.db-wal` with it, or use SQLite's backup (`VACUUM INTO`).

### Migration files and runner

Migrations are **not** driven by a sqlx `migrate!` macro or a `_sqlx_migrations`
table. `run_migrations` in [`src/db/mod.rs:46-125`](../../src/db/mod.rs) embeds
each file with `include_str!` and applies it in order, guarding the
non-idempotent `ALTER TABLE` statements with `pragma_table_info` probes.

| # | File | Applied | What it does |
|---|---|---|---|
| 001 | [`migrations/001_init.sql`](../../migrations/001_init.sql) | always (`IF NOT EXISTS`) | `travelers`, `trips`, `locations`, `diary_entries`, `chat_messages` + 5 indexes. |
| 002 | [`migrations/002_artifacts.sql`](../../migrations/002_artifacts.sql) | always | `saved_artifacts` + index. |
| 003 | [`migrations/003_username_avatar.sql`](../../migrations/003_username_avatar.sql) | if `travelers.username` missing | adds `username`, `avatar`; backfills usernames from e-mail; unique index on `username`. |
| 004 | [`migrations/004_admin.sql`](../../migrations/004_admin.sql) | if `travelers.is_admin` missing | adds `is_admin INTEGER NOT NULL DEFAULT 0`; promotes the earliest row. |
| — | inline promotion | every start | re-runs the first-user admin promotion (idempotent). |
| 005 | [`migrations/005_user_plugin_states.sql`](../../migrations/005_user_plugin_states.sql) | always | `user_plugin_states` + index. |
| 006 | [`migrations/006_user_preferences.sql`](../../migrations/006_user_preferences.sql) | always | `user_preferences` + index. |
| 007 | [`migrations/007_chat_conversations.sql`](../../migrations/007_chat_conversations.sql) | always | `chat_conversations` + index. |
| — | inline `ALTER` | if `chat_messages.conversation_id` missing | adds `conversation_id TEXT` (guarded; file 007 does **not** add it). |
| 008 | [`migrations/008_chat_indexes.sql`](../../migrations/008_chat_indexes.sql) | always | index on `chat_messages(conversation_id, timestamp)`. |
| 009 | [`migrations/009_linux_identity.sql`](../../migrations/009_linux_identity.sql) | if `travelers.unix_user` missing | adds `unix_user`, `unix_uid`, `unix_home`, `auth_source`; partial unique index on `unix_user`. |
| 014 | [`migrations/014_chat_agent_state.sql`](../../migrations/014_chat_agent_state.sql) | always | `chat_agent_state`: a conversation's plugin-building language, its plan and a question left open. |
| 016 | [`migrations/016_ai_profiles.sql`](../../migrations/016_ai_profiles.sql) | always | `ai_profiles`: a user's saved AI setups (name, provider, endpoint, key, model), unique by name. |
| 017 | [`migrations/017_agent_transcripts.sql`](../../migrations/017_agent_transcripts.sql) | always | `agent_transcripts`: per chat, the exact messages the agent last sent (with the system prompt's hash) so the next turn, also after a restart, resends them and a prompt cache reads only the new part. Removed with the chat. |

Guards read the schema directly:

```sql
SELECT COUNT(*) FROM pragma_table_info('travelers') WHERE name = 'username'
```

If a future migration needs an unguarded `ALTER`, it must be added to
`run_migrations` with its own probe; re-running `001`/`002`/`005`/`006`/`007`
is safe only because they use `CREATE TABLE/INDEX IF NOT EXISTS`.

---

## Identity: the `travelers` row

There is **no separate `users` table**. The identity table is `travelers`; an
account, user and traveler are the same row.

| Column | Notes |
|---|---|
| `id` | UUID primary key. |
| `name` | Display name. |
| `email` | Unique (legacy field; on PAM provisioning it is `<username>@shiny.local`). |
| `password_hash` | Argon2id PHC string, or `!pam` for PAM-provisioned accounts. |
| `auth_token` | The single durable bearer token (nullable). |
| `username` | Unique, normalized lowercase. |
| `avatar` | Optional `data:image/…` string. |
| `is_admin` | Set for the first account; **never enforced**. |
| `unix_user`, `unix_uid`, `unix_home` | Linux-user binding (migration 009). |
| `auth_source` | `local` or `pam`. |
| `created_at`, `updated_at` | Timestamps. |

## Password hashing

`POST /api/auth/register` hashes with **Argon2id** (`$argon2id$v=19$…`, fresh
salt). Verification also accepts the legacy **unsalted SHA-256** hex hashes and,
on a successful legacy login, transparently rehashes to Argon2id. Unknown or
malformed hashes are rejected. The PAM path (`!pam`) never falls back to a local
hash.

## Tokens, cookies & sessions

- The durable token lives in `travelers.auth_token`; there is **no
  `auth_tokens` table** (one active token per account).
- Login **reuses** an existing non-empty token so a second login (another tab or
  device) does not invalidate other sessions; a token is minted only on first
  login / register.
- The token is returned in the response body (`token`) **and** set as the
  `shiny_token` cookie: `Path=/; SameSite=Lax; Max-Age=31536000; HttpOnly`.
- `POST /api/auth/logout` nulls `auth_token` and clears the cookie
  (`Max-Age=0`) — the only way to drop an `HttpOnly` cookie.
- **Another device never gets the durable token.** A login that is not
  loopback, or came through a tunnel, opens an in-memory remote session
  (`r-…` token, kept in the tab's `sessionStorage`, 8 hours idle) and clears
  the cookie; the middleware accepts only those tokens from another device.
  The same login also sets `shiny_media` (the remote token, `Path=/api/;
  SameSite=Strict; HttpOnly`, no `Max-Age`) for media elements, which cannot
  send a header: it counts only when the browser marks the load
  `Sec-Fetch-Dest: audio|video|image|track` (`auth::remote_token`), never for
  a `fetch` or a form. Logout clears it.
  Each such session, and the kiosk, has its own server-side screen lock
  (`423 locked` until the password). See [auth API](../api/auth.md).
- `GET /api/auth/session?token=…` is the **loopback-only** kiosk bootstrap: it
  exchanges `$XDG_RUNTIME_DIR/shiny-session-token` for the account's durable
  cookie and redirects to `/`. Any non-loopback peer is rejected, so it can
  never be used over Iroh or the LAN. The shell *navigates* to it, so a loopback
  failure (stale, already-redeemed or rate-limited token, no session account)
  also redirects to `/` instead of rendering a JSON error body on the kiosk. See
  [multi-user Linux](../deployment/multi-user-linux.md).

## Auth middleware

[`src/auth/mod.rs`](../../src/auth/mod.rs) accepts either:

1. `Authorization: Bearer <token>`, or
2. the `shiny_token` cookie.

On success it loads the `travelers` row and injects it as an `Extension<Traveler>`
(and passes the user id to plugin routes as `x-shiny-user-id`). Public routes
(`register`, `login`, `unix-users`, `session`, `voice/languages`, the Vosk model
files) bypass it. Host-capability mutations additionally pass
[`host_remote_gate`](../../src/api/mod.rs).

## Linux-user binding

With `SHINY_LINUX_USERS=true`:

- The login name is resolved through **NSS** (`getpwnam_r`) and
  `unix_user`/`unix_uid`/`unix_home` are cached on the row.
- Self-registration is disabled; the first successful **PAM** login provisions
  the account (keyed by `unix_user` and normalized `username`, so an earlier
  local registration is adopted, not duplicated).
- `SHINY_HOME_MODE=real` makes the Files plugin and every export operate on the
  account's real `$HOME`; `virtual` (default) keeps `~/.shiny/home/<id>`.
- `GET /api/auth/unix-users` (loopback-only) lists the human accounts.

[`src/services/unix_user.rs`](../../src/services/unix_user.rs) holds the NSS
lookups and `list_human_users()`; it is a stub on non-Linux platforms.

## The `shiny-auth` helper

A root-owned, socket-activated, **verify-only** process
([`crates/shiny-auth`](../../crates/shiny-auth)):

- Listens on `SHINY_AUTH_SOCK` (`/run/shiny/auth.sock`).
- Exposes only `verify`, `login-session` and `ping`.
- Checks the caller with `SO_PEERCRED`. Every account that signs in is in the
  `shiny` group, so the caller decides what is allowed: an account may
  `verify` **only its own** password; root and the login screen's account
  (`SHINY_AUTH_GREETER_USER`, default `shiny-greeter`) may verify any account,
  and only they may call `login-session`.
- Rate-limits attempts (`SHINY_AUTH_MAX_ATTEMPTS`, `SHINY_AUTH_WINDOW_SECS`,
  `SHINY_AUTH_GLOBAL_MAX_ATTEMPTS`; the login screen has its own global
  budget), reads a request of at most 8 KB within one deadline
  (`SHINY_AUTH_TIMEOUT_SECS`), serves at most 32 connections at once, strips
  control characters from names it logs, and never stores or logs a password.
- Authenticates against the PAM service `SHINY_AUTH_PAM_SERVICE` (default
  `shiny`).
- **A PAM denial is final**: [`auth_helper::verify`](../../src/services/auth_helper.rs)
  returns `Denied`, which rejects the login. Only `Unavailable` (helper
  unreachable) falls back to the local Argon2 hash — so a `!pam` account can
  never be logged into while the helper is down.

Install with `sudo scripts/install-linux-auth.sh` (`--uninstall` restores).

## The `shiny-users-helper` (Settings › Users)

A second root-owned, socket-activated process
([`crates/shiny-users-helper`](../../crates/shiny-users-helper)) creates,
changes and removes people's accounts for the Users page. It is separate
from `shiny-auth`, which stays verify-only.

- Listens on `/run/shiny/users.sock` (root:shiny 0660); the caller is the
  uid from `SO_PEERCRED`, looked up in `/etc/passwd`.
- Ops: `whoami` (name, admin), `list` (administrators only), `check`
  (an administrator's password, for the Settings padlock), `create`,
  `set-password`, `set-admin`, `set-name`, `delete`, `ping`.
- **Administrator = member of `sudo`** (`SHINY_USERS_ADMIN_GROUP`). Account
  changes need an administrator; anyone may change their own password and
  full name. Every change needs the caller's own password (`auth`), checked
  by the helper with PAM, ten tries a minute per caller. Root needs none.
- Only people's accounts (uid 1000..59999 with a login shell); never the
  last administrator (demote or delete), never the caller's own account.
  New names match `^[a-z][a-z0-9_-]{0,31}$` and are not reserved or taken
  (as a user or a group).
- Commands run with fixed paths, an empty environment and no shell:
  `adduser --disabled-password --comment`, `chpasswd` (the password on
  stdin only), `usermod --append --groups` with the person groups that
  exist (`shiny`, `lpadmin`, `scanner`, `audio`, `video`, `bluetooth`,
  `plugdev`, `netdev`) and `sudo` for an administrator, `gpasswd --delete`,
  `usermod --comment`, and for removal `systemctl stop shiny-kiosk@<name>`,
  `loginctl terminate-user`, `deluser`, then, if asked, `rm -rf
  --one-file-system /home/<name>` (only that real folder; `deluser
  --remove-home` would need the full `perl` package). A failed create is
  undone.
- `SHINY_USERS_DRY_RUN=1` reports commands instead of running them;
  `SHINY_USERS_ROOT` (a fake system) is accepted only then.

Tests: `cargo test -p shiny-users-helper` (rules and commands with fakes,
the binary over its socket in dry run) and `scripts/test-users-helper.sh`,
which runs the real commands in a throwaway Debian (mmdebstrap, an unshared
user namespace) and never touches this system's accounts. Installed by
`scripts/install-linux-auth.sh`; units in `packaging/seat/shiny-users.*`.

### Family: child accounts

`create` with `kind: "child"`, `born` (`YYYY-MM`, under 18) and `country`
(ISO 3166-1 alpha-2) makes a child's account: never an administrator,
without `lpadmin` and `netdev`, with starting rules for its age band
(`under-9`, `9-12`, `13-17`). The rules and counters live outside the
child's home, so the child cannot change them
([`family.rs`](../../crates/shiny-users-helper/src/family.rs)):

| File | Mode | Holds |
|---|---|---|
| `/etc/liteaura/family/<user>.json` | 0644 root | rules: `born`, `country`, `band`, `consent`, `web` (`mode` filter/allowlist, `categories`, `family_dns`, `allow`, `block`), `apps` (`allow`, `block`), `time` (`daily_minutes`, `bedtime`), `assistant`, `exceptions` |
| `/var/lib/liteaura/family/<user>.json` | 0600 root | minutes per day and per app (8 days), last tick |
| `/var/lib/liteaura/family/<user>.trophies.json` | 0600 root | trophies earned and given, sharing, the counters and day facts behind them (62 days) |
| `/var/lib/liteaura/family/<user>.tries.json` | 0600 root | sign-in attempts refused at bedtime (written by `shiny-auth`) |
| `/var/lib/shiny/looks/notes/<user>.json` | 0644 root | the newest trophy a parent gave (picture, name, message, time), read by the login screen only when owned by root and at most a week old |
| `/var/lib/liteaura/family/logins.json` | 0600 root | days each account signed in (for "Team play"; written by `shiny-auth`) |

- `list` reports `kind` (`admin`, `standard`, `child`); `whoami` reports
  `child`.
- `family-get` (an administrator, or the child for its own rules): the
  rules, age, band, today's status and the running exceptions.
- `family-set` (administrator + password): the whole rules object,
  validated; exceptions are kept, a new consent is dated that day.
- `family-allow` / `family-revoke` (administrator + password): `what` is
  `site`, `app`, `social`, `minutes` or `bedtime`, `duration` is `hour`,
  `today` or `always` (extra `minutes` are always for today).
- `family-tick` (the child's own server, once per active minute, with the
  app in front): counts the minute and returns `{status, counted, ended}`;
  `status.state` is `ok`, `warn` (5 minutes left), `over` or `bedtime`.
  The server locks the screen at `over`/`bedtime` and stops ticking; if
  activity is still reported 5 minutes later the helper stops
  `shiny-kiosk@<user>`.
- `family-usage` (administrator): the last 7 days, minutes and top apps.
- Trophies ([`trophies.rs`](../../crates/shiny-users-helper/src/trophies.rs)):
  `family-trophies` (the child, or its parent), `family-event` (the
  child's server), `family-share` and `family-seen` (the child),
  `family-give`, `family-give-again`, `family-take-back` (administrator +
  password). `family-tick` also evaluates them and returns the new ones;
  a password the child changes itself counts for "Password champion"
  (only its length and kinds of characters are looked at, never stored).
- At a birthday that changes the band, values still at the old band's
  starting value move to the new band's; the parent's own values stay.
- A rules file that cannot be read keeps the account a child's with the
  strictest values.
- `shiny-auth` reads the same files (`#[path]`) and refuses a child's
  `login-session` at bedtime (`bedtime`) or with no time left (`time_up`);
  the login screen shows why.

#### The web filter in the shell

The LiteAura shell includes the same rules file
([`crates/liteaura/src/family.rs`](../../crates/liteaura/src/family.rs)).
On a child's account every request QtWebEngine makes is checked before the
ad filter, whose on/off switch does not touch it:

1. the parent's running site exceptions allow;
2. `web.block` blocks;
3. in `allowlist` mode only `web.allow` opens;
4. otherwise the host and its parent domains are looked up in the
   category lists the rules and the country's law block, plus `bypass`
   (proxies and VPNs), always;
5. Google, Bing and DuckDuckGo searches are sent to their strict version
   (`safe=active`, `adlt=strict`, `kp=1`); YouTube requests carry
   `YouTube-Restrict: Strict`.

A blocked page opens `web/family-blocked.html` (no buttons: exceptions are
given from the parent's Family pane); a blocked resource inside a page is
not loaded. With `web.family_dns` (on by default) the shell resolves names
only through CleanBrowsing's Family filter over HTTPS, no fallback. The
rules and lists are re-read every few seconds.

The lists are `fst` sets in `/var/lib/liteaura/family-lists/<category>.fst`
(0644), built by `shiny-users-helper --refresh-lists` from the UT1 lists of
Université Toulouse Capitole (CC BY-SA 4.0) and the Block List Project
(Unlicense). `liteaura-family-lists.timer` runs it weekly; it does nothing
while no account is a child, and creating the first child starts a refresh.
A failed download keeps the previous set. About 6 million domains take
around 25 MB.

| Category | UT1 | Block List Project |
|---|---|---|
| `adult` | adult | porn |
| `gambling` | gambling | gambling |
| `dating` | dating | |
| `violence` | violence | |
| `drugs` | drugs | drugs |
| `weapons` | dangerous_material | |
| `social` | social_networks | |
| `chat` | chat | |
| `games` | games | |
| `phishing` | phishing | phishing, scam |
| `bypass` | proxy, vpn, residential-proxies | |

#### Apps and country laws

Each plugin declares an OARS 1.1 age rating in its `plugin.toml`
(`[content_rating]`, see the [manifest reference](../plugins/reference.md)).
The server turns it into a minimum age with the table GNOME's parental
controls use and hides, for a child, a plugin rated above the child's age,
a plugin without a rating, and Terminal, Installer and Updates always. A
copy of LiteAura's own plugins installed before they carried a rating takes
it from the server's built-in table (`FIRST_PARTY_RATINGS` in
`src/services/family.rs`, kept equal to the repository by a test). The
parent's app exceptions and `apps.allow` / `apps.block` come first.

Process plugins learn at the handshake that the account is a child's
(`Hello.child`, `services::is_family_child()` in the SDK): Videos and Feeds
then drop podcast episodes and shows marked explicit, Videos offers no
YouTube, Music hides radio stations tagged adult, and every web search the
SDK makes asks for strict safe search.

The social media age laws (`packaging/family-rules.json`) ship in the
package and ride in the signed plugin catalogue (`family_rules` in
`index.json`, `scripts/plugin-catalog.py family`). The weekly list refresh
checks the catalogue's signature with `gpgv` and keeps the table in
`/var/lib/liteaura/family-rules.json` when it is newer than the packaged
one; the server and the shell read the newest of the two. Only laws with
status `in_force` apply, from their date; a parent's consent lifts a rule
only where the law allows it (`consent_from`).

## Per-user state

| Table | Scope |
|---|---|
| `user_preferences` | Key/value preferences per user (appearance, layout, power, remote). |
| `user_plugin_states` | Per-user plugin activation (`enabled`). |
| `saved_artifacts` | Per-user artifact cards. |
| `chat_conversations` / `chat_messages` | Per-user chat. |
| Plugin tables | Owned by each plugin; scoped by `traveler_id`/`user_id`. |

Two small files in `$LITEAURA_DATA_DIR` (default `~/.local/share/shiny/liteaura`)
belong to the account whose session runs the server: `ai-state` (the "No
slop" switch, read by the session script) and `countme.json`.

### The anonymous weekly count (`countme.json`)

Settings › System › "Count this computer", **off by default**
([`src/services/countme.rs`](../../src/services/countme.rs),
`GET`/`PUT /api/system/countme` `{ "enabled": bool }`). When on, a worker
asks `https://liteaura.eu/countme` (or `LITEAURA_COUNTME_URL`) at most once an
ISO week, with three values only: `v` (the server version), `age` (Fedora's
countme buckets from the first day seen: 1 under a week, 2 under a month,
3 under six months, 4 longer) and `kind` (`live` when `/run/live/medium`
exists, else `installed`). No identifier, cookie or hardware detail. The
file keeps `enabled`, `first_seen` (the mtime of `/etc/hostname`, written by
the installer, or the first start) and `last_week`; a week is marked only
after the site answered. Each account that turns it on counts once, so a
computer where two people turned it on counts twice. The site's side is in
`website/README.md` (Caddy `@countme`, `website/stats.sh`).

## Source map

| Path | Role |
|---|---|
| [`src/db/mod.rs`](../../src/db/mod.rs) | Connection, pool, migration runner. |
| [`migrations/`](../../migrations) | Core schema. |
| [`src/models/traveler.rs`](../../src/models/traveler.rs) | Row + request/response types. |
| [`src/auth/mod.rs`](../../src/auth/mod.rs) | Auth middleware + session token. |
| [`src/api/auth.rs`](../../src/api/auth.rs) | Register/login/logout/session/unix-users. |
| [`src/services/auth_helper.rs`](../../src/services/auth_helper.rs) | PAM helper client. |
| [`src/services/unix_user.rs`](../../src/services/unix_user.rs) | NSS lookups. |
| [`src/services/countme.rs`](../../src/services/countme.rs) | The anonymous weekly count (off by default). |
| [`crates/shiny-auth/`](../../crates/shiny-auth) | The privileged helper. |
| [`scripts/install-linux-auth.sh`](../../scripts/install-linux-auth.sh) | Installer. |

Related: [API auth](../api/auth.md) · [multi-user Linux](../deployment/multi-user-linux.md) ·
[plugin security](../plugins/security.md).

## Migration tracking and preference consistency

Core startup adopts legacy databases with guarded column checks and records the
nine historical migrations in `core_schema_versions` (version, filename, SHA-256,
applied timestamp). Adoption and recording run in one immediate transaction
before the application pool opens. Partial historical column additions are
completed without rewriting the historical SQL files. Later startups verify the
recorded checksums and refuse modified migration files. New migrations must be
added to the ordered registry in `src/db/mod.rs`.

Preference writes now commit all supplied keys together. Existing per-account keys
and string-encoded values are preserved. Plugin activation lookup failures refuse
access and return storage errors to HTTP callers rather than appearing as a
successful empty or fully enabled plugin list.

The frontend shares authentication recovery across JSON, binary and fetch-stream
requests. Concurrent 401 responses share one bounded cookie-session probe. Only a
confirmed 401 from that probe expires the local login; network errors, server
errors and malformed responses retain it. A valid cookie replaces a stale bearer
and permits one retry. API calls reject malformed nonempty JSON responses, including
the shell HTML returned by the static-file fallback.
