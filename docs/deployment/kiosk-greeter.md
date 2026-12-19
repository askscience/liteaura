# The Shiny greeter (no display manager)

The **Shiny greeter** is the machine's login screen: the app's own UI, served by
a Shiny server running as a dedicated system account, with the kiosk starting
for whichever Linux account signs in. There is no display manager (no LightDM,
no GDM): the greeter is a normal systemd unit, the sign-in goes through the
privileged `shiny-auth` helper, and every session is a real logind session.
The seat runs Wayland: sway as a kiosk compositor, the shell as its only
window ([`scripts/liteaura-compositor.sh`](../../scripts/liteaura-compositor.sh),
described in [kiosk-shell.md](kiosk-shell.md)). There is no X server.

Source: [`scripts/install-kiosk-greeter.sh`](../../scripts/install-kiosk-greeter.sh),
[`scripts/shiny-greeter`](../../scripts/shiny-greeter),
[`scripts/shiny-greeter-start`](../../scripts/shiny-greeter-start),
[`scripts/shiny-session`](../../scripts/shiny-session),
[`scripts/liteaura-compositor.sh`](../../scripts/liteaura-compositor.sh),
[`scripts/shiny-seat-stop.sh`](../../scripts/shiny-seat-stop.sh),
[`scripts/shiny-wait-drm.sh`](../../scripts/shiny-wait-drm.sh),
[`crates/shiny-auth/`](../../crates/shiny-auth),
[`src/api/auth.rs`](../../src/api/auth.rs),
[`web/js/auth.js`](../../web/js/auth.js).

---

## The flow

```
boot ─▶ multi-user.target
        └─ shiny-greeter.service            User=shiny-greeter, PAMName=login, vt1
             └─ /usr/local/bin/shiny-greeter-start
                  └─ /usr/local/bin/shiny-greeter
                       ├─ sway              kiosk config, scale 1, log in ~/.local/share/shiny/sway.log
                       ├─ shiny server      SHINY_GREETER=1, 127.0.0.1:8079, no plugins
                       ├─ liteaura --url http://127.0.0.1:8079   (Wayland client of sway)
                       └─ restart liteaura (and the server) if either dies

login screen → POST /api/auth/login {user, password}
   └─ shiny-auth socket, op `login-session`        (root)
        ├─ rate limit + PAM verify (/etc/pam.d/shiny)
        ├─ validate: human account, uid 1000..65533, login shell
        ├─ drop /run/shiny/handover                (handover marker)
        └─ systemctl --no-block start shiny-kiosk@<user>.service

shiny-kiosk@<user>.service                 User=%i, PAMName=login, vt1
   └─ /usr/local/bin/shiny-session
        ├─ sway              same kiosk config, output in the session log
        └─ per-user server + sidecars + boot-token auto-login + liteaura ⇄ server-mode

sign out (Alt+Q, or Log out → `liteaura:logout`, exit 43)
   └─ kiosk unit stops cleanly → ExecStopPost → shiny-seat-stop.sh kiosk
        ├─ rm /run/shiny/handover
        └─ systemctl start shiny-greeter.service      → login screen
```

- Exactly one unit owns vt1 at a time: `shiny-kiosk@.service` conflicts with
  `shiny-greeter.service` (and with `getty@tty1.service`), so starting a kiosk
  stops the greeter, and the next login stops the kiosk. The seat handover
  restarts the compositor, so expect a short black frame.
- The greeter never creates a Shiny account, a cookie or a database row: it
  verifies the password (PAM) and asks for the session to be started.
- The greeter is a *system account*, so it reaches the repo the same way any
  other unprivileged local user does: through the desktop user's home
  directory. That home must be traversable (`o+x`), because the binaries and
  `web/` live inside it. The installer checks this before it installs
  anything.
- The kiosk session is the existing per-user one: its server runs as that user
  on port `8080 + uid − 1000`, and the shell auto-logs in with the loopback
  session token, so the user signs in once — at the login screen.
- Sign-out is a *session* boundary: the app's own sign-in overlay is never the
  machine's login. `liteaura:logout` (exit 43) and Alt+Q both end the session.

## Other desktops

When another desktop is installed (GNOME, KDE Plasma, Xfce: anything that
puts a session file in `wayland-sessions/` or `xsessions/`), the login screen
shows a monitor icon in its top right corner. It opens a menu of LiteAura and
those desktops; the choice is remembered for each account on the login
screen and sent with the password (`GET /api/auth/sessions`,
`POST /api/auth/login` in [the auth API](../api/auth.md)).

