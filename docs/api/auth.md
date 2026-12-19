# API — auth, profile, preferences

Source: [`src/api/auth.rs`](../../src/api/auth.rs),
[`travelers.rs`](../../src/api/travelers.rs),
[`preferences.rs`](../../src/api/preferences.rs),
[`background.rs`](../../src/api/background.rs),
[`fonts.rs`](../../src/api/fonts.rs).

See also [data & auth](../core/data-and-auth.md).

---

## `POST /api/auth/register`

Public. Disabled when `SHINY_LINUX_USERS=true` (accounts are then provisioned
from the Linux account on first PAM login).

Request:

```json
{ "username": "alice", "password": "secret", "avatar": null }
```

`username`: 2–32 chars, `[A-Za-z0-9_-]`, normalized to lowercase. `avatar` is an
optional `data:image/...` string under 512 KB.

Response: the `AuthResponse` shape plus a `Set-Cookie: shiny_token=…`.

```json
{
  "token": "<uuid>",
  "traveler": { "id": "…", "username": "alice", "name": "alice", "is_admin": true }
}
```

The first registered account is flagged `is_admin` (informational; core never
gates on it). Plugins are notified via `on_user_registered` so they can
provision per-user state (the Files plugin creates the home folders).

Errors: `400` username taken / invalid; `401` etc.

---

## `POST /api/auth/login`

Public. Accepts `{ "username": "...", "password": "..." }`.

- With `SHINY_AUTH_ENABLED=true`, the real Linux password is verified through
  the root `shiny-auth` helper. A PAM **denial is final**; only an *unreachable*
  helper falls back to the stored hash.
- With `SHINY_LOGIN_SELF_ONLY` (default whenever `SHINY_LINUX_USERS=true`), a
  PAM login is accepted only for the account the server process runs as — every
  plugin executes as this process, so another account's password must not be
  usable here. The greeter is exempt.
- Otherwise the stored Argon2id hash is checked. Legacy unsalted SHA-256 hashes
  are accepted once and transparently upgraded to Argon2id.
- An existing non-empty `auth_token` is reused so a second login does not
  invalidate other sessions.

Response: same shape as register, with the session cookie.

**From another device** (a request that is not loopback, or that came through
a tunnel: `x-forwarded-*` or `x-shiny-remote`), the durable token is never
handed out. The answer is `{ "token": "r-…", "traveler": …, "remote": true }`
and the cookie is cleared: the token names an in-memory remote session
([`auth::remote_sessions`](../../src/auth/remote_sessions.rs)), closed after
8 hours idle, at logout, or when the server restarts. The web client keeps it
in `sessionStorage`, so a new tab or the link opened anew asks for the
password again. The middleware accepts only such a token from another device.

### Greeter mode (`SHINY_GREETER=true`)

This server *is* the machine's login screen, so the endpoint does something
different: it calls the helper's `login-session` op, which PAM-verifies the
password and starts that account's own `shiny-kiosk@<user>.service`. Nothing is
written here — no traveler, no token, no cookie — and the answer is a
"session starting" notice instead of an `AuthResponse`:

```json
{ "session_starting": true, "user": "alice", "display_name": "Alice" }
```

A denial is `401` (`Invalid username or password`); an unreachable helper is
`500`. The login screen shows *"Starting Alice…"* and is then replaced by the
new session. See [the Shiny greeter](../deployment/kiosk-greeter.md).

The body may name another desktop: `{ "username", "password", "session":
"wayland/gnome" }`, an id from `GET /api/auth/sessions`. The helper checks it
as root against the system's session files and starts
`shiny-desktop@<user>.service` instead of the kiosk; no `session`, or
`"liteaura"`, is LiteAura. A child's account always gets LiteAura. A desktop
that is no longer installed answers `400` with `"code": "invalid_session"`.

---

## `GET /api/auth/sessions`

**Loopback only.** The desktops the login screen can start:

```json
{ "sessions": [
  { "id": "liteaura", "name": "LiteAura" },
  { "id": "wayland/gnome", "kind": "wayland", "name": "GNOME", "names": {} },
  { "id": "x11/xfce", "kind": "x11", "name": "Xfce Session", "names": { "it": "Sessione Xfce" } }
] }
```

LiteAura always comes first. The others are the `.desktop` files in
`/usr/local/share/wayland-sessions`, `/usr/share/wayland-sessions`,
`/usr/local/share/xsessions` and `/usr/share/xsessions`
([`crates/liteaura-sessions`](../../crates/liteaura-sessions)), without hidden
entries, entries whose `TryExec` is missing, sway's own entry (sway is
LiteAura's compositor, not a desktop the user picked) and LiteAura's LightDM
entry. X11 desktops are listed only when `xinit` and an X server are
installed. `names` holds the file's `Name[<locale>]` values. Only the greeter
lists other desktops; any other server answers with LiteAura alone.
`LITEAURA_SESSION_DIRS` (colon separated) replaces the directories for tests;
`shiny-auth` never reads it.

---

## `POST /api/auth/logout`

Authenticated. Nulls `auth_token` and clears the cookie (`Max-Age=0`). Because
the cookie is `HttpOnly`, this server response is the only way JS can drop it.
From another device it closes only that remote session (and its screen lock),
never the machine's own sign-in.

---

## `GET` / `POST /api/screen-lock`, `POST /api/screen-lock/unlock`

