#!/bin/bash
# Tests for liteaura-update-boot on a fake root: kernels, other systems on
# EFI partitions, theme files, splash arguments, menu policy. Run from the
# repository: packaging/boot/tests/test-update-boot.sh
set -eu
REPO=$(cd "$(dirname "$0")/../../.." && pwd)
SCRIPT=$REPO/packaging/boot/liteaura-update-boot
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
fails=0
pass() { echo "ok   $1"; }
fail() { echo "FAIL $1" >&2; fails=$((fails + 1)); }
has() { if grep -qF -- "$2" "$3"; then pass "$1"; else fail "$1: '$2' not in $3"; fi; }
hasnt() { if grep -qF -- "$2" "$3"; then fail "$1: '$2' in $3"; else pass "$1"; fi; }

root() {   # a fresh fake root in $R
    R=$work/root
    rm -rf "$R"
    mkdir -p "$R/etc/liteaura" "$R/boot" "$R/usr/share/liteaura/boot/grub-theme" "$R/usr/sbin"
    cat > "$R/etc/liteaura/boot.conf" <<EOF
ROOT_UUID=1111-root
FLAVOR=t2
CMDLINE="rw quiet console=tty0 console=ttyS0,115200"
$*
EOF
    for v in 7.3.7-1-t2-trixie 7.3.8-1-t2-trixie 6.12.107+deb13-amd64; do
        touch "$R/boot/vmlinuz-$v" "$R/boot/initrd.img-$v"
    done
    touch "$R/boot/vmlinuz-7.3.9-1-t2-trixie"   # no initrd yet: skipped
    cp -r "$REPO/packaging/boot/grub-theme/liteaura" "$R/usr/share/liteaura/boot/grub-theme/"
}
esps() {
    E1=$work/esp1 E2=$work/esp2
    rm -rf "$E1" "$E2"
    mkdir -p "$E1/EFI/Microsoft/Boot" "$E1/EFI/BOOT" "$E1/EFI/APPLE/EXTENSIONS" "$E2/efi/ubuntu" "$E2/efi/fedora" "$E2/efi/Empty"
    touch "$E1/EFI/Microsoft/Boot/bootmgfw.efi" "$E1/EFI/BOOT/BOOTX64.EFI" "$E1/EFI/APPLE/EXTENSIONS/Firmware.scap"
    touch "$E2/efi/ubuntu/shimx64.efi" "$E2/efi/ubuntu/grubx64.efi" "$E2/efi/fedora/grubx64.efi"
}
run() { LITEAURA_BOOT_ROOT=$R LITEAURA_BOOT_VERSION=0.5.5-1 "$SCRIPT" >/dev/null; }
cfg() { echo "$R/boot/grub/grub.cfg"; }
check_syntax() {
    if command -v grub-script-check >/dev/null 2>&1; then
        if grub-script-check "$(cfg)"; then pass "$1: grub-script-check"; else fail "$1: grub-script-check"; fi
    fi
}

# 1 · alone on the machine: hidden menu, newest T2 kernel, theme copied.
root
esps
LITEAURA_BOOT_ESPS="" run
C=$(cfg)
has "alone: hidden" "set timeout_style=hidden" "$C"
has "alone: newest kernel with an initrd" "linux /boot/vmlinuz-7.3.8-1-t2-trixie root=UUID=1111-root rw quiet console=tty0 console=ttyS0,115200" "$C"
hasnt "alone: generic kernel left out" "6.12.107" "$C"
hasnt "alone: kernel without initrd left out" "7.3.9" "$C"
has "alone: older kernel in the submenu" "LiteAura · Linux 7.3.7-1-t2-trixie" "$C"
has "alone: recovery without quiet" "rw console=tty0 console=ttyS0,115200 single" "$C"
has "alone: theme set" "set theme=\$liteaura_theme/theme.txt" "$C"
has "alone: modules from the loader's memory disk" "if insmod (memdisk)/boot/grub/x86_64-efi/test.mod; then" "$C"
T=$R/boot/grub/themes/liteaura
if [ -f "$T/theme.txt" ] && [ -f "$T/icons/windows.png" ] && [ ! -e "$T/theme.txt.in" ]; then
    pass "alone: theme files in /boot"
