# Debian package and APT repository

The `liteaura` package and the signed APT repository are built by GitHub Actions.
Nothing is published from a developer machine.

## What runs when

| Trigger | Build | Published |
|---|---|---|
| Push a release tag `v*` | `debian:13` container, `cargo build --release --workspace --exclude liteaura-mac`, `scripts/build-deb.sh` | APT suite `liteaura` on GitHub Pages, plus a GitHub Release with the `.deb` |

The workflow is [`.github/workflows/publish.yml`](../../.github/workflows/publish.yml).
It runs only for `v*` tags. Ordinary commits and pushes to `main` do not build
or publish packages. The workflow publishes only after the `.deb` build
succeeds.

To cut a release, push a tag:

```sh
git tag v0.1.0
git push origin v0.1.0
```

The tag is the version, so use `v0.1.0` (not `v0.1.0-something`) and create a
new tag for every release.

## Version scheme

- Tag `v0.2.0` → package version `0.2.0`.
- The tag is the release version; there are no snapshot builds.
- Create a **new** tag for every release (for example `v0.2.1`). Reusing a tag
  is not supported because the package version would not change.

## Repository layout

The repository is served from <https://askscience.github.io/liteaura/apt/>. The
whole Pages site — `apt/` and, at the root, the iroh web client
(`liteaura-web/www`) — is one artifact the release workflow deploys.

The repository was called `shiny` until 2026-12-17, and systems installed
before then read `https://askscience.github.io/shiny/apt/`. GitHub Pages does
not follow a rename, so the release workflow also copies the whole site under
`shiny/` in the `askscience/askscience.github.io` user site (step "Mirror the
site to the old address", deploy key in the `PAGES_MIRROR_KEY` secret). That
repository holds one commit, replaced on every release.
The package's postinst rewrites any APT source still naming
`askscience.github.io/shiny/apt` to the new address, so once the installed
systems have taken one update the copy can be retired.

> **Settings → Pages → Source must be "GitHub Actions".** With "Deploy from a
> branch", GitHub rebuilds the site from `main` on every push (the
> `pages build and deployment` run), which replaces it with the rendered
> README and takes `apt/` offline until the next release: every installed
> machine's `apt update` then fails with 404.


```text
apt/
├── dists/liteaura/InRelease
├── dists/liteaura/Release
├── dists/liteaura/Release.gpg
├── dists/liteaura/main/binary-amd64/Packages[.gz|.xz]
├── pool/main/p/liteaura/
└── pool/main/p/liteaura-archive-keyring/
```

The suite is called `liteaura`, not a Debian codename. Install with:

```sh
sudo install -m 0644 liteaura-archive.gpg /usr/share/keyrings/liteaura-archive.gpg
echo 'deb [signed-by=/usr/share/keyrings/liteaura-archive.gpg] https://askscience.github.io/liteaura/apt/ liteaura main' \
  | sudo tee /etc/apt/sources.list.d/liteaura.list
sudo apt update
sudo apt install liteaura
```

## Login screen

The package carries LiteAura's own login screen, the same seat a checkout
installs with `scripts/install-kiosk-greeter.sh`, at system paths:

| Piece | Path |
|---|---|
| Login screen (as the `shiny-greeter` account, tty1) | `/usr/lib/systemd/system/shiny-greeter.service`, `/usr/libexec/shiny/shiny-greeter{,-start}` |
| Password helper (PAM, root, socket-activated) | `/usr/bin/shiny-auth`, `shiny-auth.{socket,service}`, `/etc/pam.d/shiny` |
| Account helper (Settings › Users, root, socket-activated) | `/usr/bin/shiny-users-helper`, `shiny-users.{socket,service}` |
| Child accounts' web lists (weekly, idle without a child) | `liteaura-family-lists.{service,timer}`, `/var/lib/liteaura/family-lists/` |
| Social media age laws by country | `/usr/share/shiny/family-rules.json` |
| One account's session (started after a login) | `shiny-kiosk@.service` → `/usr/libexec/shiny/shiny-session` (starts sway with `/usr/libexec/shiny/liteaura-compositor.sh`) |
| Another desktop picked on the login screen | `shiny-desktop@.service` → `/usr/libexec/shiny/liteaura-desktop-session` |
| That account's server | `/usr/lib/systemd/user/shiny.service` (`systemctl --user`) |
| Directories (also fixed at every boot) | `/usr/lib/tmpfiles.d/liteaura.conf` |
| Switch | `/usr/sbin/liteaura-seat enable\|disable\|status` |

The postinst only creates the `shiny` group and the `shiny-greeter` account
(and, on an upgrade of a system whose login screen is already on, enables
`shiny-users.socket` next to `shiny-auth.socket`) and enables
`liteaura-family-lists.timer`, which downloads nothing while no account is a
child. **Nothing else is enabled**: on a desktop with its own display manager an
`apt install liteaura` must not take over the login. To use it:

```sh
sudo liteaura-seat enable            # every human account may sign in
sudo liteaura-seat enable --user ada # only these accounts
sudo liteaura-seat enable --now      # switch right away (ends the running graphical session)
```

`enable` adds the accounts to `shiny`, enables `shiny-auth.socket`,
`shiny-users.socket`, `shiny-greeter.service` and `liteaura-family-lists.timer`, disables every display manager it finds and sets
`multi-user.target` as the default. The LiteAura installer does the same on a
new system (`enable_seat` in `crates/shiny-installer-helper/src/engine.rs`)
and writes the AI tier the user chose to `/etc/default/liteaura`, which every
account's session and server read. LightDM is no longer recommended by the
package. The seat is Wayland only: the package depends on `sway`,
`qt6-wayland` and `wl-clipboard`, and on no X server.

A development install (`/etc/systemd/system/shiny-*.service`,
`/etc/systemd/user/shiny.service`) takes precedence over the packaged units
of the same name, so installing the package on a development machine changes
nothing that runs.

## Live image

`scripts/build-live-iso.sh` starts from a **minimal Debian 13**, made with
`mmdebstrap --variant=minbase` (no desktop and no apps), and adds only what
the live session and its installer need (`BASE_PACKAGES` in the script):
live-boot and live-config, Debian's generic kernel, sway (the live session
runs as `liteaura-live-kiosk.service` on tty1, with no display manager), Mesa, PulseAudio and PipeWire, NetworkManager and BlueZ,
udisks2/upower/accountsservice, Noto fonts for the interface languages,
firmware for common Wi-Fi, GPU and sound chips, and the installer's tools.
`EXTRA_PACKAGES` adds printing and scanning (CUPS, SANE, drivers for older HP,
Brother and Gutenprint printers), `fwupd`, ModemManager for 4G sticks and
Btrfs tools. It leaves out thermald and power-profiles-daemon on purpose: on a
T2 Mac the firmware and t2fanrd manage heat, and another regulator would slow
local models that run hot by design.
Every file in the image belongs to a package; nothing is copied from the
build machine except the Ollama runtime, the T2 audio LV2 plugins and the
speech models.

