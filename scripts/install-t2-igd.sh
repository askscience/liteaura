#!/bin/sh
# install-t2-igd.sh: drive the internal panel with the Intel iGPU on a T2
# MacBook Pro with a Radeon, so the Radeon can idle.
#
#   sudo scripts/install-t2-igd.sh             # supported models only
#   sudo scripts/install-t2-igd.sh --force     # any T2 Mac with two GPUs
#   sudo scripts/install-t2-igd.sh --uninstall
#
# WHY
#   While the Radeon drives the eDP panel its memory clock stays at the
#   maximum: on a MacBookPro16,1 that is ~14 W at idle, 70 C and loud fans.
#   With the panel on the iGPU the Radeon drops to its lowest memory clock
#   (~4 W) and wakes only for what asks for it (DRI_PRIME=1, Vulkan device
#   selection). Measured: CPU package from ~70 C to ~50 C at idle.
#
# HOW
#   - apple_gmux.force_igd=1 (modprobe option) switches the panel to the iGPU
#     while the gmux driver probes;
#   - apple_gmux and i915 load from the initrd and amdgpu waits for apple_gmux
#     (softdep), otherwise amdgpu can bind the panel first;
#   - linux-t2 7.3.5-1 was built without force_igd, so a DKMS build of
#     apple-gmux with it is installed for that kernel (t2-igd/dkms);
#   - amdgpu is left out of the initrd (an initramfs hook blacklists it
#     there): its probe takes about 9 s on a MacBookPro16,1, and in the
#     initrd it held the root mount and the boot splash behind it. It loads
#     from the root filesystem instead, while the system starts;
#   - after a resume i915 restores the eDP pipe but the panel stays black
#     until the output is powered off and on: liteaura-igd-resume.service
#     cycles DPMS once after every sleep.
#
#   Tested on MacBookPro16,1. MacBookPro16,4 has the same design. The 15-inch
#   models (15,1 / 15,3) need an i915 lane quirk that linux-t2 7.3.5-1 lacks,
#   so they are left alone unless --force is given.
set -eu

SUPPORTED="MacBookPro16,1 MacBookPro16,4"
HERE=$(cd "$(dirname "$0")" && pwd)
SRC=$HERE/t2-igd
DKMS_NAME=liteaura-apple-gmux
DKMS_VER=1.0
LIBEXEC=/usr/local/lib/liteaura
MODPROBE=/etc/modprobe.d/liteaura-t2-igd.conf
MODULES=/etc/initramfs-tools/modules
UNIT=liteaura-igd-resume.service
# zz: it runs after the plymouth hook, which adds the DRM drivers.
HOOK=/etc/initramfs-tools/hooks/zz-liteaura-defer-amdgpu
OLD_HOOK=/etc/initramfs-tools/hooks/liteaura-defer-amdgpu

log() { echo "install-t2-igd: $*"; }

force=0
uninstall=0
for arg in "$@"; do
    case "$arg" in
        --force) force=1 ;;
        --uninstall) uninstall=1 ;;
        *) echo "usage: $0 [--force|--uninstall]" >&2; exit 2 ;;
    esac
done

[ "$(id -u)" = 0 ] || { echo "install-t2-igd: run as root" >&2; exit 1; }

rebuild_initrds() {
    command -v update-initramfs >/dev/null 2>&1 && update-initramfs -u -k all
}

if [ "$uninstall" = 1 ]; then
    systemctl disable "$UNIT" 2>/dev/null || true
    rm -f "/etc/systemd/system/$UNIT" "$LIBEXEC/liteaura-igd-resume" "$MODPROBE" "$HOOK" "$OLD_HOOK"
    if [ -f "$MODULES" ]; then
        sed -i '/^apple_gmux$/d; /^i915$/d' "$MODULES"
    fi
    dkms remove "$DKMS_NAME/$DKMS_VER" --all 2>/dev/null || true
    rm -rf "/usr/src/$DKMS_NAME-$DKMS_VER"
    rebuild_initrds
    log "removed; the Radeon drives the panel again from the next boot"
    exit 0
fi

