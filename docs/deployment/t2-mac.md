# T2 MacBook support

A 2019/2020 Intel MacBook Pro ("T2") runs Linux with several hardware quirks.
Shiny ships targeted, gated installers for them. **All of these are optional and
gated to specific hardware / no-op elsewhere.**

Source: [`scripts/`](../../scripts), [`scripts/t2-audio/`](../../scripts/t2-audio),
[`scripts/touchbar/`](../../scripts/touchbar).

---

## Wi-Fi and Bluetooth firmware

The Broadcom chips of T2 Macs need Apple's firmware. It is proprietary, so
LiteAura never ships it: not in the ISO, not in a package. Each Mac provides its
own, from its own macOS.

- **At boot** (live session and installed system),
  `liteaura-t2-firmware.service` runs
  [`t2-firmware.sh`](../../scripts/live/overlay/usr/local/lib/shiny/t2-firmware.sh)
  on T2 hardware when the firmware is missing. It mounts the internal macOS
  partition read-only with the APFS driver (`apfs-dkms`, built for the T2
  kernel), or reads a copy saved on the EFI partition (`firmware-raw.tar.gz`,
  from `get-apple-firmware copy_to_efi` in macOS). The renamer inside
  `get-apple-firmware` (apple-firmware-script, from the T2 repository; its
  Python block, MIT, from Asahi Linux) renames the files for Linux into
  `/lib/firmware/brcm`, then the Wi-Fi and Bluetooth drivers reload. The
  script's own `rename_only` command exists only on macOS, so the service
  takes the Python block out of the script and runs it directly. The macOS
  system volume is sealed but reads fine read-only; on a MacBookPro16,1 it
  yields 148 files (BCM4364, "bali"). It takes a few seconds and nothing is downloaded.
- **In the live session** the files land in the RAM overlay. The installer
  (`copy_wireless_firmware` in the helper's engine) copies them to the installed
  system, so erasing macOS during the install keeps Wi-Fi working. The System
  version step says whether the firmware was found (`HardwareInfo.wireless_firmware`).
- **Not found** (no macOS on the disk): LiteAura installs without it, and
  `get-apple-firmware` in a terminal can fetch it later, including from a macOS
  recovery image downloaded from Apple (about 1 GB; needs a wired connection or
  tethering).

## Kernel updates

The T2 kernel is the T2 repository's `linux-t2` package, and installed T2 Macs
keep that repository, so `apt upgrade` brings new T2 kernels. The installer's
EFI loader holds only a stub that reads `/boot/grub/grub.cfg` from the root
filesystem, and [`liteaura-update-boot`](../../packaging/boot/liteaura-update-boot)
rewrites that menu from `/etc/liteaura/boot.conf` (root UUID, `t2` or
`generic`, kernel arguments) through the kernel hooks
`/etc/kernel/postinst.d/zz-liteaura-boot` and `postrm.d`: it always starts the
newest installed kernel by default, and keeps the older ones in the advanced
submenu. Generic PCs get the same for Debian's kernels. Without `boot.conf`
(the package on another Debian) the hook does nothing. The menu itself, its
theme and the boot splash are described in [`boot.md`](boot.md).

## Speaker DSP (MacBookPro16,1)

The 16-inch MacBook Pro's six speakers are tuned by Apple's audio stack on
macOS. Linux exposes them as one raw stereo sink, which sounds thin and harsh.
[`scripts/install-t2-audio-dsp.sh`](../../scripts/install-t2-audio-dsp.sh)
installs the community's measured FIR crossover/EQ graph as a PipeWire software
DSP.

```bash
sudo apt install bankstown-lv2 lsp-plugins-lv2   # the graph's LV2 plugins
sudo scripts/install-t2-audio-dsp.sh             # --uninstall reverses it
systemctl --user restart wireplumber pipewire pipewire-pulse
```

- The graph and FIRs are vendored under `scripts/t2-audio/` from the T2 Linux
  team's `t2-apple-audio-dsp` (MIT, with the Asahi Linux audio license).
- **Gated to `MacBookPro16,1` on purpose**: each model needs its own FIRs, and
  wrong ones can damage speakers.
- It refuses to run if the LV2 plugins are missing, because the raw node is
  hidden by the graph.
- After installation the sound panel shows **"MacBook Pro T2 DSP Speakers"**
  instead of the raw `HiFi` sink.
- The DSP sink accepts up to **200 %** in Shiny's sound panel (every other sink
  stays at 150 %). The graph maps the volume onto the loudness-compensator's
  linear input gain — unity at 100 %, real amplification above it — instead of
  the plugin's output volume, which clamps at +7 dB; that is why the raw 6-speaker
  hardware finally gets loud enough. Both the tweeter and the woofer paths end in
  a limiter.