```
login screen → POST /api/auth/login {user, password, session: "wayland/gnome"}
   └─ shiny-auth `login-session`                    (root)
        ├─ PAM verify, family rules (a child always gets LiteAura)
        ├─ the id must be one of the system's session files (crates/liteaura-sessions)
        ├─ write /run/shiny/sessions/<user>.env      LITEAURA_SESSION, XDG_SESSION_TYPE,
        │                                            XDG_SESSION_DESKTOP, XDG_CURRENT_DESKTOP
        └─ systemctl --no-block start shiny-desktop@<user>.service

shiny-desktop@<user>.service               User=%i, PAMName=login, vt1, EnvironmentFile=that file
   └─ liteaura-desktop-session            looks the id up again, sets the XDG variables
        ├─ Wayland: $SHELL -l -c 'exec <Exec>'
        └─ X11:     xinit /etc/X11/Xsession '<Exec>' -- :N vtN -keeptty -nolisten tcp

the desktop ends (its own log out)
   └─ ExecStopPost → shiny-seat-stop.sh desktop <user> → the login screen
```

- The request carries an id, never a command, and the program the desktop
  runs comes from its root-owned session file, read again by the account
  itself. The environment file is root-written and holds plain names only.
- pam_systemd reads `XDG_SESSION_TYPE` from the unit's environment, so the
  logind session has the right type (`wayland` or `x11`) for the desktop.
- The unit is never restarted: a desktop that ends, cleanly or not, gives the
  seat back to the login screen.
- A child's account always signs into LiteAura, whose web filters and time
  limits the other desktops do not have; the picker is hidden for it.
- sway's own session file is never offered: LiteAura depends on sway, so
  every install has it.

## Units

| Unit | Role |
|---|---|
| `shiny-greeter.service` | The login screen. `User=shiny-greeter`, `PAMName=login`, `TTYPath=/dev/tty1`, `Restart=on-failure`. Enabled (`multi-user.target`). |
| `shiny-kiosk@.service` | One user session per account. `User=%i`, `PAMName=login`, `HOME=%h`, `XDG_RUNTIME_DIR=/run/user/%U`. Started by the broker — never enabled. |

Both units, and the live image's `liteaura-live-kiosk.service`, set
`XDG_SESSION_TYPE=wayland` and `XDG_SESSION_DESKTOP=liteaura`. pam_systemd
reads them from the unit's environment, so `loginctl` shows a `wayland`
session of `liteaura` instead of `tty`.
| `shiny-desktop@.service` | Another desktop picked on the login screen, per account. Same seat settings as the kiosk plus `EnvironmentFile=-/run/shiny/sessions/%i.env`; `Restart=no`. Started by the broker — never enabled. |

Both run `ExecStartPre=-/usr/bin/timeout 20 /usr/local/bin/shiny-wait-drm.sh`
(the T2 dual-GPU race guard, bounded and failure-tolerant — it must never be
what stops the seat) and `ExecStopPost=+/usr/local/bin/shiny-seat-stop.sh
<role>` (root), which decides what comes next.

The greeter starts `/usr/local/bin/shiny-greeter-start`, a small wrapper
around `shiny-greeter`. A successful handover stops `shiny-greeter.service`,
so sway and the shell are killed and the greeter can end with a non-zero
status; the wrapper checks `/run/shiny/handover` and returns 0 in that case.
Without it systemd records `status=1/FAILURE`, runs
`OnFailure=shiny-greeter-fallback.service` and leaves the boot marked degraded
even though the login succeeded. A real failure (sway or the shell cannot
start) still returns the greeter's status and is retried by
`Restart=on-failure`.

The greeter takes the screen over from Plymouth (so does the live image's
session unit): `After=plymouth-start.service` and an `ExecStartPre` that runs
`plymouth quit --retain-splash`, so the boot animation's last frame stays up
until sway draws its first one instead of dropping to a console. A session
starts after the login screen, when Plymouth is long gone.

- greeter stopped **with** `/run/shiny/handover` present → a kiosk is taking
  over, do nothing.
- greeter stopped cleanly or after a crash-loop (`start-limit-hit`) without the
  marker → put `getty@tty1` back, so a broken login screen still leaves a usable
  console.
- kiosk stopped cleanly (sign-out) or after a crash-loop → clear the marker and
  start the greeter again. A plain crash is a `Restart=on-failure` retry and
  starts nothing.
- During shutdown (`systemctl is-system-running` ≠ `running`/`degraded`) both
  roles do nothing, so the machine can go down quietly.

## The broker op: `login-session`