model=$(cat /sys/class/dmi/id/product_name 2>/dev/null || true)
case " $SUPPORTED " in
    *" $model "*) ;;
    *)
        if [ "$force" = 0 ]; then
            log "${model:-unknown model}: not a supported dual-GPU T2 MacBook Pro, nothing to do"
            exit 0
        fi
        ;;
esac
# Both GPUs must be there: the iGPU at 00:02.0 and an AMD display device.
if [ ! -e /sys/bus/pci/devices/0000:00:02.0 ] \
    || ! grep -qs '^0x1002$' /sys/bus/pci/devices/*/vendor; then
    log "no iGPU + Radeon pair found, nothing to do"
    exit 0
fi

# 1. apple-gmux with force_igd for kernels whose own module lacks it.
needs_dkms=0
for dir in /lib/modules/*; do
    kver=${dir##*/}
    [ -d "$dir/build" ] || continue
    if ! modinfo -k "$kver" -F parm apple_gmux 2>/dev/null | grep -q '^force_igd:' \
        || modinfo -k "$kver" -n apple_gmux 2>/dev/null | grep -q '/dkms/'; then
        needs_dkms=1
    fi
done
if [ "$needs_dkms" = 1 ] && command -v dkms >/dev/null 2>&1; then
    rm -rf "/usr/src/$DKMS_NAME-$DKMS_VER"
    cp -a "$SRC/dkms" "/usr/src/$DKMS_NAME-$DKMS_VER"
    dkms add "$DKMS_NAME/$DKMS_VER" >/dev/null 2>&1 || true
    for dir in /lib/modules/*; do
        kver=${dir##*/}
        [ -d "$dir/build" ] || continue
        if dkms install "$DKMS_NAME/$DKMS_VER" -k "$kver" >/dev/null 2>&1; then
            log "apple-gmux with force_igd built for $kver"
        fi
    done
fi

# 2. Switch at probe, load the mux before either GPU driver.
cat > "$MODPROBE" <<'EOF'
# Written by install-t2-igd.sh: the internal panel runs on the Intel iGPU.
options apple_gmux force_igd=1
softdep amdgpu pre: apple_gmux
softdep i915 pre: apple_gmux
EOF
touch "$MODULES"
for module in apple_gmux i915; do
    grep -qx "$module" "$MODULES" || echo "$module" >> "$MODULES"
done

# 3. amdgpu after the root mount: the panel does not need it to boot.
cat > "$HOOK" <<'EOF'
#!/bin/sh
# Written by install-t2-igd.sh: the panel runs on the iGPU, so amdgpu waits
# for the root filesystem; its slow probe held the boot splash in the initrd.
PREREQ=""
prereqs() { echo "$PREREQ"; }
case "$1" in prereqs) prereqs; exit 0 ;; esac
. /usr/share/initramfs-tools/hook-functions
mkdir -p "$DESTDIR/etc/modprobe.d"
echo "blacklist amdgpu" > "$DESTDIR/etc/modprobe.d/liteaura-defer-amdgpu.conf"
# Hooks only mark modules (manual_add_modules); they are copied after the
# last hook, so drop amdgpu from that list and from what is already there.
if [ -n "${__MODULES_TO_ADD:-}" ] && [ -f "$__MODULES_TO_ADD" ]; then
    grep -v -E '(^|/)amdgpu(\.ko.*)?$' "$__MODULES_TO_ADD" > "$__MODULES_TO_ADD.tmp" || true
    mv "$__MODULES_TO_ADD.tmp" "$__MODULES_TO_ADD"
fi
find "$DESTDIR/usr/lib/modules" "$DESTDIR/lib/modules" -name 'amdgpu.ko*' -delete 2>/dev/null || true
exit 0
EOF
chmod 0755 "$HOOK"
rm -f "$OLD_HOOK"

# 4. Bring the panel back after every resume.
install -D -m 0755 "$SRC/liteaura-igd-resume" "$LIBEXEC/liteaura-igd-resume"
install -m 0644 "$SRC/$UNIT" "/etc/systemd/system/$UNIT"
systemctl enable "$UNIT" >/dev/null 2>&1 || true

rebuild_initrds
log "done: the iGPU drives the panel from the next boot (${model:-forced})"