Authenticated. The screen lock lives in the server
([`services::screen_lock`](../../src/services/screen_lock.rs)), so reloading
the page cannot open it. Each screen locks on its own: the machine's own, and
each remote session.

- `GET` → `{ "locked": bool, "password": bool, "since": unix }`.
- `POST { "password": bool }` locks this screen. Locking again never weakens a
  lock that asks for the password.
- `POST /unlock { "password": "…" }` → `{ "unlocked": bool }`. A lock without
  a password opens with no body; a password lock checks the account's login
  password (10 tries a minute, then `429`).

While a password lock is on, every other authenticated call from that screen
answers `423 { "code": "locked" }`, except `GET /api/travelers/me`,
`GET /api/system/version` and `POST /api/auth/logout`; the client shows the
lock screen on a `423`. The kiosk's lock is kept in
`$XDG_RUNTIME_DIR/shiny/screen-lock.json`, so it also survives the shell
relaunching itself; remote locks end with their session.

---

## `POST /api/auth/verify-password`

Authenticated. `{ "password": "…" }` → `{ "success": true, "data": { "valid": bool } }`:
does the password match the **signed-in account's** login password? A PAM
account (`password_hash = "!pam"`) is checked by the `shiny-auth` helper, a
local one against its Argon2id/legacy hash. Nothing is written and no session
changes. For features that protect data with the login password (the Browser's
password vault calls it over loopback with the caller's own cookie/bearer).
Throttled to 10 checks per account per minute (`429` + `Retry-After`); `500`
when a PAM account's helper is unreachable.

---

## `GET /api/auth/unix-users`

**Loopback only.** Lists the real Linux accounts the login picker can offer.

```json
{ "enabled": true, "greeter": false, "users": [ { "name": "alice", "display_name": "Alice", "uid": 1000, "look": null, "avatar": null } ] }
```

On the greeter each account also says whether it is a child's (`child`, from
the family rules in `/etc/liteaura/family`): the login screen hides the
desktop picker for a child.

On the greeter each account carries the `look` its session published
(`{ "theme", "accent", "gradient": { "id", "angle", "stops" }, "motion",
"updated" }`, see `PUT /api/greeter-look`), or `null`.

`avatar` is the account's profile picture as a `data:image/…;base64` URL, or
`null`. A session server reads it from its own database; the greeter takes it
from the account's published look (it is sent beside `look`, not inside it).

`enabled` mirrors `SHINY_LINUX_USERS`; the list is empty when off. `greeter`
marks the Shiny login screen (see greeter mode above). In a user session with
`SHINY_LOGIN_SELF_ONLY` the list is narrowed to the session's own account — the
picker must not offer logins the endpoint would refuse.

---

## `PUT /api/greeter-look`

**Signed in.** Publishes the look this account picked — `{ "theme": "ink",
"accent": "#4f7cff", "gradient": { "id": "aurora", "angle": 135, "stops":
["#112233", "#445566"] }, "motion": "fluid", "avatar": "data:image/jpeg;base64,…" }`
— for the machine's login
screen, as `/var/lib/shiny/looks/<account>.json`. Only a session server bound
to its Linux account (`SHINY_LINUX_USERS`, not the greeter) writes, and only
for the account it runs as; anything that is not a theme name, a colour, a
gradient of 2–8 colours, a known motion style or a base64 JPEG/PNG/WebP
picture of at most 512 KB is dropped. Answers
`{ "success": true, "published": bool }` — `false` when there is nowhere to
publish (no directory, another server).

---

## `GET /api/auth/session?token=…`

**Loopback only.** The kiosk auto-login: exchanges the per-session token for
the account's durable `shiny_token` cookie and redirects to `/`. Every non-loopback
peer is rejected with `401` (`this endpoint is local-only`).

The kiosk shell **navigates** to this URL, so the response body is what the
screen shows. A loopback caller therefore never gets a JSON error body: a stale,
replayed or rate-limited token redirects to `/` like a successful one, where the
durable cookie keeps the user signed in (or the app shows its login screen). A
raw `{"success":false,…}` page is not a usable kiosk screen.

---

## `GET` / `PUT /api/travelers/me`

Authenticated. Read or update the caller's profile (name, avatar, …). The
`PUT` validates username/avatar with the same rules as registration.

---

## `GET` / `PUT /api/preferences`

Authenticated. Read or write the caller's key/value preferences (a JSON object).
Preferences drive appearance, theme, desktop layout, voice language, power mode,
remote autostart, "remember workspace", etc. The `manager.session_remember`
helper reads `session.remember`; power reads its own keys. Writing
`search.settings` applies the desktop search choice before the request returns
(what is no longer allowed leaves the index; see
[desktop-search.md](../core/desktop-search.md)).

```bash
curl -s localhost:8080/api/preferences -H "Authorization: Bearer $TOKEN"
curl -s -X PUT localhost:8080/api/preferences \
  -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -d '{"ui.theme.name":"pitch"}'
```

---

## `GET` / `POST` / `DELETE /api/background`

Authenticated, **per user**. Serves, uploads and removes the caller's desktop
background image. The upload route raises the body limit to 16 MB.

- `GET` returns the image bytes (or 404 when none).
- `POST` is multipart upload.
- `DELETE` removes it.

Files live under `BACKGROUNDS_DIR` (`data/backgrounds`).

---

## `GET /api/fonts`

Authenticated. Returns the installed font families from fontconfig, used by
the appearance "Global font" picker and the Word font menu. Added alongside
`web/js/fonts.js` and `scripts/install-fonts.sh`.
