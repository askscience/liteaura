# Deployment

Shiny is a Linux kiosk desktop application (a Rust/axum server plus a native
Qt WebEngine shell) that can also be reached from other devices and installed
per Linux user. This directory documents **how Shiny gets onto a machine and
how its pieces are supervised**: the single-user kiosk, the Shiny greeter (the
default multi-user seat, with no display manager), the optional LightDM
alternative, the two remote-access transports, the native shells, and the T2
MacBook hardware fixes.

Everything here is grounded in the installers under `scripts/` and the source
under `crates/` and `src/`; see the *Source map* at the bottom of each page.

## Deployment modes

| Mode | What runs | Entry point | Details |
|---|---|---|---|
| Developer / single-user kiosk | One `shiny` server + `liteaura`, both as the desktop user, started manually or by a unit | `cargo run` / a hand-written unit | [`kiosk-shell.md`](kiosk-shell.md) |
| Multi-user desktop (default) | The Shiny login screen; per-user `shiny.service` user unit on port `8080 + uid − 1000` for the account that signs in | `shiny-greeter.service` → `shiny-kiosk@<user>.service` → `/usr/local/bin/shiny-session` | [`kiosk-greeter.md`](kiosk-greeter.md) |
| Multi-user with LightDM (optional) | Same per-user sessions, but a GTK greeter does the OS login | LightDM → `/usr/share/wayland-sessions/shiny.desktop` → `/usr/local/bin/shiny-session` | [`multi-user-linux.md`](multi-user-linux.md) |
| Local-only browser shell | `liteaura` or `liteaura-mac` pointed at the app origin, optionally in app mode | `liteaura [URL] [OPTIONS]` | [`kiosk-shell.md`](kiosk-shell.md) |
| Remote over Iroh | A QUIC endpoint proxies to loopback; clients dial `shiny-iroh://…` | Settings → Remote → *Server*; `liteaura --iroh <link>` | [`remote-access.md`](remote-access.md) |
| Remote over Tailscale Funnel | An `https://*.ts.net` reverse proxy to the local server | Settings → Remote → *Public URL* | [`remote-access.md`](remote-access.md) |
| Server mode window | A small GTK window showing the link/QR/controls instead of the kiosk | `shiny-server-mode` (exit code `42` switch) | [`remote-access.md`](remote-access.md) |
| T2 MacBook hardware | Userspace speaker DSP, a DKMS ALSA period fix, SBC-XQ and the Touch Bar | `scripts/install-t2-*`, `scripts/touchbar/` | [`t2-mac.md`](t2-mac.md) |
| Boot menu and splash | GRUB menu with other systems and a theme; the Plymouth splash | `liteaura-update-boot`, `packaging/boot/` | [`boot.md`](boot.md) |
| Debian package / APT | GitHub Actions builds `liteaura` for every `v*` release tag and deploys the signed suite `liteaura` to Pages | `.github/workflows/publish.yml` | [`packages.md`](packages.md) |

## Installers at a glance

All installers are idempotent and support `--uninstall` (run them as root).
Replace `sudo scripts/…` with the path under `scripts/` in the repo.