[`crates/shiny-auth`](../../crates/shiny-auth) is unchanged in spirit — root,
socket-activated, rate-limited, `SO_PEERCRED`-gated — with one new op:

```json
{ "op": "login-session", "user": "alice", "password": "…" }
→ { "ok": true, "code": "success", "message": "starting shiny-kiosk@alice.service" }
```

Order of operations: length checks → limiter → `pam_authenticate` +
`pam_acct_mgmt` → human-account check (NSS) → handover marker → `systemctl
--no-block start shiny-kiosk@<user>.service`. The caller cannot name a unit,
only a user — and only the user whose password just verified. `Denied` for PAM
failures and non-login accounts; `unavailable` when PAM or systemctl cannot
run; `SHINY_AUTH_DRY_RUN=1` returns the unit name instead of starting it.

The helper's socket allow-list (`SHINY_AUTH_ALLOW_UID`, now a comma-separated
list) contains the desktop user **and** the greeter account;
`install-linux-auth.sh` manages the drop-in (`shiny-auth.service.d/50-greeter.conf`).

## Greeter mode on the server

`SHINY_GREETER=true` changes exactly two things in [`src/api/auth.rs`](../../src/api/auth.rs):

- `POST /api/auth/login` verifies through the helper's `login-session` op and
  answers `{ "session_starting": true, "user": …, "display_name": … }` — no
  traveler row, no cookie, no `Set-Cookie`. The screen shows
  *"Starting &lt;user&gt;…"* and is then replaced by that session.
- `GET /api/auth/unix-users` reports `"greeter": true` and always lists every
  human account (the picker is the point of a greeter).

The greeter's server is a child of the session launcher, on its own port and
data directory, with an empty plugin directory and both speech sidecars off.

Both launchers (`shiny-greeter`, `shiny-session`) verify the server before
opening the kiosk on it. The ports are predictable, so another local account
could already be listening there; the server therefore writes a random secret
to `$XDG_RUNTIME_DIR/shiny-instance-<port>` (mode 0600) before it binds, and
`GET /api/health/instance?c=<challenge>` answers `sha256(secret:challenge)`.
A launcher that gets any other answer refuses to show the page.

## Sign-in is per-session