- The microphone is left on the raw device: upstream's mic DSP needs
  `triforce-lv2`, which Debian does not package.

The kiosk script calls the installer as a safety net on T2 hardware (it is a
no-op when already applied).

---

## Intermittent-silence fix (`t2bce_audio`)

The same machine's speakers can drop out briefly while everything looks healthy.
The cause is the kernel driver, not PipeWire: it pins the ALSA period to one
packet — a **single frame** on the speaker PCM — forcing a one-frame period and
a wakeup per frame. A late wakeup starves the ring and the stream stalls.

```bash
grep period_size /proc/asound/card0/pcm0p/sub0/hw_params   # 1 = affected
sudo scripts/install-t2-audio-period-fix.sh                # builds it with DKMS
# …then reboot (or: sudo modprobe -r t2bce_audio && sudo modprobe t2bce_audio)
grep period_size /proc/asound/card0/pcm0p/sub0/hw_params   # 1024 = fixed
```

The module keeps `bytes_per_packet` as the period floor but lets clients pick a
larger one; the driver's playback path is hrtimer-driven, so no DMA change is
needed. It is DKMS (survives kernel updates), test-builds before installing, and
falls back to the stock module if it fails to load. **This fix is retired on
in-tree `t2bce_audio` 0.04+**, which replaced the hrtimer path with a DMA
rewrite; the installer now refuses to override it (DKMS would also reject the
0.02-derived module as "not newer" on later kernel postinstalls). See
[`scripts/t2-audio/period-fix/README.md`](../../scripts/t2-audio/period-fix/README.md).
This is independent of the community host-clock watchdog, which fixes a
different failure ("no timestamp ever").

---

## Live and installed audio startup

The live image and an installed T2 system run the same
`shiny-t2-live-setup.service` before the display manager. It detects the T2
bridge, loads `t2bce_audio`, waits for the actual **Apple T2 Audio** ALSA card,
reloads the sound udev rules, and only then enables the working host's user
units: `pipewire`, `pipewire-pulse`, `wireplumber`, `filter-chain`, and the T2
audio watchdog. Native PulseAudio is masked on T2 so it cannot take the Pulse
socket from `pipewire-pulse`.

A fresh account receives the vendored WirePlumber defaults and DSP state before
its user manager starts; existing per-user state is preserved on later boots.
The session does not switch audio stacks after login: it only waits for the T2
DSP sink/source and records diagnostics. If the generic kernel is selected on a
T2 Mac and the T2 audio card cannot be created, the boot service restores the
generic PulseAudio units instead. Non-Apple/generic machines never enter this
path and keep PulseAudio unchanged.

## Stuck "Dummy Output" after boot (watchdog)

WirePlumber can bind the Apple T2 card **without its UCM profiles** while the
session is coming up: the card is detected, but only `off` and `pro-audio` are
offered, so it exposes no sinks and no sources. PulseAudio clients then see a
single **"Dummy Output"** and no input device at all — voice input included —
and nothing re-probes the card, so it stays that way until WirePlumber is
restarted by hand.

[`scripts/install-t2-audio-watchdog.sh`](../../scripts/install-t2-audio-watchdog.sh)
installs a per-user service that watches for exactly that state and restarts
WirePlumber itself:

```bash
sudo scripts/install-t2-audio-watchdog.sh      # --uninstall reverses it
systemctl --user start shiny-t2-audio-watchdog.service   # or just log in again
```

- It starts with the kiosk session (`shiny-session` starts the unit), checks
  the card every 10 s, and acts only after the broken state persists — a card
  that is merely being enumerated is never restarted under.
- At most **3 restarts per episode**, spaced by a 20 s cooldown; the budget
  resets after the card has been healthy for a while. If it gives up, the
  journal says so and the manual fix is `systemctl --user restart wireplumber`.
- Logs: `journalctl --user -u shiny-t2-audio-watchdog`.
- Diagnose by hand: `/usr/local/bin/shiny-t2-audio-watchdog --check` prints
  `healthy`, `broken` or `no-t2-card` (exit 0/1/2).

---

## Bluetooth audio dropouts