| Script | Installs | Gated on | Page |
|---|---|---|---|
| `scripts/install-linux-auth.sh` | `shiny-auth` PAM helper, `shiny-auth.socket/.service`, `/etc/pam.d/shiny`, `/etc/tmpfiles.d/shiny-auth.conf`, and a `shiny.service` drop-in enabling Linux users + real-home + PAM | always; needs the server user | [`multi-user-linux.md`](multi-user-linux.md) |
| `scripts/install-linux-session.sh` | `/etc/systemd/user/shiny.service`, `/usr/local/bin/shiny-session`; migrates the shared DB; disables the old single-user units | always; needs `SHINY_USER` | [`kiosk-greeter.md`](kiosk-greeter.md) |
| `scripts/install-kiosk-greeter.sh` | The Shiny greeter (default seat): greeter account, `/usr/local/bin/shiny-greeter`, `shiny-greeter-start`, `shiny-wait-drm.sh`, `shiny-seat-stop.sh`, `liteaura-desktop-session`, `shiny-greeter.service`, `shiny-kiosk@.service`, `shiny-desktop@.service`; removes LightDM when present | root; runs the two above | [`kiosk-greeter.md`](kiosk-greeter.md) |
| `scripts/install-greeter.sh` | **Optional LightDM seat**: `lightdm` + `lightdm-gtk-greeter`, the `Shiny` GTK theme + artwork, `/usr/local/bin/shiny-xserver`, the session entry, `/etc/lightdm/lightdm.conf.d/50-shiny.conf`, `lightdm-gtk-greeter.conf` | root + apt | [`multi-user-linux.md`](multi-user-linux.md) |
| `scripts/install-touchpad-gestures.sh` | `/etc/udev/rules.d/70-liteaura-touchpad.rules` (logind `uaccess` tag on the internal trackpad) | always (no-op without the device) | [`kiosk-shell.md`](kiosk-shell.md) |
| `scripts/install-fonts.sh` | `fonts-roboto`, `fonts-inter` and Google's DM Sans / Space Grotesk / Instrument Serif into `/usr/local/share/fonts/shiny` | root | — (UI fonts) |
| `scripts/install-ollama-gpu.sh` | `/etc/systemd/system/ollama.service.d/override.conf` and, on AMD, `/usr/local/bin/ollama-wait-for-amd.sh` — the Ollama GPU backend env (`vulkan` / `rocm` / `cuda` / `cpu`) | any machine running Ollama; auto-detects the GPU vendor | — (GPU backend) |
| `scripts/install-t2-audio-dsp.sh` | `/usr/share/t2linux-audio/16_1/*`, `/etc/xdg/wireplumber/wireplumber.conf.d/50-t2-audio.conf`, `/etc/udev/rules.d/99-t2-audio-rename.rules` | `MacBookPro16,1` + `t2bce_audio` + LV2 plugins | [`t2-mac.md`](t2-mac.md) |
| `scripts/install-t2-audio-watchdog.sh` | `/usr/local/bin/shiny-t2-audio-watchdog`, `/etc/systemd/user/shiny-t2-audio-watchdog.service` — restarts WirePlumber when the T2 card binds without its UCM profiles | `t2bce_audio` + WirePlumber | [`t2-mac.md`](t2-mac.md) |
| `scripts/install-t2-audio-period-fix.sh` | DKMS module `t2bce-audio-period/1.0` + `/etc/modprobe.d/t2bce-audio-fallback.conf`; refuses to override an in-tree `t2bce_audio` 0.04+ | `t2bce_audio` < 0.04 + DKMS toolchain | [`t2-mac.md`](t2-mac.md) |
| `scripts/install-t2-bluetooth-fix.sh` | `/etc/xdg/wireplumber/wireplumber.conf.d/52-bt-sbcxq.conf` | any `MacBook*` + WirePlumber | [`t2-mac.md`](t2-mac.md) |
| `scripts/touchbar/install-touchbar.sh` | `/etc/tiny-dfr/config.toml` (backed up once), Shiny icons, `/etc/udev/rules.d/99-shiny-kbd-backlight.rules`, `/etc/udev/rules.d/99-shiny-touchbar.rules`, `/usr/local/lib/shiny/shiny-touchbar-heal` + `shiny-touchbar-heal.service` | T2 `appletb` / iBridge hardware + `tiny-dfr` | [`t2-mac.md`](t2-mac.md) |
| `scripts/bundle-app.sh` | macOS `.app` bundle (`dist/LiteAura.app`) with `Info.plist` + ad-hoc codesign, or a Linux `.desktop` | builds `liteaura-mac` | [`kiosk-shell.md`](kiosk-shell.md) |

## Processes and their supervision

```
shiny-greeter.service            (the Shiny login screen, vt1)
  └── /usr/local/bin/shiny-greeter-start
        └── /usr/local/bin/shiny-greeter
              ├── sway (kiosk compositor, scale 1)
              ├── shiny server (SHINY_GREETER=1, 127.0.0.1:8079, no plugins)
              └── liteaura --url http://127.0.0.1:8079        (restarted on exit)

  sign-in ──▶ shiny-auth `login-session` ──▶ shiny-kiosk@<user>.service
                                                 │
  └── shiny-session        /usr/local/bin/shiny-session (per-user kiosk)
        ├── sway (kiosk compositor: liteaura-compositor.sh, scale 1, no Xwayland)
        ├── systemctl --user start shiny.service   → per-user server (127.0.0.1:PORT)
        ├── voice/start_whisper.sh, start_supertonic.sh    (sidecars, best-effort)
        └── loop:
              state != on → liteaura --url <boot url>
              state == on → shiny-server-mode        (exit 0 → loop back to kiosk)
```

`shiny-session` runs `liteaura` in a loop and switches between the kiosk and the
server-mode window using `$XDG_RUNTIME_DIR/shiny-remote.state`; the server-mode
switch is exit status **42**, a sign-out is **43** (the supervisor exits 0 and
the login screen comes back — see [the greeter](kiosk-greeter.md)). The exit
codes live in `crates/liteaura/src/main.rs` and `crates/shiny-server-mode/src/main.rs`.

## Files created at runtime