A *user* session's server runs as that user, and every plugin executes as that
process (the Terminal's PTY included), so a password for a different account
must not be accepted there. `SHINY_LOGIN_SELF_ONLY` (default: on whenever
`SHINY_LINUX_USERS=true`) restricts the PAM login — and the `unix-users` list —
to the account the server runs as; the greeter is exempt because starting
somebody else's session is its entire job. `SHINY_LOGIN_SELF_ONLY=false` opts
out for unusual setups.

## Files created at runtime

| Path | Written by | Purpose |
|---|---|---|
| `/run/shiny/handover` | `shiny-auth` on a successful `login-session` | Tells the greeter's stop script this stop is a handover. Cleared when the kiosk session ends. |
| `/var/lib/shiny-greeter/.local/share/shiny/shiny.db` | greeter server | The greeter's own (account-free) database. |
| `$HOME/.local/share/shiny/liteaura/` | `liteaura` in the session or greeter | QtWebEngine profile (cookies, localStorage, cache); the greeter gets its own under the system account's home. |
| `/var/lib/shiny/looks/<account>.json` | session server (`PUT /api/greeter-look`) | The account's look — theme, accent, gradient, motion, profile picture — for the login screen (see below). |
| `$XDG_RUNTIME_DIR/shiny-session-token` | session server | Loopback boot token, single-use, re-read before every launch. |
| `$XDG_RUNTIME_DIR/shiny-remote.state` | session server | `on`/`off`: server-mode window instead of the kiosk. |

## The login screen wears each account's look

The greeter is its own account with its own web profile, so it cannot read a
user's Settings. Each session publishes the look its account picked —
theme, accent, gradient and motion style, plus the profile picture set in
Settings → Account — whenever it starts and whenever one of those changes (`web/js/greeterLook.js` → `PUT /api/greeter-look` →
`src/services/greeter_look.rs`). The server writes
`/var/lib/shiny/looks/<account>.json`, world-readable, atomically.

The greeter's `GET /api/auth/unix-users` returns each account with its `look`
and its `avatar`, which the account list shows instead of the initials, and
the login screen opens in the look published last (the account that used
the machine most recently) and takes the look of whichever account is pointed
at or picked. A theme the greeter switches to is remembered in its own
profile, so the next boot paints it before the list arrives.

- `/var/lib/shiny/looks` is `root:shiny`, mode `3775`: every account in the
  `shiny` group can add a file, and the sticky bit keeps it to its own. The
  greeter takes a file only when it is a small regular file **owned by the
  account it is named after**, and only a theme name, colours, a gradient,
  a known motion style and a base64 JPEG/PNG/WebP picture survive validation on both sides.
- Created by `scripts/install-linux-session.sh` and, for the package, by
  `liteaura.tmpfiles`. Without the directory nothing is published and the
  login screen keeps its default look.
- `SHINY_LOOKS_DIR` moves it (tests, unusual layouts); both servers must agree.

## Environment

| Variable | Default | Read by | Meaning |
|---|---|---|---|
| `SHINY_GREETER` | `false` | server | Greeter mode: login starts a session instead of issuing a cookie. |
| `SHINY_GREETER_PORT` | `8079` | greeter launcher | Port the greeter's server listens on (loopback). |
| `LITEAURA_DATA_DIR` | `$HOME/.local/share/shiny/liteaura` | greeter launcher | QtWebEngine profile for the login screen. It must live in the greeter's own home: the repo's `data/liteaura` belongs to the desktop user and QtWebEngine cannot write it. |
| `LITEAURA_UI_SCALE` | `1.5` (greeter) | greeter launcher | Login-card scale, the same 150% the session uses on the internal panel. sway runs every output at scale 1, so the shell's automatic scale would leave the card tiny on a 3072×1920 panel. |
| `SHINY_LOOKS_DIR` | `/var/lib/shiny/looks` | session and greeter servers | Where each account's look for the login screen is published. |
| `SHINY_LOGIN_SELF_ONLY` | = `SHINY_LINUX_USERS` | server | Refuse PAM logins for accounts other than the server's own uid. |
| `SHINY_AUTH_KIOSK_UNIT` | `shiny-kiosk@%s.service` | helper | Unit the `login-session` op starts (`%s` = verified account). |
| `SHINY_AUTH_SYSTEMCTL` | `/usr/bin/systemctl` | helper | systemctl path (tests/overrides). |
| `SHINY_AUTH_HANDOVER_FILE` | `/run/shiny/handover` | helper | Handover marker path. |
| `SHINY_AUTH_DRY_RUN` | — | helper | Report the unit name instead of starting it. |
| `SHINY_AUTH_ALLOW_UID` | — | helper | Comma-separated uids allowed on the socket (root is always allowed). |

## Failure modes

| Failure | What happens |
|---|---|
| Greeter crashes / sway dies | `Restart=on-failure` brings it back; after `StartLimitBurst` the stop script falls back to a getty on tty1. |
| Greeter server dies | The launcher restarts it before relaunching the shell. |
| Wrong password | `401`; the helper logs `denied`; nothing switches. |
| `systemctl` cannot start the session | The login screen shows an error (the helper answers `session_start`), the marker is removed, the greeter keeps the seat. |
| Kiosk crashes | `shiny-session` retries the shell three times; then the unit's `Restart=on-failure` (bounded); then the login screen comes back. |
| Sign-out during Server mode | Server mode is a window swap inside the session; `Stop` returns to the kiosk, `Log out` / Alt+Q ends the session. |
| Shutdown/reboot | Both `ExecStopPost` roles stand down. |

## Where a broken handover leaves its reason

A failed handover looks like a wrong password: the login screen simply comes
back. The reason is in the session log, not on screen. `shiny-session` writes
every line to stderr (the unit's journal) and to
`/var/log/shiny/session-<user>.log` (or `~/.local/share/shiny/session.log` when
that directory is not writable), starting from its first line; sway's own
output goes into the same file. The login screen's compositor logs to the
greeter account's `~/.local/share/shiny/sway.log`.

```sh
journalctl -u 'shiny-kiosk@*' -b
cat /var/log/shiny/session-$USER.log
```

(Under the old `xinit` session the client's stderr went into the X socket and
never reached the journal, which is why the session log exists at all.)

Do not diagnose a handover from the journal alone. And keep a way back in —
`openssh-server` is enabled, so `ssh` works after a normal boot and a failed
handover no longer costs a reboot.

## Which account does an install belong to?

Never a hardcoded name. All three installers ask
[`scripts/shiny-install-user.sh`](../../scripts/shiny-install-user.sh), which
resolves, in order:

1. `SHINY_USER` / `SHINY_SERVER_USER` — an explicit override always wins.
2. `SUDO_USER` — who ran `sudo scripts/install-…`. The normal case on a
   developer or admin's own machine.
3. The owner of the repository directory — correct for a distro package
   installed into a location owned by the service account.
4. `$HOME`'s account when not run through sudo.
5. Otherwise it fails and names the override. Guessing would pick `root` and
   hand the deployment to uid 0.

This used to be a hardcoded developer username in three separate scripts. On any
account with a different name every one of them silently picked the wrong user:
the PAM allow-list named a uid that does not exist, the per-user server landed
in the wrong home, and the greeter's profile migration touched nothing. Those
failures are quiet — nothing errors, the seat simply never works.

Per-account ports follow the same rule. The launcher computes
`PORT_BASE + uid - UID_BASE`, and `UID_BASE` is read from the machine's first
human uid at install time rather than assumed to be 1000, so two accounts never
collide on one port.

## Never set `HOME` in `Environment=`

`shiny-kiosk@.service` must **not** contain `Environment=HOME=%h`. The specifier
looks right and `man systemd.exec` even says specifier expansion is performed,
but it does not apply here: the session starts with `HOME=/root` instead of the
account's own home.

Every `$HOME`-relative path in the launcher then resolves somewhere the account
cannot write — `/root/.config/shiny`, the per-user `liteaura` QtWebEngine profile,
the ADFilter cache — and the session dies before `liteaura` is ever reached. Under xinit it died
*silently*, because xinit swallowed the client's stderr, so the handover
bounced back to the login screen with nothing in the journal to explain it.
`PAMName=login` already sets `HOME` correctly, so the line was not merely
useless: it actively broke every login.

`shiny-session` now refuses to start when `HOME` is not the account's own, and
says so in the log.

## Who owns the VT

Neither unit runs `chvt`. With `PAMName=login` + `TTYPath=/dev/tty1`,
logind activates the VT as it opens the session and grants the session its
`uaccess` ACLs on `/dev/dri/*` and `/dev/input/*` in the same step. sway asks
logind for those devices through libseat, which is what lets an *unprivileged*
compositor open the DRM nodes and the keyboard. That is the whole mechanism,
and it is the same one `getty@.service` relies on.

Do not add `ExecStartPre=+chvt 1` back. Once `TTYPath=` and
`StandardInput=tty` have made tty1 the service's controlling terminal, `chvt`'s
own `VT_ACTIVATE` never returns: the unit sits in `start-pre` until
`TimeoutStartSec` kills it, and `Restart=` hangs again, forever. Verified by
bisecting the unit — the hang follows `TTYPath=/dev/tty1` + `StandardInput=tty`
and is independent of `PAMName=login`.

## Troubleshooting

| Symptom | Cause | Fix |
|---|---|---|
| Black screen with only a mouse cursor; the unit crash-loops with `status=1/FAILURE` in ~1s | The greeter account cannot reach the repo. `/home/<user>` is `0700`, so `$SHINY_BIN`, `$LITEAURA_BIN` and `WEB_DIR` all fail with a bare "Permission denied". Invisible under LightDM, because the session then ran as the user who owns the repo. | `chmod o+x /home/<user>` — traverse only, no listing. The installer detects this and applies it itself (§1b) unless `SHINY_FIX_HOME_PERMS=0`. |
| `shiny-greeter.service` stuck in `start-pre`, killed after 90s | An `ExecStartPre` that blocks — historically `chvt` (see above). | Check `journalctl -u shiny-greeter -b` for `start-pre operation timed out`; the named control process is the culprit. |
| Console after a reboot, no login screen | The machine booted GRUB's *recovery* entry (`single` in `/proc/cmdline`), so systemd started `rescue.target` and never reached `multi-user.target`. | Boot the normal entry. `systemctl get-default` should say `multi-user.target`. |
| Grey or black screen that never shows the shell | sway is up but the shell did not start, or sway could not open a GPU. | Read the compositor log (`sway.log` for the greeter, the session log for a session). On a T2 Mac with the panel on the Intel GPU, sway is given only that card (`WLR_DRM_DEVICES`). |

## LightDM instead?

[`scripts/install-greeter.sh`](../../scripts/install-greeter.sh) still installs
LightDM with the Noir GTK theme (the `greeter/` directory) and the
`/usr/share/wayland-sessions/shiny.desktop` entry, for setups that want a real display
manager or distro tooling that expects one. The recommended install is
`install-kiosk-greeter.sh`; the two are alternatives, and the installer takes
LightDM off the seat when it finds it.

## Related

- [Multi-user Linux](multi-user-linux.md) — Linux-user mode, per-user servers.
- [Kiosk shell](kiosk-shell.md) — `liteaura`, exit codes, server mode.
- [Remote access](remote-access.md) — Iroh / Tailscale.
- [Auth API](../api/auth.md) — endpoints in greeter mode.
