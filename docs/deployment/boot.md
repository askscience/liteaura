# Boot menu and splash

A system set up by the LiteAura installer boots through a GRUB menu written by
[`liteaura-update-boot`](../../packaging/boot/liteaura-update-boot) and shows
the LiteAura Plymouth splash while it starts. A Debian system that only has
the `liteaura` package keeps its own bootloader and splash: both need the
installer's `/etc/liteaura/boot.conf`.

## The menu

The installer's EFI loader (`EFI/BOOT/BOOTX64.EFI`, made by
`grub-mkstandalone`) holds only a stub that finds the root filesystem and
reads `/boot/grub/grub.cfg`. That file is the menu, and
`liteaura-update-boot` writes it:

- after every kernel install or removal (`/etc/kernel/postinst.d` and
  `postrm.d`, `zz-liteaura-boot`);
- when the `liteaura` package is configured, so a new theme or version label
  reaches `/boot`;
- once by the installer.

Entries, in order:

| Entry | What it starts |
|---|---|
| LiteAura | the newest kernel of the machine's flavour (`t2` or `generic`) with an initrd |
| Other systems | every loader found in `EFI/<vendor>/` on the EFI system partitions: Windows Boot Manager, or another distribution's `shimx64.efi`, `grubx64.efi` or `systemd-bootx64.efi`, chainloaded |
| Advanced options for LiteAura | every installed kernel, safe graphics (`nomodeset`, no splash), recovery (`single`), the memory test when `memtest86+x64.efi` is in `/boot` |
| Firmware settings | `fwsetup`, only when the firmware supports it |

`EFI/BOOT` (the fallback loader), `EFI/Apple` and `EFI/tools` are skipped.
macOS lives on APFS, which GRUB cannot read: on a Mac it still starts from
the Option-key picker. Partitions that are not mounted are mounted read-only
for the scan and unmounted at once.

With another system found the menu shows for 5 seconds; alone, it is hidden
for 1 second and Esc shows it. `/etc/liteaura/boot.conf` can change that:

```sh
MENU=auto|show|hide     # auto: shown only with another system
OTHER_SYSTEMS=yes|no    # no: leave other systems out of the menu
```

### Modules

The stub sets GRUB's `prefix` to `/boot/grub` on the root filesystem, where
there are no modules, so a menu that needed anything beyond the stub's few
preloaded modules failed. The modules are in the stub's memory disk
(`grub-mkstandalone` packs them all); `grub.cfg` points `prefix` there first.
This works for every loader the installer has written, old ones included.

### Theme

[`packaging/boot/grub-theme/liteaura`](../../packaging/boot/grub-theme/liteaura)
holds the theme: background, brand image, one 44 px icon per entry class
(`--class`), the selection box, the countdown bar and bitmap fonts (Inter 24,
Noto Sans Mono 14). The package installs it in
`/usr/share/liteaura/boot/grub-theme`, and `liteaura-update-boot` copies it to
`/boot/grub/themes/liteaura`, writing `theme.txt` from `theme.txt.in` with the
installed version. The layout uses screen percentages and is tested at
1920×1080 and 1280×800. Without the theme files the menu falls back to GRUB's
text menu.

The live ISO's menu (`scripts/live/grub.cfg`) uses the same theme, copied by
`build-live-iso.sh` with a `LIVE` label.

## The splash

[`packaging/boot/plymouth/liteaura`](../../packaging/boot/plymouth/liteaura)
is a Plymouth script theme: on black, a line with a white head and a tail
fading through violet to blue runs around the outline of the 9 and never
closes it, one lap in 2.4 s. The loop has no beginning or end, so a quick boot
and a slow one both look finished. Plymouth's script plugin draws in software
and redraws the area of every sprite that changes, so only the line's small
frame (60 pre-drawn images) changes, 25 times a second: an earlier design with
a moving, screen-sized aura stuttered on a 3072×1920 panel. A disk password is
asked on the same screen (lock, field, dots). The images are sized for a 1080-line screen and scaled to the real one.

- The ISO build sets it as the default theme in the live rootfs, so both
  live initrds and every installed system have it. The live menu's two
  normal entries pass `splash` (the safe-graphics one does not); before
  0.5.6 they did not, and the live USB never showed the splash.
- On a system installed before, the package's postinst sets it once (marker
  `/var/lib/liteaura/boot-splash`, so a later choice of theme stays) and
  rebuilds the initramfs.
- `liteaura-update-boot` adds `splash` to the kernel arguments when the
  theme and `plymouthd` are installed and the configuration has no
  `nosplash`, and moves `console=tty0` last: Plymouth draws on the last
  console. Safe graphics and recovery start without the splash.

## Debian's own GRUB

A Debian system that boots with Debian's GRUB (`update-grub`), not the
installer's, can take the same look with
[`scripts/install-boot-theme.sh`](../../scripts/install-boot-theme.sh), run as
root: the theme goes to `/boot/grub/themes/liteaura` and a drop-in,
`/etc/default/grub.d/liteaura-theme.cfg`, turns it on. `--splash` also
installs the Plymouth theme, sets it as default (rebuilding the initramfs) and
adds `splash` to `GRUB_CMDLINE_LINUX_DEFAULT` in the drop-in. `--uninstall`
removes both. Debian's entries keep their names and their Debian icon.

## Rendering the images

[`packaging/boot/theme-src/render.mjs`](../../packaging/boot/theme-src/render.mjs)
draws every image of both themes with Playwright and builds the GRUB fonts
with `grub-mkfont`; see its README. The outputs are committed.

## Tests

[`packaging/boot/tests/test-update-boot.sh`](../../packaging/boot/tests/test-update-boot.sh)
runs the script on a fake root (kernels, EFI partitions with Windows, Ubuntu
and Fedora loaders, theme and splash files) and checks the menu with
`grub-script-check`; CI runs it. The look was checked in QEMU with OVMF:
the installer's real stub booting a root image, and a `grub-mkrescue` image
for the live menu.

## Source map

| File | Role |
|---|---|
| `packaging/boot/liteaura-update-boot` | writes `grub.cfg`, copies the theme |
| `packaging/boot/zz-liteaura-boot` | kernel hook that runs it |
| `packaging/boot/grub-theme/liteaura/` | GRUB theme |
| `packaging/boot/plymouth/liteaura/` | Plymouth theme |
| `packaging/boot/theme-src/` | image sources and renderer |
| `scripts/build-deb.sh` | installs both themes, postinst |
| `scripts/build-live-iso.sh` | default splash in the image, live menu theme |
| `scripts/live/grub.cfg` | live ISO menu |
| `scripts/install-boot-theme.sh` | the themes on a system with Debian's GRUB |
| `crates/shiny-installer-helper/src/engine.rs` | EFI stub, `boot.conf`, first run |