| Path | Written by | Purpose |
|---|---|---|
| `/etc/systemd/user/shiny.service` | `install-linux-session.sh` | Per-user server unit. |
| `/etc/systemd/user/shiny-t2-audio-watchdog.service`, `/usr/local/bin/shiny-t2-audio-watchdog` | `install-t2-audio-watchdog.sh` | Per-user T2 stuck-card watchdog. |
| `/usr/local/bin/shiny-session` | `install-linux-session.sh` | Session supervisor (placeholders substituted). |
| `/etc/systemd/system/shiny-greeter.service`, `shiny-kiosk@.service`, `shiny-desktop@.service` | `install-kiosk-greeter.sh` | Login screen, per-user session template, and another desktop picked on the login screen. |
| `/usr/local/bin/liteaura-desktop-session` | `install-kiosk-greeter.sh` | Starts the desktop picked on the login screen (GNOME, Plasma…). |
| `/usr/local/bin/shiny-greeter`, `shiny-greeter-start`, `shiny-wait-drm.sh`, `shiny-seat-stop.sh` | `install-kiosk-greeter.sh` | Greeter launcher, handover wrapper, DRM wait, seat handover logic. |
| `/etc/systemd/system/ollama.service.d/override.conf`, `/usr/local/bin/ollama-wait-for-amd.sh` | `install-ollama-gpu.sh` | Ollama GPU backend env; AMD also waits for the render node before start. |
| `/run/shiny/handover` | `shiny-auth` | Handover marker while a kiosk takes the seat. |
| `/usr/share/wayland-sessions/shiny.desktop` | `install-greeter.sh` | LightDM session entry (optional path). |
| `~/.config/shiny/env` | `shiny-session` | `SERVER_PORT=<8080 + uid − 1000>`, read by the user unit's `EnvironmentFile`. |
| `~/.local/share/shiny/shiny.db` | server / migration | Per-user SQLite database. |
| `~/.local/share/shiny/shiny.log`, `backgrounds/`, `adfilter/` | server | Per-user state. |
| `~/.local/share/shiny/liteaura/` | `liteaura` | Per-user QtWebEngine profile (cookies/prefs/cache). |
| `$XDG_RUNTIME_DIR/shiny-session-token` | `src/auth/mod.rs` | Loopback-only auto-login secret, mode `0600`. |
| `$XDG_RUNTIME_DIR/shiny-remote.state` | `src/api/remote.rs` | `on`/`off`; picks the server-mode window. |
| `~/.local/share/shiny/paired_devices.json` | `src/services/iroh_remote/real.rs` | Iroh allowlist (override with `SHINY_PAIRED_FILE`). |
| `~/.config/liteaura/display.json` | app Settings | Interface-scale choice. |
| `~/.cache/liteaura/display.json` | shell | Resolved scale + DPI/size. |

## Recommended install order

1. Build the workspace and the shells (`cargo build --release -p shiny -p liteaura -p shiny-server-mode`; `--features iroh` for remote access).
2. `sudo scripts/install-fonts.sh` — the theme tokens reference these families.
3. `sudo scripts/install-kiosk-greeter.sh` — the login screen, the PAM helper, the per-user session and the seat units in one go (it invokes the two installers below, and takes LightDM off the seat if it is installed).
4. `sudo scripts/install-touchpad-gestures.sh` — if the machine has a trackpad.
5. `sudo scripts/install-ollama-gpu.sh` — if the machine runs Ollama, point it at the
   right GPU backend (`--backend vulkan|rocm|cuda|cpu`; default auto-detects the vendor).
6. On a T2 MacBook: `install-t2-audio-dsp.sh`, `install-t2-audio-watchdog.sh`, `install-t2-audio-period-fix.sh`, `install-t2-bluetooth-fix.sh`, `touchbar/install-touchbar.sh`.

Prefer LightDM instead of the Shiny login screen? Run
`sudo scripts/install-linux-auth.sh`, `sudo scripts/install-linux-session.sh`
and then `sudo scripts/install-greeter.sh` (in that order) rather than step 3.

`install-linux-session.sh` itself best-effort-builds `shiny-server-mode` and
`liteaura` when their binaries are absent, and calls the four T2 installers as a
safety net.

## Cross-cutting environment variables

Full reference: [`../reference/env-vars.md`](../reference/env-vars.md) and the
root `README.md`. Deployment-relevant ones:

| Variable | Default | Used by |
|---|---|---|
| `SERVER_HOST` | `127.0.0.1` | server bind address (loopback by default; `0.0.0.0` serves the LAN). |
| `SERVER_PORT` | `8080` | server bind port; the per-user unit reads `~/.config/shiny/env`. |
| `SHINY_LINUX_USERS` | `false` | bind Shiny accounts to real Linux accounts. |
| `SHINY_HOME_MODE` | `virtual` | `real` makes the Files plugin use `$HOME`. |
| `SHINY_AUTH_ENABLED` | `false` | verify through the `shiny-auth` PAM helper. |
| `SHINY_AUTH_SOCK` | `/run/shiny/auth.sock` | helper socket the server dials. |
| `SHINY_LOGIN_SELF_ONLY` | = `SHINY_LINUX_USERS` | user sessions only accept PAM logins for their own OS account. |
| `SHINY_GREETER` | `false` | greeter mode: login starts that account's session ([details](kiosk-greeter.md)). |
| `SHINY_GREETER_PORT` | `8079` | greeter's loopback port. |
| `SHINY_SESSION_TOKEN_FILE` | `$XDG_RUNTIME_DIR/shiny-session-token` | override the token path. |
| `SHINY_PAIRED_FILE` | `~/.local/share/shiny/paired_devices.json` | Iroh allowlist path. |
| `LITEAURA_APP_ORIGIN` | `http://127.0.0.1:8080` | shell start URL. |
| `LITEAURA_IROH` | — | dial a remote server. |
| `LITEAURA_DATA_DIR` | `~/.local/share/shiny/liteaura` (sessions) | QtWebEngine profile root; per-user. |
| `LITEAURA_ADFILTER_DIR` | `~/.local/share/shiny/adfilter` | compiled ad-filter cache. |
| `LITEAURA_DISPLAY_FILE` / `LITEAURA_DISPLAY_RUNTIME_FILE` | `~/.config/liteaura/display.json` / `~/.cache/liteaura/display.json` | scale choice and result. |
| `LITEAURA_UI_SCALE` | — | explicit scale override (1.0–3.0). |

## Graceful degradation

Every optional feature is designed to disappear rather than break the install:

- No touchpad / no udev rule → the gesture reader stays off; pointer and scrolling are unchanged.
- No LV2 plugins → `install-t2-audio-dsp.sh` **refuses** rather than hiding the raw speakers.
- No Touch Bar hardware → the native bar is never installed and `tiny-dfr` install exits cleanly.
- No Iroh feature → `/api/remote/status` reports Off; `liteaura --iroh` errors with a rebuild hint.
- No `tailscale` → the Funnel section is hidden (`installed: false`).
- No `shiny-auth` helper → login falls back to the local Argon2 hash.

See the root `README.md` § *Graceful Degradation* for the full table.

## Source map

| Path | Role |
|---|---|
| `scripts/install-linux-auth.sh` | PAM helper + Linux-user mode installer. |
| `scripts/install-linux-session.sh` | Per-user server unit + session launcher installer. |
| `scripts/install-kiosk-greeter.sh` | Shiny greeter (default seat): units, launchers, LightDM removal. |
| `scripts/install-greeter.sh` | Optional LightDM + Noir greeter installer. |
| `scripts/shiny-greeter`, `scripts/shiny-greeter-start`, `scripts/shiny-wait-drm.sh`, `scripts/shiny-seat-stop.sh` | Greeter session, handover wrapper and seat-handover scripts. |
| `scripts/install-touchpad-gestures.sh` | Trackpad `uaccess` udev rule. |
| `scripts/install-ollama-gpu.sh`, `scripts/ollama/` | Ollama GPU backend drop-in (`vulkan`/`rocm`/`cuda`/`cpu`) + AMD render-node wait script. |
| `scripts/install-fonts.sh` | System UI fonts. |
| `scripts/install-t2-audio-dsp.sh`, `scripts/t2-audio/` | T2 speaker/mic DSP. |
| `scripts/install-t2-audio-watchdog.sh`, `scripts/t2-audio/shiny-t2-audio-watchdog` | T2 stuck-card watchdog (auto-recovery). |
| `scripts/install-t2-audio-period-fix.sh`, `scripts/t2-audio/period-fix/` | T2 ALSA period DKMS fix. |
| `scripts/install-t2-bluetooth-fix.sh`, `scripts/t2-audio/52-bt-sbcxq.conf` | T2 Bluetooth SBC-XQ. |
| `scripts/touchbar/` | Touch Bar row + backlight udev rule. |
| `scripts/bundle-app.sh` | macOS `.app` / Linux `.desktop` bundling. |
| `scripts/shiny-session`, `scripts/liteaura-compositor.sh`, `scripts/shiny.desktop`, `scripts/shiny-xserver` | Session launcher, the sway kiosk compositor it starts, the LightDM session entry and the GPU wait for LightDM's own X greeter. |
| `scripts/sway-headless.sh` | A headless sway for visual tests and the Capture e2e (`start [WxH]`, `stop DIR`). |
| `crates/liteaura/`, `crates/liteaura-mac/`, `crates/shiny-server-mode/` | Native shells. |
| `crates/shiny-iroh-client/`, `crates/shiny-iroh-proto/`, `src/services/iroh_remote/`, `src/services/tailscale.rs`, `src/api/remote.rs` | Remote access. |
| `greeter/` | LightDM theme source (optional path). |
| `docs/README.md` | Documentation index. |