Bluetooth playback can cut out for a moment while the connection stays up. The
A2DP socket buffer holds only ~10 SBC packets (`SO_SNDBUF 5344` ≈ 213 ms) and
sends a 512-byte block every 21.33 ms, so one scheduling hiccup on the T2's
combo Wi-Fi/Bluetooth chip drains it and the stream gaps.

```bash
sudo scripts/install-t2-bluetooth-fix.sh      # --uninstall reverses it
systemctl --user restart wireplumber pipewire pipewire-pulse
```

It enables **SBC-XQ** and orders it ahead of plain SBC, which carries more audio
per packet and is more robust on this controller family. Pure user-space
WirePlumber config, gated to T2 Macs. Verify:

```bash
pactl list cards | grep -A3 bluez_card    # profile a2dp-sink-sbc_xq
```

(Diagnosis: measured `block_size 512`, `SO_SNDBUF 5344`, a 21.33 ms cadence, and
occasional `Failure in Bluetooth audio transport …/sepN/fdN`. Node suspension was
investigated first and is *not* the cause.)

---

## Touch Bar

The Shiny shell draws the bar itself (see
[display & input](../host/display-input.md#the-bar-as-a-surface)).
[`scripts/touchbar/install-touchbar.sh`](../../scripts/touchbar/install-touchbar.sh)
sets the machine up for it:

```bash
sudo scripts/touchbar/install-touchbar.sh            # the shell draws the bar
sudo scripts/touchbar/install-touchbar.sh --classic  # tiny-dfr's row of keys
sudo scripts/touchbar/install-touchbar.sh --uninstall
```

- The shell runs as the desktop user, so `99-shiny-touchbar.rules` gives the
  `video` group the bar's touch surface, the internal keyboard (read only for
  the Fn key; note that this lets members of `video` read that keyboard) and
  the bar's backlight. The bar's display is `root:video` already.
- `tiny-dfr` is **kept from starting** (a drop-in makes its unit conditional
  on the marker `/etc/tiny-dfr/shiny-surface`): it and the shell cannot both
  hold the display, udev would start a merely disabled unit again, and the
  packaged unit lives in `/etc/systemd/system`, where a mask cannot go. The bar lights up the next
  time the Shiny session starts; until the shell runs (or if it is an older
  build) the bar keeps its last picture.
- It also installs the udev rule that lets the desktop user write the
  `kbd_backlight` LED and the panel `backlight`.
- `--classic` lets `tiny-dfr` start again and installs Shiny's row instead: grouped
  buttons with our own icons
  ([`scripts/touchbar/icons/`](../../scripts/touchbar/icons)), a clock, the
  battery, and F1–F12 on Fn. `tiny-dfr` can only emit key codes, so each
  button sends a **Ctrl+Alt+Shift+1…9** combo that
  [`web/js/touchbar.js`](../../web/js/touchbar.js) maps back to actions.
- The script is a clean no-op unless it sees T2 hardware, and `--uninstall`
  removes everything it installed and restores the previous `tiny-dfr` config.
- **The bar comes back by itself.** `tiny-dfr` is bound to the DRM card that
  `appletbdrm` creates for the bar's display. That driver sometimes leaves the
  display interface (USB `05ac:8302`, interface class `0x10`) without a driver
  at boot or after resume: the module is loaded, the touch surface works, no
  card exists, and nothing can draw the bar, which keeps what the firmware
  last drew. The installer adds `shiny-touchbar-heal.service`
  (`/usr/local/lib/shiny/shiny-touchbar-heal`, run at boot and after every
  resume), which binds the interface again or re-selects the USB
  configuration. The shell keeps looking for the card and takes it when it
  appears; in `--classic` mode a udev rule starts `tiny-dfr` instead. To check by hand:

  ```bash
  systemctl status tiny-dfr shiny-touchbar-heal
  sudo dmesg | grep -i appletb
  ```
- The daemon needs the desktop user in `video` to reach the display devices.
- Because `tiny-dfr` owns the bar globally, the row shows in every app, not only
  the kiosk.

macOS uses a native `NSTouchBar` instead; see
[display & input](../host/display-input.md#touch-bar).

---

## Power button phantoms

T2 Macs report phantom power/sleep button presses. Shiny's kiosk logind
configuration ignores the short phantom press but keeps a deliberate long hold;
see [battery & power](../host/battery-power.md#lid-and-idle-behaviour). The
related event log is `/var/log/shiny-power.log` (`shiny-power-report`).
