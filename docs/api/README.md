# API reference

Base URL: `http://<host>:<SERVER_PORT>` (default `8080`). Per-user installs use
`8080 + uid − 1000`.

The live route table is [`src/api/mod.rs`](../../src/api/mod.rs); when a detail
here disagrees with the code, the code wins. Area-specific references:

- [Auth & profile](auth.md)
- [Chat & agent](chat-agent.md)
- [Voice](voice.md)
- [Host](host.md)
- [Travel](travel.md)
- [Printing](print.md)
- [Users](users.md)
- Desktop search (`/api/search/local`, `/api/search/local/status`,
  `/api/search/local/rebuild`, `/api/search/items` for plugins): see
  [desktop-search.md](../core/desktop-search.md).
- Plugin routes: see each plugin's `plugins/<name>/docs/routes.md`.

---

## Conventions

### Envelope

Success responses are a JSON object with a `success: true` flag and a `data`
payload (some older handlers put the payload at the top level or use named
fields like `reply`). Errors use a uniform shape:

```json
{ "success": false, "data": null, "error": "human readable message" }
```

Status codes: `400` bad request, `401` unauthorized, `404` not found,
`500` internal, `502` bad gateway (an upstream service failed).

### Authentication

Every `/api/*` route requires either

- `Authorization: Bearer <token>`, or
- the `shiny_token` cookie (set on login; `HttpOnly`, `SameSite=Lax`, 1 year).

Exceptions: `POST /api/auth/register`, `POST /api/auth/login`,
`GET /api/auth/session`, `GET /api/voice/languages`, and the Vosk model files
under `/api/voice/models/vosk/*`.

### Loopback-only mutations

Host-capability changes (audio, network, Bluetooth, power, display,
brightness/backlight) are accepted **only from the local machine**
(loopback peer). Remote clients can read the panels but every non-GET host route
is rejected by [`host_remote_gate`](../../src/api/mod.rs), and individual
handlers also check `is_loopback`. Remote clients may still **disable** remote
access (Tailscale).

Reads from a remote client generally return `available:false` for host panels so
the UI hides them.

### Streaming

`POST /api/agent` and the host `…/events` routes stream. Agent uses SSE when the
body sets `"stream": true`; host panels use SSE `EventSource` streams that send
the current snapshot first, then changes.

### Plugin routes

Plugin-contributed routes mount only while the plugin is installed. They are
authenticated unless the `RouteSpec` declares `auth = "public"`, and body limits
are lifted for plugin routes so large uploads work. Path params are re-encoded
into a header by core so a plugin's own axum can read them.

---

## Endpoint index