else
    fail "alone: theme files in /boot"
fi
has "alone: version in the theme" 'text = "VERSION 0.5.5"' "$T/theme.txt"
hasnt "alone: no splash without the Plymouth theme" "splash" "$C"
check_syntax alone

# 2 · next to Windows, Ubuntu and Fedora: menu shown, chainload entries.
root
esps
LITEAURA_BOOT_ESPS="AAAA-0001=$E1 BBBB-0002=$E2" run
has "others: menu shown" "set timeout_style=menu" "$C"
has "others: Windows" "menuentry 'Windows' --class windows" "$C"
has "others: Windows loader" "chainloader '/EFI/Microsoft/Boot/bootmgfw.efi'" "$C"
has "others: Windows partition" "search --no-floppy --fs-uuid --set=root AAAA-0001" "$C"
has "others: Ubuntu through its shim" "chainloader '/efi/ubuntu/shimx64.efi'" "$C"
has "others: Fedora" "menuentry 'Fedora' --class fedora" "$C"
hasnt "others: fallback loader left out" "BOOTX64" "$C"
hasnt "others: Apple folder left out" "APPLE" "$C"
hasnt "others: folder with no loader left out" "Empty" "$C"
first=$(grep -n "^menuentry" "$C" | head -1)
case "$first" in *"'LiteAura'"*) pass "others: LiteAura first" ;; *) fail "others: LiteAura first ($first)" ;; esac
check_syntax others

# 3 · the same ESP listed twice gives one entry each.
LITEAURA_BOOT_ESPS="AAAA-0001=$E1 AAAA-0001=$E1" run
n=$(grep -c "menuentry 'Windows'" "$C")
[ "$n" = 1 ] && pass "dedupe: one Windows entry" || fail "dedupe: $n Windows entries"

# 4 · OTHER_SYSTEMS=no and MENU=show.
root "OTHER_SYSTEMS=no
MENU=show"
esps
LITEAURA_BOOT_ESPS="AAAA-0001=$E1" run
hasnt "no others: Windows left out" "Windows" "$C"
has "no others: menu shown on request" "set timeout_style=menu" "$C"

# 5 · Plymouth theme installed: splash added, the screen the last console.
root
mkdir -p "$R/usr/share/plymouth/themes/liteaura"
touch "$R/usr/share/plymouth/themes/liteaura/liteaura.plymouth"
printf '#!/bin/sh\n' > "$R/usr/sbin/plymouthd"
chmod +x "$R/usr/sbin/plymouthd"
LITEAURA_BOOT_ESPS="" run
has "splash: added, tty0 last" "root=UUID=1111-root rw quiet console=ttyS0,115200 splash console=tty0" "$C"
has "splash: safe graphics without splash" "rw console=ttyS0,115200 console=tty0 nomodeset" "$C"
check_syntax splash

# 6 · nosplash in the configuration wins.
root 'CMDLINE="rw quiet nosplash"'
mkdir -p "$R/usr/share/plymouth/themes/liteaura"
touch "$R/usr/share/plymouth/themes/liteaura/liteaura.plymouth"
printf '#!/bin/sh\n' > "$R/usr/sbin/plymouthd"
chmod +x "$R/usr/sbin/plymouthd"
LITEAURA_BOOT_ESPS="" run
hasnt "nosplash: kept" " splash" "$C"

# 7 · without the theme files: a plain menu still boots.
root
rm -rf "$R/usr/share/liteaura/boot/grub-theme"
LITEAURA_BOOT_ESPS="" run
hasnt "no theme: no gfxmenu" "gfxmenu" "$C"
has "no theme: entry" "menuentry 'LiteAura'" "$C"
check_syntax "no theme"

# 8 · no boot.conf: nothing written.
root
rm "$R/etc/liteaura/boot.conf"
run
[ ! -e "$R/boot/grub/grub.cfg" ] && pass "no boot.conf: untouched" || fail "no boot.conf: grub.cfg written"

[ "$fails" = 0 ] || { echo "$fails failure(s)" >&2; exit 1; }
echo "all liteaura-update-boot tests passed"