The speech engines come ready, so voice works in the live session without a
network: `stage_voice` pip-installs faster-whisper and Supertonic into
virtualenvs under `/opt/liteaura/voice/` (inside the image, for its Python)
and copies the faster-whisper **tiny** model (the app's default) and the
**Supertonic 3** model from the build machine (`WHISPER_TINY_DIR`, default
`data/whisper-models/faster-whisper-tiny`; `SUPERTONIC_MODEL_DIR`, default
`~/.cache/supertonic3`). `voice/start_whisper.sh` and
`voice/start_supertonic.sh` use these engines when the account has none of its
own and link the models, read-only, into the account's data
(`data/whisper-models/`, `~/.cache/supertonic3`). Every bundled whisper model
is linked; an image that carried only the small model would use it and fetch
no tiny (the page does the same in releases after 0.5.7). The
installer deletes `/opt/liteaura/voice` for the tiers without speech ("No
slop" and "Text only"); Settings › Voice installs the engines again when asked.
The bundle needs a `liteaura` package whose voice scripts know about it
(0.5.7 or later).

The default plugins (`packaging/default-plugins`) come in the image too, so
the live session is complete without a network. `seed_live_account` starts the
image's server on a scratch folder with the image's keyring and background
updates off, asks its catalogue to install each default from the signed
catalogue, and the plugins then move to the image's system plugin folder
(`/usr/lib/shiny/plugins`, next to the packaged terminal, updates and
installer). An installed system keeps them for every account. The catalogue
still updates them: a newer build installs into the account's own plugin
folder and takes precedence over the system copy. They add about 180 MB
unpacked, about 80 MB to the image.

The whole build runs rootless in a user namespace that maps root to the
build user and every other id to its subordinate range (`/etc/subuid`,
`as_root` in the script): the base is unpacked, configured and squashed
there, so the live system and every installed disk keep the owners
(`polkitd`, `lp`, `messagebus`…) and setuid/setgid bits (`sudo`, D-Bus's
launcher, `unix_chkpwd`) the packages set. Images built from the old XFCE
remaster before 0.5.6 lost both.

It then installs `liteaura` and `liteaura-archive-keyring`
**from this repository**: apt runs inside the rootfs with Debian trixie and
the `liteaura` suite as sources, so the dependencies resolve and the image carries
exactly the published version — nothing is built from the working tree. The
live account's database is seeded by that installed server. The image keeps
the source:

```text
/etc/apt/sources.list.d/liteaura.sources
  URIs: https://askscience.github.io/liteaura/apt/
  Suites: liteaura
  Signed-By: /usr/share/keyrings/liteaura-archive.gpg
```

Boot does not need the network, and the installer copies the live rootfs to the
target, so the same source is present after installation and `apt upgrade`
tracks `liteaura` from the first boot. The live session signs in automatically;
the installed system uses LiteAura's own login screen (`liteaura-seat`).

**T2 Macs.** The same apt run adds the T2 repository
(`packaging/t2-ubuntu-repo.gpg`; `t2-ubuntu-repo` pages and its `trixie`
release) and installs from it `linux-t2` (the newest T2 kernel, with headers),
`apfs-dkms`, `apple-firmware-script` and the T2 userspace (`tiny-dfr`,
`t2fanrd`, `t2-touchid`, `t2-ncm`, `apple-t2-audio-config`). The live T2 kernel
is that package's, so nothing comes from the build machine's own kernel, and
the image keeps the source: an installed T2 Mac updates its kernel with apt
(the installer removes the T2 kernel and source on other PCs). The image's
apt runs with a private `/proc` (DKMS needs it to link the APFS module), and
while the packages configure, `nmcli` answers with no profiles and
`systemctl` enables units without starting them (`build_stubs_on`/`off`):
`t2-ncm` and `t2-touchid` expect a running system. `liteaura-t2-ncm.service`
creates the "Apple T2 Bridge" profile at boot instead. The module-signing key
DKMS makes while building is deleted, so no two machines share one. Apple's Wi-Fi
and Bluetooth firmware is not part of any LiteAura image or package: each Mac
provides its own (see [T2 MacBook support](t2-mac.md#wi-fi-and-bluetooth-firmware)).

```sh
./scripts/build-live-iso.sh   # → ~/liteaura-iso/out/liteaura-live-t2-amd64.iso (+ .sha256)
```

`LITEAURA_ISO_BUILD`, `LITEAURA_APT_URL` and `LITEAURA_DEBIAN_MIRROR`
override the build folder, the repository and the Debian mirror. The build
needs `mmdebstrap` and `uidmap`, a subordinate id range for the build user,
and about 10 GB free. The image is about 1.9 GB without the speech bundle. Installed systems keep
Debian's sources (`/etc/apt/sources.list.d/debian.sources`: trixie,
trixie-updates and trixie-security), so they get Debian's security fixes.

## Printing and scanning

The system pieces for printers and scanners (used by the Scan & Print
plugin) come from Debian:

| Package | Role |
|---|---|
| `cups`, `cups-client`, `cups-filters` | print queues and jobs; driverless (IPP Everywhere) printers |
| `ipp-usb` | USB multifunction devices exposed as driverless IPP/eSCL |
| `avahi-daemon` | finds printers and scanners on the network (mDNS) |
| `libnss-mdns` | resolves their `.local` names; without it `lpadmin -m everywhere` cannot reach a printer it found |
| `libsane1`, `sane-utils`, `sane-airscan` | scanners; driverless eSCL/WSD ones through sane-airscan |

The live image installs them (`EXTRA_PACKAGES` in
`scripts/build-live-iso.sh`) and the `liteaura` package recommends them, so an
installed system that upgrades gets them too. `cups-browsed` is left out on
purpose: a printer is added when the user picks it, never silently.

Adding or removing a printer needs CUPS' `lpadmin` group, and USB scanners
need `scanner`. The live account is in both (`add_group_member` in the image
build), the installer adds the account it creates
(`crates/shiny-installer-helper`), and `scripts/install-linux-session.sh` adds
`SHINY_USER` when the groups exist. Accounts made later with `adduser` get
them as well: the image sets `ADD_EXTRA_GROUPS=1` and
`EXTRA_GROUPS="users audio video bluetooth shiny lpadmin scanner"` in
`/etc/adduser.conf` (never `sudo`: an administrator is a choice). A new group reaches the session (and the
server it starts) at the next login. An account made before these groups
existed lacks them until `usermod -aG lpadmin,scanner <user>` and a new login;
printing and scanning themselves work without them.

## Signing key

The public key is committed as
[`packaging/liteaura-archive.gpg`](../../packaging/liteaura-archive.gpg). The private
key is a repository secret named `LITEAURA_GPG_PRIVATE_KEY` (armored export).
The publish job imports it into a temporary `GNUPGHOME`, checks that its
fingerprint matches the committed public key, signs `InRelease` and
`Release.gpg`, then deploys Pages.

If the key is later protected with a passphrase, add it as
`LITEAURA_GPG_PASSPHRASE`; `build-apt-repo.sh` uses it with
`--pinentry-mode loopback`.

## GitHub Releases vs GitHub Packages

- **Releases**: used. Pushing a `v*` tag creates a normal GitHub Release with
  the `.deb`, the keyring `.deb` and `SHA256SUMS`.
- **Packages**: not used. GitHub Packages does not host Debian/APT
  repositories; the APT tree lives on GitHub Pages. An empty Packages tab is
  expected.
