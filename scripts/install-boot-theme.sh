#!/bin/sh
# install-boot-theme.sh: put LiteAura's boot menu theme, and on request its
# boot splash, on a Debian system that boots with Debian's own GRUB
# (update-grub). Systems set up by the LiteAura installer get both from the
# package (liteaura-update-boot) and do not need this.
#
#   sudo scripts/install-boot-theme.sh            # GRUB theme
#   sudo scripts/install-boot-theme.sh --splash   # GRUB theme + Plymouth splash
#   sudo scripts/install-boot-theme.sh --uninstall
#
# The GRUB theme goes to /boot/grub/themes/liteaura and is turned on by a
# drop-in, /etc/default/grub.d/liteaura-theme.cfg; /etc/default/grub is not
# edited. --splash installs plymouth if needed, the theme in
# /usr/share/plymouth/themes/liteaura, sets it as default (which rebuilds
# the initramfs) and adds "splash" to the kernel arguments in the same
# drop-in. Debian's own menu entries keep their names and icons.
set -eu

REPO_DIR=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
GRUB_SRC=$REPO_DIR/packaging/boot/grub-theme/liteaura
PLY_SRC=$REPO_DIR/packaging/boot/plymouth/liteaura
GRUB_DEST=/boot/grub/themes/liteaura
PLY_DEST=/usr/share/plymouth/themes/liteaura
DROPIN=/etc/default/grub.d/liteaura-theme.cfg
MARK=/var/lib/liteaura/boot-theme-splash

usage() {
    awk 'NR > 1 { if ($0 !~ /^#/) exit; sub(/^# ?/, ""); print }' "$0"
    exit "${1:-0}"
}

[ "$(id -u)" -eq 0 ] || { echo "Run as root: sudo $0 $*" >&2; exit 1; }
command -v update-grub >/dev/null 2>&1 || { echo "update-grub not found: this script is for Debian's GRUB" >&2; exit 1; }

splash=no
action=install
for arg in "$@"; do
    case "$arg" in
        --splash) splash=yes ;;
        --uninstall) action=uninstall ;;
        -h | --help) usage 0 ;;
        *) usage 1 ;;
    esac
done

if [ "$action" = uninstall ]; then
    rm -f "$DROPIN"
    rm -rf "$GRUB_DEST"
    if [ -e "$MARK" ]; then
        # Back to Debian's default splash; the initramfs is rebuilt.
        plymouth-set-default-theme -R --reset >/dev/null 2>&1 || true
        rm -rf "$PLY_DEST" "$MARK"
    fi
    update-grub
    echo "LiteAura boot theme removed."
    exit 0
fi

[ -f "$GRUB_SRC/theme.txt.in" ] || { echo "theme files not found in $GRUB_SRC" >&2; exit 1; }

version=$(dpkg-query -W -f '${Version}' liteaura 2>/dev/null || true)
if [ -z "$version" ]; then
    version=$(sed -n 's/^version *= *"\(.*\)"/\1/p' "$REPO_DIR/Cargo.toml" | head -1)
fi
label=
[ -n "$version" ] && label="VERSION ${version%%[-+~]*}"

rm -rf "$GRUB_DEST.new"
mkdir -p "$GRUB_DEST.new"
cp -r "$GRUB_SRC"/. "$GRUB_DEST.new"/
rm -f "$GRUB_DEST.new/theme.txt.in"
sed "s|@VERSION@|$label|" "$GRUB_SRC/theme.txt.in" > "$GRUB_DEST.new/theme.txt"
rm -rf "$GRUB_DEST"
mv "$GRUB_DEST.new" "$GRUB_DEST"

mkdir -p "$(dirname "$DROPIN")"
{
    echo "# Written by LiteAura's install-boot-theme.sh; removed by --uninstall."
    echo "GRUB_THEME=$GRUB_DEST/theme.txt"
    echo "GRUB_GFXMODE=1920x1080,1920x1200,1680x1050,1440x900,1280x800,auto"
    echo "GRUB_TERMINAL_OUTPUT=gfxterm"
} > "$DROPIN.new"

if [ "$splash" = yes ]; then
    if ! command -v plymouth-set-default-theme >/dev/null 2>&1; then
        apt-get install -y plymouth
    fi
    rm -rf "$PLY_DEST"
    mkdir -p "$PLY_DEST"
    cp "$PLY_SRC"/* "$PLY_DEST"/
    mkdir -p "$(dirname "$MARK")"
    : > "$MARK"
    {
        echo "GRUB_GFXPAYLOAD_LINUX=keep"
        echo 'case " $GRUB_CMDLINE_LINUX_DEFAULT " in *" splash "*) ;; *) GRUB_CMDLINE_LINUX_DEFAULT="$GRUB_CMDLINE_LINUX_DEFAULT splash" ;; esac'
    } >> "$DROPIN.new"
    # Sets the theme and rebuilds the initramfs of every kernel.
    plymouth-set-default-theme -R liteaura
fi
mv "$DROPIN.new" "$DROPIN"

update-grub
echo "LiteAura boot theme installed${version:+ ($label)}. It shows at the next boot."