| Area | Routes |
|---|---|
| Auth | `POST /api/auth/register`, `POST /api/auth/login`, `POST /api/auth/logout`, `GET /api/auth/unix-users`, `GET /api/auth/sessions`, `GET /api/auth/session` |
| Profile | `GET`/`PUT /api/travelers/me` |
| Preferences | `GET`/`PUT /api/preferences` |
| Background | `GET`/`POST`/`DELETE /api/background` |
| Fonts | `GET /api/fonts` |
| System | `GET /api/system/version`, `GET`/`PUT /api/system/countme` (the anonymous weekly count, off by default: [data and auth](../core/data-and-auth.md#the-anonymous-weekly-count-countmejson)) |
| Chat | `POST /api/chat`, `GET /api/chat/history`, `/api/chat/conversations…` |
| Plugin builder | `POST /api/plugins/dev/console` (local only: the page reports a plugin window's errors) |
| Agent | `POST /api/agent`, `POST /api/agent/stop`, `POST /api/agent/approve`, `POST /api/agent/answer` |
| AI models | `GET /api/ai/models`, `DELETE /api/ai/ollama/models/:name` (delete from Ollama), `GET /api/ai/thinking`, `GET /api/ollama/models`, `/api/ai/profiles` (saved setups), `/api/ai/local` (local model) |
| Search | `POST /api/search` |
| Artifacts | `GET`/`POST /api/artifacts`, `GET`/`PUT /api/artifacts/:id` |
| Insights | `GET /api/insights/context` |
| Voice | `POST /api/tts`, `GET /api/voice/status`, `POST /api/voice/download`, `POST /api/voice/whisper/download`, `POST /api/voice/qwen/download`, `DELETE /api/voice/{whisper,qwen}/models/:model`, `POST /api/voice/stt/chunk`, `POST /api/voice/stt/close`, `GET /api/voice/languages` |
| Plugins | `GET /api/plugins`, `GET /api/plugins/active`, `POST /api/plugins/install`, `POST /api/plugins/uninstall`, `POST /api/plugins/activate`, `POST /api/plugins/deactivate`, `POST /api/plugins/window/closed`, `POST /api/plugins/session/reset`, `GET /api/plugins/install.log`, `GET /api/plugins/store`, `POST /api/plugins/store/{refresh,install,mcp}` |
| Remote | `GET /api/remote/status`, `POST /api/remote/{enable,rotate,pair,unpair}`, `GET /api/remote/qr`, `POST /api/remote/tailscale/{enable,disable}`, `GET /api/remote/tailscale/qr` |
| Travel | `/api/trips…`, `/api/locations`, `/api/map…`, `/api/navigate/start`, `/api/diary…` |
| Host | `/api/network…`, `/api/audio…`, `/api/battery…`, `/api/bluetooth…`, `/api/power…`, `/api/display`, `/api/pointer`, `/api/physical-keyboard`, `/api/touchbar`, `/api/keyboard/backlight`, `/api/screen/brightness` |

The plugin endpoints (`/api/plugins/*`, remote, etc.) are documented in
[plugin security](../plugins/security.md) and
[remote access](../deployment/remote-access.md).

---

## Static

- `/` serves the SPA shell (`web/index.html`) with a fallback for any unknown
  path.
- `/plugins/<name>/*` serves that plugin's `web/` assets from
  `PLUGINS_DIR/<name>/<web_dir>/`. A `kind = "web"` or `kind = "hybrid"` plugin is served with
  framing allowed (`X-Frame-Options: SAMEORIGIN`, `frame-ancestors 'self'`) so
  the shell can mount its document in a window's iframe; every other response
  keeps `X-Frame-Options: DENY`.
- `/api/voice/models/vosk/*` serves downloaded Vosk model archives.

## Local health and request correlation

`GET /api/health/live` returns `{"success":true,"data":{"status":"live"},"error":null}`.
`GET /api/health/ready` returns the same envelope with status `ready` after a
successful SQLite probe, or HTTP 503 with status `unavailable`. The probe deadline
is one second and optional AI/host services are not dependencies. Both endpoints
are unauthenticated but require a loopback peer without remote proxy markers;
other callers receive HTTP 403.

Responses include a generated `X-Request-Id` for correlation with server tracing.
Queries, authentication headers and request bodies are excluded from request logs.

---

## Plugin notifications

`POST /api/notify` pushes a notification to a user's open desktops. Source:
[`src/api/notify.rs`](../../src/api/notify.rs). The plugin side is
`shiny_plugin_sdk::host::notify` ([process-plugins.md](../plugins/process-plugins.md#host-calls-push-notifications)).

Callers:

- a **plugin process**: header `x-shiny-plugin-token` with the token the
  server gave that process start (`SHINY_HOST_TOKEN`), from the machine
  itself (loopback, no remote marker). The plugin is named by the token;
  a `plugin` field in the body is ignored. `user_id` is required.
- a **signed-in user** (Bearer token or cookie): `plugin` must name an
  installed plugin; the notice goes to the caller's own desktops only (a
  different `user_id` is `403`).

Body (at most 16 KB):

| Field | Type | Notes |
|---|---|---|
| `user_id` | string | plugin callers: the account to notify |
| `kind` | `alarm` \| `timer` \| `reminder` \| `info` | alarms and timers ring until closed, reminders chime once, info is silent |
| `title` | string | up to 200 characters; required unless `title_key` is set |
| `body` | string | up to 1000 characters |
| `title_key`, `body_key` | string | catalogue keys under `plugin.<name>.`, shown in the user's language (the text is the fallback) |
| `params`, `count` | object, integer | parameters and plural count for the keys |
| `sound` | string | a tone id (`classic`, `chime`, `digital`, `gentle`, `bell`) |
| `action` | `{ args: {...} }` | clicking opens the plugin's window with `plugin:focus` `{ name, ...args }` (args up to 4 KB) |
| `dedupe_key` | string | a desktop shows one notice per key within ten minutes |

Reply: `{ success: true, data: { delivered } }`, the number of open desktops
the notice went to (`0`: none; it is not stored). `400` invalid notice, `401`
unknown caller, `413` too large, `429` rate limit (a burst of 20 per source,
then one every three seconds).

Desktops receive the notice as a `notify` event on
`GET /api/events?topics=notify` (fields above plus `id`, `plugin`, `at`).
`GET /api/system/version` lists `"plugin-notify"` in `data.capabilities` on
servers that have this route.
