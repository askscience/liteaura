#!/usr/bin/env bash
# Build the LiteAura live installer ISO without root.
#
# The base is a minimal Debian 13 made with mmdebstrap (no desktop, no apps):
# only what a live LiteAura session and its installer need is added to it,
# all with apt, so every file belongs to a package. LiteAura comes from its
# signed APT repository (so later updates come from the same suite), the T2
# kernel and userspace from the T2 repository; then the bootable image is
# built with GRUB. Nothing on the host is installed and no running service is
# touched.
set -euo pipefail

REPO=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
BUILD=${LITEAURA_ISO_BUILD:-$HOME/liteaura-iso}
OUTDIR=${LITEAURA_ISO_OUT:-$BUILD/out}
ISO_NAME=liteaura-live-t2-amd64.iso
# The T2 kernel comes from the T2 repository (linux-t2, its newest version);
# the version is read back from the image after the install.
T2_KVER=
T2_KEYRING=${LITEAURA_T2_KEYRING:-$REPO/packaging/t2-ubuntu-repo.gpg}
T2_REPO_PAGES=https://adityagarg8.github.io/t2-ubuntu-repo
T2_REPO_TRIXIE=https://github.com/AdityaGarg8/t2-ubuntu-repo/releases/download/trixie
# Installed from the T2 repository: the kernel (with headers, so DKMS modules
# follow kernel updates), the APFS driver that reads macOS for the Wi-Fi
# firmware, the firmware renamer, and the T2 userspace. No Apple firmware is
# shipped: t2-firmware.sh takes it from each Mac's own macOS at boot.
T2_PACKAGES="linux-t2 apfs-dkms dkms build-essential apple-firmware-script
    tiny-dfr t2fanrd t2-touchid t2-ncm apple-t2-audio-config"
# The version installed from the repository; read back after the install.
PKG_VERSION=
APT_KEYRING=${LITEAURA_KEYRING:-$REPO/packaging/liteaura-archive.gpg}
APT_URL=${LITEAURA_APT_URL:-https://askscience.github.io/liteaura/apt}
DEBIAN_MIRROR=${LITEAURA_DEBIAN_MIRROR:-http://deb.debian.org/debian}
# Not dependencies of liteaura, but wanted in the image: the voice pack builds
# its own venvs (faster-whisper, Supertonic) on the first online start, and the
# kiosk uses the serial-port and quick WebEngine/WebChannel modules.
# Printing and scanning (Scan & Print): CUPS with driverless printers, ipp-usb
# for USB multifunction devices, avahi to find devices on the network and
# libnss-mdns to reach them by their .local names, SANE
# with sane-airscan for driverless (eSCL/WSD) scanners. No cups-browsed:
# printers are added when the user picks them.
# The minimal Debian the image starts from. Grouped by what needs them:
# live boot and its account; the kernels; console, locales and keyboard;
# X and the LightDM autologin of the live session; graphics drivers; audio
# (PulseAudio for generic PCs, PipeWire for the T2 DSP; the session picks);
# network and Bluetooth; disks, power and accounts over D-Bus; fonts for the
# 26 interface languages; firmware for common Wi-Fi, GPUs and sound; the
# installer's tools (GRUB EFI modules for grub-mkstandalone, partitioning).
BASE_PACKAGES="systemd-sysv systemd-timesyncd dbus dbus-user-session dbus-x11 udev kmod
    live-boot live-config live-config-systemd live-tools user-setup sudo
    linux-image-amd64 initramfs-tools zstd
    locales tzdata console-setup keyboard-configuration
    xserver-xorg xserver-xorg-video-all xserver-xorg-input-all xinit x11-xserver-utils
    lightdm lightdm-gtk-greeter
    libgl1-mesa-dri mesa-vulkan-drivers va-driver-all
    pulseaudio pulseaudio-module-bluetooth pipewire pipewire-bin pipewire-pulse
    wireplumber libspa-0.2-bluetooth alsa-utils
    network-manager wpasupplicant iw wireless-regdb rfkill bluez bluez-firmware
    polkitd udisks2 upower accountsservice
    fonts-dejavu-core fonts-noto-core fonts-noto-cjk fonts-noto-color-emoji
    firmware-linux-free firmware-misc-nonfree firmware-amd-graphics firmware-intel-graphics
    firmware-intel-misc firmware-intel-sound firmware-sof-signed firmware-iwlwifi
    firmware-realtek firmware-atheros firmware-brcm80211 firmware-mediatek firmware-libertas
    firmware-cirrus firmware-nvidia-graphics intel-microcode amd64-microcode
    grub-efi-amd64-bin grub-common parted e2fsprogs dosfstools ntfs-3g exfatprogs
    ca-certificates curl pciutils usbutils dmidecode poppler-utils
    libpam-systemd rtkit pulseaudio-utils procps psmisc rsync uuid-runtime xclip
    iproute2 iputils-ping less nano"
# Recommended by liteaura (apt installs without recommends) and wanted here.
EXTRA_PACKAGES="plymouth matchbox-window-manager gcc libc6-dev
    libqt6serialport6 libqt6webenginequick6 libqt6webchannelquick6
    libqt6positioning6-plugins fonts-roboto-unhinted
    python3-pip-whl python3-setuptools-whl python3.13-venv python3-venv
    cups cups-client cups-filters ipp-usb avahi-daemon libnss-mdns
    libsane1 sane-utils sane-airscan
    printer-driver-hpcups libsane-hpaio printer-driver-gutenprint
    printer-driver-brlaser foomatic-db-compressed-ppds
    fwupd modemmanager usb-modeswitch btrfs-progs"
# No thermald or power-profiles-daemon: on a T2 Mac the firmware and t2fanrd
# already manage heat, and a second regulator would slow local models that
# run hot on purpose.

TOOLS="$BUILD/tools"
DEBS="$BUILD/debs"
ROOTFS="$BUILD/rootfs"
ISO_STAGE="$BUILD/iso-stage"
OUT="$OUTDIR/$ISO_NAME"

log() { printf '\n== %s ==\n' "$*"; }
die() { printf 'error: %s\n' "$*" >&2; exit 1; }

[ "$(id -u)" -eq 0 ] && die "run this as your normal user; it is designed to build rootless"
mkdir -p "$BUILD" "$DEBS" "$TOOLS" "$OUTDIR"

install_tools() {
    local pkg
    for pkg in squashfs-tools xorriso libisoburn1t64 libisofs6t64 libburn4t64 libjte2 mtools grub-pc-bin grub-efi-amd64-bin; do
        compgen -G "$DEBS/${pkg}_*.deb" >/dev/null && continue
        (cd "$DEBS" && apt-get download "$pkg" >/dev/null 2>&1) || true
    done
    local deb
    for deb in "$DEBS"/*.deb; do
        [ -f "$deb" ] || continue
        dpkg-deb -x "$deb" "$TOOLS"
    done
    export PATH="$TOOLS/usr/bin:/usr/sbin:/sbin:$PATH"
    export LD_LIBRARY_PATH="$TOOLS/usr/lib/x86_64-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
    command -v mksquashfs >/dev/null || die "mksquashfs not available"
    command -v unsquashfs >/dev/null || die "unsquashfs not available"
    command -v xorriso >/dev/null || die "xorriso not available"
    command -v mformat >/dev/null || die "mformat not available"
    command -v grub-mkrescue >/dev/null || die "grub-mkrescue not available"
}

# The image is owned by real users and groups (root, polkitd, lp, messagebus…)
# with its setuid/setgid bits, so the build works in a user namespace that
# maps root to the build user and the other ids to its subordinate range
# (/etc/subuid): as_root runs a command there. mmdebstrap hands the base over
# as a tar, unpacked and later squashed in that namespace, so the live system
# and every installed disk keep the packages' owners and modes. Device nodes
# stay out: the live system's /dev is devtmpfs.
create_base() {
    command -v mmdebstrap >/dev/null || die "mmdebstrap is needed (apt install mmdebstrap uidmap)"
    log "creating the minimal Debian base with mmdebstrap"
    local tar="$BUILD/base.tar" packages
    packages=$(echo $BASE_PACKAGES | tr ' ' ',')
    rm -f "$tar"
    mmdebstrap --mode=unshare --variant=minbase --format=tar \
        --components="main contrib non-free non-free-firmware" \
        --include="$packages" \
        --aptopt='Acquire::Retries "3"' \
        --dpkgopt='path-exclude=/usr/share/doc/*' --dpkgopt='path-include=/usr/share/doc/*/copyright' \
        --dpkgopt='path-exclude=/usr/share/man/*' --dpkgopt='path-exclude=/usr/share/info/*' \
        trixie "$tar" \
        "deb $DEBIAN_MIRROR trixie main contrib non-free non-free-firmware" \
        "deb $DEBIAN_MIRROR trixie-updates main contrib non-free non-free-firmware" \
        "deb http://security.debian.org/debian-security trixie-security main contrib non-free non-free-firmware" \
        >"$BUILD/mmdebstrap.log" 2>&1 || { tail -40 "$BUILD/mmdebstrap.log" >&2; die "mmdebstrap failed"; }
    as_root rm -rf "$ROOTFS"
    mkdir -p "$ROOTFS"
    as_root tar -xf "$tar" -C "$ROOTFS" --same-owner --preserve-permissions --numeric-owner \
        --exclude='./dev/*' || die "could not unpack the base"
    rm -f "$tar"
    chmod 0755 "$ROOTFS"
    mkdir -p "$ROOTFS/dev" "$ROOTFS/proc" "$ROOTFS/sys" "$ROOTFS/run" "$ROOTFS/tmp"
    # Installed systems keep Debian's updates and security fixes.
    rm -f "$ROOTFS/etc/apt/sources.list"
    printf '%s\n' \
        'Types: deb' "URIs: $DEBIAN_MIRROR" 'Suites: trixie trixie-updates' \
        'Components: main contrib non-free non-free-firmware' \
        'Signed-By: /usr/share/keyrings/debian-archive-keyring.gpg' '' \
        'Types: deb' 'URIs: http://security.debian.org/debian-security' 'Suites: trixie-security' \
        'Components: main contrib non-free non-free-firmware' \
        'Signed-By: /usr/share/keyrings/debian-archive-keyring.gpg' \
        > "$ROOTFS/etc/apt/sources.list.d/debian.sources"
    echo liteaura > "$ROOTFS/etc/hostname"
    printf '127.0.0.1 localhost\n127.0.1.1 liteaura\n' > "$ROOTFS/etc/hosts"
    # PipeWire's packages enable its user units for everyone; the live session
    # starts PulseAudio on generic PCs and switches to PipeWire on a T2 Mac
    # (t2-live-setup.sh), so no audio unit is enabled globally here.
    rm -f "$ROOTFS"/etc/systemd/user/*.wants/pipewire* "$ROOTFS"/etc/systemd/user/*.wants/wireplumber* \
        "$ROOTFS"/etc/systemd/user/*.wants/filter-chain*
    rm -f "$ROOTFS/var/lib/dbus/machine-id"
    : > "$ROOTFS/etc/machine-id"
    log "base: $(grep -c '^Package: ' "$ROOTFS/var/lib/dpkg/status") packages"
}

copy_missing_libs() {
    local binary=$1 lib src dest real real_dest
    # Shared modules do not carry the executable bit, but ldd still works on
    # them and their dependencies are exactly what we need to stage.
    [ -f "$binary" ] || return 0
    while IFS= read -r lib; do
        [ -n "$lib" ] || continue
        [ -e "$lib" ] || continue
        case "$lib" in
            /lib64/*|/lib/x86_64-linux-gnu/ld-*|/usr/lib/x86_64-linux-gnu/ld-*) continue ;;
        esac
        src=$lib
        case "$src" in
            "$TOOLS"/*) dest=${src#"$TOOLS"} ;;
            *) dest=$src ;;
        esac
        if [ ! -e "$ROOTFS$dest" ]; then
            mkdir -p "$ROOTFS$(dirname "$dest")"
            cp -a "$src" "$ROOTFS$dest"
        fi
        real=$(readlink -f "$src" 2>/dev/null || true)
        [ -n "$real" ] || continue
        case "$real" in
            "$TOOLS"/*) real_dest=${real#"$TOOLS"} ;;
            *) real_dest=$real ;;
        esac
        if [ -e "$real" ] && [ ! -e "$ROOTFS$real_dest" ]; then
            mkdir -p "$ROOTFS$(dirname "$real_dest")"
            cp -a "$real" "$ROOTFS$real_dest"
        fi
    done < <(ldd "$binary" 2>/dev/null | awk '/=> \// {print $3} /^[[:space:]]*\/.*ld-linux/ {print $1}')
}

stage_app() {
    log "staging LiteAura application"
    install -d "$ROOTFS/usr/bin" "$ROOTFS/usr/libexec/shiny" "$ROOTFS/usr/lib/shiny/plugins" \
        "$ROOTFS/usr/share/shiny/web" "$ROOTFS/usr/share/shiny/backgrounds" \
        "$ROOTFS/usr/share/shiny/iconsets" "$ROOTFS/var/lib/shiny" "$ROOTFS/var/log/shiny"
    install -m 0755 "$REPO/target/release/shiny" "$ROOTFS/usr/bin/shiny"
    install -m 0755 "$REPO/target/release/liteaura" "$ROOTFS/usr/bin/liteaura"
    install -m 0755 "$REPO/target/release/shiny-installer-helper" "$ROOTFS/usr/libexec/shiny/shiny-installer-helper"
    if [ -x /usr/bin/matchbox-window-manager ]; then
        install -m 0755 /usr/bin/matchbox-window-manager "$ROOTFS/usr/bin/matchbox-window-manager"
        [ -d /etc/matchbox ] && cp -a /etc/matchbox "$ROOTFS/etc/"
        [ -d /usr/share/matchbox ] && cp -a /usr/share/matchbox "$ROOTFS/usr/share/"
        copy_missing_libs "$ROOTFS/usr/bin/matchbox-window-manager"
    fi

    cp -a "$REPO/web/." "$ROOTFS/usr/share/shiny/web/"
    [ -d "$REPO/web/backgrounds" ] && cp -a "$REPO/web/backgrounds/." "$ROOTFS/usr/share/shiny/backgrounds/"
    [ -d "$REPO/assets/iconsets" ] && cp -a "$REPO/assets/iconsets/." "$ROOTFS/usr/share/shiny/iconsets/"

    local dir name
    for dir in "$REPO"/data/plugins/*/; do
        name=$(basename "$dir")
        case "$name" in
            *.bak|hello) continue ;;
        esac
        [ -f "$dir/plugin.toml" ] || continue
        cp -a "$dir" "$ROOTFS/usr/lib/shiny/plugins/$name"
    done

    if [ -d "$HOME/.local/share/shiny/plugins/installer" ]; then
        cp -a "$HOME/.local/share/shiny/plugins/installer" "$ROOTFS/usr/lib/shiny/plugins/installer"
    else
        install -d "$ROOTFS/usr/lib/shiny/plugins/installer"
        cp -a "$REPO/plugins/installer/plugin.toml" "$ROOTFS/usr/lib/shiny/plugins/installer/"
        cp -a "$REPO/plugins/installer/web" "$ROOTFS/usr/lib/shiny/plugins/installer/"
        cp -a "$REPO/target/release/libshiny_installer_plugin.so" "$ROOTFS/usr/lib/shiny/plugins/installer/"
    fi

    copy_missing_libs "$ROOTFS/usr/bin/shiny"
    copy_missing_libs "$ROOTFS/usr/bin/liteaura"
    copy_missing_libs "$ROOTFS/usr/libexec/shiny/shiny-installer-helper"
    local so
    for so in "$ROOTFS"/usr/lib/shiny/plugins/*/*.so "$ROOTFS"/usr/lib/shiny/plugins/*/bin/*; do
        [ -f "$so" ] && copy_missing_libs "$so"
    done
}

# The default plugins (packaging/default-plugins) ship in the image, so the
# live session is complete without a network and an installed system has them
# for every account. The seeding server installs them from the signed
# catalogue, one request each (no server installs plugins on its own), then
# they move to the image's system plugin folder. The catalogue still updates them:
# a newer build installs into the account's own folder and takes precedence.
seed_live_account() {
    log "seeding the live LiteAura account database and the default plugins"
    # The server that seeds is the one just installed from the repository, so
    # the database carries exactly the migrations of the shipped version.
    local seed="$BUILD/seed" db="$BUILD/seed/db/shiny.db" pid i name missing=""
    local defaults="$REPO/packaging/default-plugins"
    local system="$ROOTFS/usr/lib/shiny/plugins"
    [ -x "$ROOTFS/usr/bin/shiny" ] || die "liteaura is not installed in the image"
    # Servers up to 0.5.7 install what this file lists on their own. The
    # image's list is the one that matches what it ships, so such a server
    # finds nothing missing (newer servers no longer read it).
    if [ -e "$ROOTFS/usr/share/shiny/default-plugins" ]; then
        install -m 0644 "$defaults" "$ROOTFS/usr/share/shiny/default-plugins"
    fi
    rm -rf "$seed"
    mkdir -p "$seed/home" "$seed/run" "$seed/plugins" "$seed/db"
    # Its own session, so the plugin processes it starts stop with it.
    HOME="$seed/home" XDG_RUNTIME_DIR="$seed/run" \
        DATABASE_URL="sqlite://$db" SERVER_HOST=127.0.0.1 SERVER_PORT=18183 \
        LOG_FILE="$seed/shiny.log" WEB_DIR="$ROOTFS/usr/share/shiny/web" \
        PLUGINS_DIR="$seed/plugins" SYSTEM_PLUGINS_DIR="$system" \
        SHINY_PLUGIN_KEYRING="$ROOTFS/usr/share/keyrings/liteaura-archive.gpg" \
        SHINY_PLUGIN_AUTO_UPDATE=0 \
        SHINY_AUTH_ENABLED=false SHINY_LINUX_USERS=false SHINY_HOME_MODE=virtual \
        SUPERTONIC_AUTO_INSTALL=0 WHISPER_AUTO_INSTALL=0 \
        AUTO_START_SUPERTONIC=false AUTO_START_WHISPER=false AUTO_START_QWEN_TTS=false \
        setsid "$ROOTFS/usr/bin/shiny" >"$seed/server.out" 2>&1 &
    pid=$!
    for i in $(seq 1 80); do
        curl -sf http://127.0.0.1:18183/api/health/live >/dev/null 2>&1 && break
        sleep 0.25
    done
    curl -fsS -X POST http://127.0.0.1:18183/api/auth/register \
        -H 'Content-Type: application/json' \
        -d '{"username":"user","password":"live-installer"}' >/dev/null \
        || { kill -- "-$pid" 2>/dev/null || true; die "could not seed the live account"; }
    local token
    token=$(curl -fsS -X POST http://127.0.0.1:18183/api/auth/login \
        -H 'Content-Type: application/json' \
        -d '{"username":"user","password":"live-installer"}' \
        | python3 -c 'import json, sys; r = json.load(sys.stdin); print(r.get("data", r)["token"])') \
        || { kill -- "-$pid" 2>/dev/null || true; die "could not sign in to the seeding server"; }
    # Ask once for each missing default; one still missing a minute later
    # (a request made before the catalogue loaded) is asked again. Asking
    # while it installs would install it twice.
    local asked=""
    for i in $(seq 1 120); do
        missing=$(curl -fsS -H "Authorization: Bearer $token" \
            http://127.0.0.1:18183/api/plugins/catalog 2>/dev/null \
            | python3 -c '
import json, sys
wanted = [l.strip() for l in open(sys.argv[1]) if l.strip() and not l.startswith("#")]
entries = json.load(sys.stdin)["data"]
entries = entries.get("plugins", entries) if isinstance(entries, dict) else entries
have = {e["name"] for e in entries if e.get("installed_version")}
offered = {e["name"] for e in entries}
if not offered:
    print("catalogue-not-loaded")
else:
    print(" ".join(n for n in wanted if n in offered and n not in have))
' "$defaults" 2>/dev/null || echo "?")
        [ -z "$missing" ] && break
        if [ "$missing" != "?" ] && [ "$missing" != "catalogue-not-loaded" ]; then
            [ $((i % 12)) -eq 0 ] && asked=""
            for name in $missing; do
                case " $asked " in *" $name "*) continue ;; esac
                asked="$asked $name"
                curl -fsS -X POST http://127.0.0.1:18183/api/plugins/catalog/install \
                    -H "Authorization: Bearer $token" -H 'Content-Type: application/json' \
                    -d "{\"name\":\"$name\"}" >/dev/null 2>&1 || true
            done
        elif [ "$missing" = "catalogue-not-loaded" ]; then
            curl -fsS -X POST http://127.0.0.1:18183/api/plugins/catalog/refresh \
                -H "Authorization: Bearer $token" >/dev/null 2>&1 || true
        fi
        sleep 5
    done
    kill -- "-$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
    [ -z "$missing" ] || { tail -20 "$seed/plugins/install.log" >&2 2>/dev/null; die "default plugins not installed: $missing"; }
    local dir count=0
    for dir in "$seed/plugins"/*/; do
        name=$(basename "$dir")
        # Plugin names have no dots: a "name.bak" is an install's backup.
        case "$name" in *.*) continue ;; esac
        [ -f "$dir/plugin.toml" ] || continue
        rm -rf "${system:?}/$name"
        mv "$dir" "$system/$name"
        count=$((count + 1))
    done
    log "default plugins in the image: $count ($(du -sh "$system" | cut -f1) with the packaged ones)"
    [ -s "$db" ] || die "seeded live database was not created"
    # The server folds its write-ahead log into the file when it stops. Only
    # the file is shipped, so a log left behind would mean a seed without
    # the account.
    [ ! -s "$db-wal" ] || die "seeded live database still has a write-ahead log"
    install -d "$ROOTFS/usr/share/shiny/live"
    install -m 0600 "$db" "$ROOTFS/usr/share/shiny/live/seed.db"
    rm -rf "$seed"
}

# A private /proc (own PID namespace) is mounted for the command: kernel
# packages and DKMS builds need it (objtool reads /proc while linking).
# root in the build namespace: uid 0 is the build user, 1-65535 its
# subordinate ids, so the image's owners are kept (see create_base).
as_root() {
    unshare --map-root-user --map-auto "$@"
}

in_root() {
    unshare --map-root-user --map-auto -pf --mount bash -c '
        root=$1; shift
        mount -t proc proc "$root/proc" 2>/dev/null || true
        exec /usr/sbin/chroot "$root" /usr/bin/env \
            PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin \
            DEBIAN_FRONTEND=noninteractive "$@"
    ' in_root "$ROOTFS" "$@"
}

# apt inside the image, rootless: a user namespace maps only root, so apt may
# not drop to its _apt sandbox user. The build reads Debian and the LiteAura
# suite from a list of its own (the image's list also names the live medium,
# which does not exist while building).
apt_in_root() {
    in_root apt-get -o APT::Sandbox::User=root \
        -o Dir::Etc::SourceList=/tmp/liteaura-build.list \
        -o Dpkg::Options::=--force-confdef -o Dpkg::Options::=--force-confold "$@"
}

# Maintainer scripts of the T2 packages expect a running system: t2-ncm asks
# NetworkManager (nmcli) for the T2 bridge's profile, t2-touchid runs
# `systemctl enable --now`. Nothing runs while building, so for the duration
# of the install nmcli answers "no profiles" (liteaura-t2-ncm.service makes
# the profile at boot) and systemctl enables units without starting anything.
# The real tools are set aside and put back.
build_stubs_on() {
    local tool
    for tool in nmcli systemctl; do
        [ -e "$ROOTFS/usr/bin/$tool" ] && mv "$ROOTFS/usr/bin/$tool" "$ROOTFS/usr/bin/$tool.liteaura-build"
    done
    printf '#!/bin/sh\nexit 0\n' > "$ROOTFS/usr/bin/nmcli"
    cat > "$ROOTFS/usr/bin/systemctl" <<'STUB'
#!/bin/bash
args=()
for a in "$@"; do [ "$a" = --now ] || args+=("$a"); done
case "${args[0]:-}" in
    start|stop|restart|try-restart|reload|reload-or-restart|daemon-reload|daemon-reexec|is-active|is-failed) exit 0 ;;
esac
[ -x /usr/bin/systemctl.liteaura-build ] || exit 0
exec /usr/bin/systemctl.liteaura-build "${args[@]}"
STUB
    chmod 0755 "$ROOTFS/usr/bin/nmcli" "$ROOTFS/usr/bin/systemctl"
}

build_stubs_off() {
    local tool
    for tool in nmcli systemctl; do
        rm -f "$ROOTFS/usr/bin/$tool"
        [ -e "$ROOTFS/usr/bin/$tool.liteaura-build" ] && mv "$ROOTFS/usr/bin/$tool.liteaura-build" "$ROOTFS/usr/bin/$tool"
    done
    return 0
}

stage_package() {
    log "installing liteaura from $APT_URL into the live rootfs"
    local alog="$BUILD/apt-install.log" resolv="$ROOTFS/etc/resolv.conf" saved_resolv=0

    # Leftovers of an image that carried the payload as plain files.
    rm -rf "$ROOTFS/usr/bin/shiny" "$ROOTFS/usr/bin/liteaura" \
        "$ROOTFS/usr/bin/shiny-auth" "$ROOTFS/usr/bin/shiny-server-mode" \
        "$ROOTFS/usr/libexec/shiny" "$ROOTFS/usr/lib/shiny/plugins" \
        "$ROOTFS/usr/share/shiny/web" "$ROOTFS/usr/share/shiny/iconsets" \
        "$ROOTFS/usr/share/shiny/backgrounds" \
        "$ROOTFS/opt/liteaura/repo" "$ROOTFS/etc/apt/preferences.d/90-liteaura.pref"

    # The repository, exactly as an installed system keeps it.
    install -d "$ROOTFS/etc/apt/sources.list.d" "$ROOTFS/usr/share/keyrings" \
        "$ROOTFS/var/lib/shiny" "$ROOTFS/var/log/shiny" "$ROOTFS/usr/share/fonts/truetype"
    install -m 0644 "$APT_KEYRING" "$ROOTFS/usr/share/keyrings/liteaura-archive.gpg"
    cat > "$ROOTFS/etc/apt/sources.list.d/liteaura.sources" <<EOF
Types: deb
URIs: $APT_URL/
Suites: liteaura
Components: main
Signed-By: /usr/share/keyrings/liteaura-archive.gpg
EOF
    # The T2 repository, kept on the installed system too so the T2 kernel
    # and userspace update with apt (the installer drops it on generic PCs).
    install -m 0644 "$T2_KEYRING" "$ROOTFS/usr/share/keyrings/t2-ubuntu-repo.gpg"
    cat > "$ROOTFS/etc/apt/sources.list.d/t2.list" <<EOF
deb [signed-by=/usr/share/keyrings/t2-ubuntu-repo.gpg] $T2_REPO_PAGES ./
deb [signed-by=/usr/share/keyrings/t2-ubuntu-repo.gpg] $T2_REPO_TRIXIE ./
EOF
    cat > "$ROOTFS/tmp/liteaura-build.list" <<EOF
deb $DEBIAN_MIRROR trixie main non-free-firmware
deb $DEBIAN_MIRROR trixie-updates main non-free-firmware
deb http://security.debian.org/debian-security trixie-security main non-free-firmware
EOF

    # Name resolution for apt while it runs in the image.
    if [ -e "$resolv" ] || [ -L "$resolv" ]; then
        mv "$resolv" "$resolv.liteaura-build"
        saved_resolv=1
    fi
    cp -L /etc/resolv.conf "$resolv"

    build_stubs_on

    : >"$alog"
    local ok=1
    # shellcheck disable=SC2086 # EXTRA_PACKAGES is a word list
    apt_in_root update >>"$alog" 2>&1 \
        && apt_in_root install -y --no-install-recommends liteaura liteaura-archive-keyring $EXTRA_PACKAGES $T2_PACKAGES >>"$alog" 2>&1 \
        || ok=0
    apt_in_root clean >>"$alog" 2>&1 || true
    build_stubs_off
    find "$ROOTFS/var/lib/apt/lists" -maxdepth 1 -type f -delete 2>/dev/null || true
    rm -f "$ROOTFS/tmp/liteaura-build.list" "$resolv"
    [ "$saved_resolv" = 1 ] && mv "$resolv.liteaura-build" "$resolv"
    if [ "$ok" != 1 ]; then
        tail -40 "$alog" >&2
        die "could not install liteaura from the repository"
    fi

    T2_KVER=$(find "$ROOTFS/lib/modules" -mindepth 1 -maxdepth 1 -name '*-t2-*' -printf '%f\n' | sort -V | tail -1)
    [ -n "$T2_KVER" ] && [ -f "$ROOTFS/boot/vmlinuz-$T2_KVER" ] \
        || die "the T2 kernel was not installed from the T2 repository"
    log "T2 kernel $T2_KVER installed from the T2 repository"
    # The APFS driver must exist for the live T2 kernel: it is how the Wi-Fi
    # firmware is read from macOS. Build it explicitly (apt ran under the
    # build host's kernel, so DKMS may have skipped the image's).
    in_root dkms autoinstall -k "$T2_KVER" >>"$alog" 2>&1 || true
    compgen -G "$ROOTFS/lib/modules/$T2_KVER/updates/dkms/apfs.ko*" >/dev/null \
        || die "the APFS driver was not built for $T2_KVER (see $alog)"
    # DKMS made a module-signing key while building; every installed system
    # must make its own, never share one from the image.
    rm -f "$ROOTFS/var/lib/dkms/mok.key" "$ROOTFS/var/lib/dkms/mok.pub"

    PKG_VERSION=$(in_root dpkg-query -W -f='${Version}' liteaura 2>/dev/null || true)
    [ -n "$PKG_VERSION" ] || die "liteaura is not installed in the image"
    log "liteaura $PKG_VERSION installed from the repository"

    if [ -d /usr/share/fonts/truetype/roboto ]; then
        cp -a /usr/share/fonts/truetype/roboto "$ROOTFS/usr/share/fonts/truetype/"
    fi
}

stage_boot_theme() {
    # The LiteAura splash in the T2 live initrd and on every installed system
    # (the installer's mkinitramfs reads this setting). The marker tells the
    # package's postinst the choice is made.
    if [ -f "$ROOTFS/usr/share/plymouth/themes/liteaura/liteaura.plymouth" ] \
        && [ -x "$ROOTFS/usr/sbin/plymouth-set-default-theme" ]; then
        in_root /usr/sbin/plymouth-set-default-theme liteaura || die "could not set the boot splash"
        install -d "$ROOTFS/var/lib/liteaura"
        : > "$ROOTFS/var/lib/liteaura/boot-splash"
        log "boot splash: liteaura"
    fi
}

verify_package() {
    local status
    status=$(in_root dpkg-query -W -f='${Status}' liteaura 2>/dev/null || true)
    [ "$status" = "install ok installed" ] \
        || die "liteaura is not installed in the image (status: ${status:-missing})"
}

# The speech engines, ready to run offline: faster-whisper with its tiny model
# (the model the app expects by default) and Supertonic 3. The voice
# helpers find them under /opt/liteaura/voice and link the models into each
# user's data; the installer drops them for tiers without speech, and
# Settings › Voice downloads them again. The models come from this machine
# (WHISPER_TINY_DIR, SUPERTONIC_MODEL_DIR) so the build fetches nothing
# twice; the packages are pip-installed inside the image, for its Python.
stage_voice() {
    local bundle="$ROOTFS/opt/liteaura/voice" vlog="$BUILD/voice-install.log"
    local tiny="${WHISPER_TINY_DIR:-$REPO/data/whisper-models/faster-whisper-tiny}"
    local tonic="${SUPERTONIC_MODEL_DIR:-$HOME/.cache/supertonic3}"
    [ -f "$tiny/model.bin" ] || die "faster-whisper tiny model not found in $tiny (set WHISPER_TINY_DIR)"
    [ -f "$tonic/onnx/vocoder.onnx" ] || die "Supertonic 3 model not found in $tonic (set SUPERTONIC_MODEL_DIR)"
    log "staging the speech engines (faster-whisper tiny, Supertonic 3)"
    rm -rf "$bundle"
    install -d "$bundle/models/whisper" "$bundle/models/supertonic3"
    cp -a "$tiny" "$bundle/models/whisper/faster-whisper-tiny"
    local part
    for part in config.json onnx voice_styles LICENSE README.md; do
        [ -e "$tonic/$part" ] && cp -a "$tonic/$part" "$bundle/models/supertonic3/"
    done

    local resolv="$ROOTFS/etc/resolv.conf" saved_resolv=0
    if [ -e "$resolv" ] || [ -L "$resolv" ]; then
        mv "$resolv" "$resolv.liteaura-build"
        saved_resolv=1
    fi
    cp -L /etc/resolv.conf "$resolv"
    : >"$vlog"
    local ok=1
    in_root /bin/sh -c '
        set -e
        v=/opt/liteaura/voice
        python3 -m venv "$v/whisper"
        "$v/whisper/bin/pip" install --no-cache-dir --quiet "faster-whisper>=1.2,<2" "fastapi>=0.110" "uvicorn>=0.27"
        python3 -m venv "$v/supertonic"
        "$v/supertonic/bin/pip" install --no-cache-dir --quiet "supertonic[serve]>=1.3.1"
        "$v/whisper/bin/python" -c "import faster_whisper, fastapi, uvicorn"
        "$v/supertonic/bin/python" -c "import supertonic, fastapi, uvicorn"
    ' >>"$vlog" 2>&1 || ok=0
    rm -f "$resolv"
    [ "$saved_resolv" = 1 ] && mv "$resolv.liteaura-build" "$resolv"
    if [ "$ok" != 1 ]; then
        tail -30 "$vlog" >&2
        die "could not install the speech engines in the image"
    fi
    log "speech engines staged: $(du -sh "$bundle" | cut -f1)"
}

stage_ollama() {
    log "staging Ollama runtime"
    if [ ! -x /usr/local/bin/ollama ]; then
        log "Ollama is not installed on the build host; skipping runtime"
        return
    fi
    install -Dm0755 /usr/local/bin/ollama "$ROOTFS/usr/local/bin/ollama"
    install -d "$ROOTFS/usr/local/lib/ollama" "$ROOTFS/var/lib/ollama/models"
    if [ -d /usr/local/lib/ollama ]; then
        local item name
        for item in /usr/local/lib/ollama/*; do
            name=$(basename "$item")
            case "$name" in
                cuda_v12|cuda_v13|rocm_v7_2) continue ;;
            esac
            cp -a "$item" "$ROOTFS/usr/local/lib/ollama/"
        done
    fi
    copy_missing_libs "$ROOTFS/usr/local/bin/ollama"
    local so
    for so in "$ROOTFS"/usr/local/lib/ollama/*.so* "$ROOTFS"/usr/local/lib/ollama/vulkan/*.so*; do
        [ -e "$so" ] && copy_missing_libs "$so"
    done
    log "Ollama runtime staged (CPU + Vulkan); models are downloaded on demand"
}

verify_audio_runtime() {
    log "verifying PipeWire/WirePlumber runtime dependencies"
    local missing
    missing=$(as_root /usr/sbin/chroot "$ROOTFS" /bin/sh -c '
        for f in /usr/bin/pipewire /usr/bin/pipewire-pulse /usr/bin/wireplumber \
            /usr/bin/wpctl /usr/bin/filter-chain \
            /usr/lib/x86_64-linux-gnu/wireplumber-0.5/*.so \
            /usr/lib/x86_64-linux-gnu/pipewire-0.3/*.so \
            /usr/lib/x86_64-linux-gnu/spa-0.2/*/*.so; do
            [ -e "$f" ] || continue
            /usr/bin/ldd "$f" 2>/dev/null
        done
    ' | grep 'not found' | sort -u || true)
    if [ -n "$missing" ]; then
        printf '%s\n' "$missing" >&2
        die "audio runtime has unresolved shared-library dependencies"
    fi
}

stage_t2() {
    log "staging T2 userspace setup"
    # Kernel, modules and T2 packages are installed with apt in stage_package.
    # No Wi-Fi/Bluetooth firmware is copied: it is Apple's, and each Mac
    # provides its own (t2-firmware.sh).

    install -d "$ROOTFS/usr/local/lib/shiny/t2/scripts"
    cp -a "$REPO"/scripts/install-t2-*.sh "$ROOTFS/usr/local/lib/shiny/t2/scripts/"
    cp -a "$REPO/scripts/install-touchpad-gestures.sh" "$ROOTFS/usr/local/lib/shiny/t2/scripts/"
    cp -a "$REPO/scripts/shiny-wait-drm.sh" "$ROOTFS/usr/local/lib/shiny/t2/scripts/"
    cp -a "$REPO/scripts/t2-audio" "$ROOTFS/usr/local/lib/shiny/t2/scripts/"
    cp -a "$REPO/scripts/touchbar" "$ROOTFS/usr/local/lib/shiny/t2/scripts/"
    # Dual-GPU MacBook Pros: the installer runs install-t2-igd.sh, which
    # needs its DKMS source and resume service next to it.
    cp -a "$REPO/scripts/t2-igd" "$ROOTFS/usr/local/lib/shiny/t2/scripts/"
    install -m 0755 "$REPO/scripts/t2-audio/shiny-t2-audio-watchdog" "$ROOTFS/usr/local/bin/shiny-t2-audio-watchdog"
    install -d "$ROOTFS/etc/systemd/user"
    install -m 0644 "$REPO/scripts/live/overlay/etc/systemd/user/shiny-t2-audio-watchdog.service" \
        "$ROOTFS/etc/systemd/user/shiny-t2-audio-watchdog.service"
    chmod 0755 "$ROOTFS/usr/local/lib/shiny/t2/scripts/"*.sh
    chmod 0755 "$ROOTFS/usr/local/lib/shiny/t2/scripts/touchbar/"*.sh 2>/dev/null || true

    # Match the working T2 host initrd: only the BCE bridge/controller is
    # required before the rootfs is mounted. Audio, Touch Bar, SPI and the GPU
    # mux autoload from the rootfs once udev is up; forcing them into the
    # initrd made T2 boots depend on unrelated hardware probes.
    install -d "$ROOTFS/etc/initramfs-tools"
    cat >> "$ROOTFS/etc/initramfs-tools/modules" <<'EOF'
t2bce_dma
t2bce_core
t2bce_vhci
EOF
}

stage_overlay() {
    log "staging live session and installer helper"
    cp -a "$REPO/scripts/live/overlay/." "$ROOTFS/"
    chmod 0755 "$ROOTFS/usr/local/bin/liteaura-live-session" \
        "$ROOTFS/usr/local/bin/liteaura-collect-logs" \
        "$ROOTFS/usr/local/lib/shiny/t2-live-setup.sh" \
        "$ROOTFS/usr/local/lib/shiny/t2-firmware.sh" \
        "$ROOTFS/usr/local/lib/shiny/seed-live-account.sh"
    install -d "$ROOTFS/etc/systemd/system/multi-user.target.wants"
    ln -sf /etc/systemd/system/shiny-installer-helper.service \
        "$ROOTFS/etc/systemd/system/multi-user.target.wants/shiny-installer-helper.service"
    ln -sf /etc/systemd/system/shiny-t2-live-setup.service \
        "$ROOTFS/etc/systemd/system/multi-user.target.wants/shiny-t2-live-setup.service"
    ln -sf /etc/systemd/system/liteaura-t2-firmware.service \
        "$ROOTFS/etc/systemd/system/multi-user.target.wants/liteaura-t2-firmware.service"
    ln -sf /etc/systemd/system/liteaura-t2-ncm.service \
        "$ROOTFS/etc/systemd/system/multi-user.target.wants/liteaura-t2-ncm.service"
    ln -sf /etc/systemd/system/liteaura-collect-logs.service \
        "$ROOTFS/etc/systemd/system/multi-user.target.wants/liteaura-collect-logs.service"
    ln -sf /etc/systemd/system/shiny-live-seed.service \
        "$ROOTFS/etc/systemd/system/multi-user.target.wants/shiny-live-seed.service"
    # liteaura-live-session starts Ollama as the live user with a valid HOME.
    # The system unit has no HOME and would restart forever in the live image.
    rm -f "$ROOTFS/etc/systemd/system/multi-user.target.wants/ollama.service" \
        "$ROOTFS/etc/systemd/system/graphical.target.wants/ollama.service"

    # PulseAudio is the default for generic PCs; the T2 session switches to
    # PipeWire/WirePlumber itself, because that is the stack the T2 DSP needs.
    local user_units="$ROOTFS/etc/systemd/user"
    install -d "$user_units/default.target.wants" "$user_units/sockets.target.wants"
    ln -sf /usr/lib/systemd/user/pulseaudio.service "$user_units/default.target.wants/pulseaudio.service"
    ln -sf /usr/lib/systemd/user/pulseaudio.socket "$user_units/sockets.target.wants/pulseaudio.socket"

    # T2 DSP: the host setup uses WirePlumber's software DSP, the measured 16_1
    # FIR graphs and the LV2 plugins. The raw UCM card alone can still present
    # as Dummy Output in the live session, so transpose the working host files.
    local wp_dir="$ROOTFS/etc/xdg/wireplumber/wireplumber.conf.d"
    local t2_assets="$ROOTFS/usr/share/t2linux-audio/16_1"
    install -d "$wp_dir" "$t2_assets" "$ROOTFS/etc/udev/rules.d" "$ROOTFS/usr/lib/lv2"
    cp -a "$REPO/scripts/t2-audio/wireplumber.conf" "$wp_dir/50-t2-audio.conf"
    cp -a "$REPO/scripts/t2-audio/16_1/." "$t2_assets/"
    # The host's WirePlumber picks the T2 HiFi profile/route through this state;
    # without it a fresh live user can bind the card without a usable sink.
    install -d "$ROOTFS/usr/share/shiny/t2-wireplumber-state"
    for state in default-nodes default-routes default-profile; do
        [ -f "$HOME/.local/state/wireplumber/$state" ] && \
            cp -a "$HOME/.local/state/wireplumber/$state" \
                "$ROOTFS/usr/share/shiny/t2-wireplumber-state/"
    done
    sed 's/@MODEL_DIR@/16_1/g' "$REPO/scripts/t2-audio/99-t2-audio-rename.rules" \
        > "$ROOTFS/etc/udev/rules.d/99-t2-audio-rename.rules"
    chmod 0644 "$ROOTFS/etc/udev/rules.d/99-t2-audio-rename.rules"
    local lv2
    for lv2 in bankstown.lv2 lsp-plugins.lv2 triforce.lv2; do
        if [ -d "/usr/lib/lv2/$lv2" ]; then
            cp -a "/usr/lib/lv2/$lv2" "$ROOTFS/usr/lib/lv2/"
        fi
    done
    local so
    for so in "$ROOTFS"/usr/lib/lv2/*/*.so; do
        [ -e "$so" ] && copy_missing_libs "$so"
    done

    # The live session is the LiteAura kiosk: no other X session is offered.
    rm -f "$ROOTFS/etc/xdg/autostart/liteaura-live.desktop"
    find "$ROOTFS/usr/share/xsessions" -maxdepth 1 -type f ! -name liteaura.desktop -delete 2>/dev/null || true

    # The live image must not expose the stock Calamares/d-i installer.
    find "$ROOTFS/usr" "$ROOTFS/etc" "$ROOTFS/var" -iname '*calamares*' \
        -exec rm -rf {} + 2>/dev/null || true
    rm -rf "$ROOTFS/home/eev" "$ROOTFS/tmp/livetest"
    rm -f "$ROOTFS/data/shiny.log"

    local live_user
    live_user=$(awk -F: '$3 == 1000 {print $1; exit}' "$ROOTFS/etc/passwd")
    [ -n "$live_user" ] || live_user=user
    if ! grep -q '^shiny:' "$ROOTFS/etc/group"; then
        printf 'shiny:x:990:\n' >> "$ROOTFS/etc/group"
    fi
    add_group_member shiny "$live_user"
    add_group_member video "$live_user"
    add_group_member audio "$live_user"
    add_group_member bluetooth "$live_user"
    # Add and remove printers (CUPS' lpadmin policy), use USB scanners (SANE).
    add_group_member lpadmin "$live_user"
    add_group_member scanner "$live_user"
    # Accounts made later with adduser get the same groups (not sudo: making
    # an administrator is a choice). The installer's useradd adds its own.
    local adduser_conf="$ROOTFS/etc/adduser.conf"
    if [ -f "$adduser_conf" ]; then
        sed -i -E \
            -e 's/^#?[[:space:]]*ADD_EXTRA_GROUPS=.*/ADD_EXTRA_GROUPS=1/' \
            -e 's/^#?[[:space:]]*EXTRA_GROUPS=.*/EXTRA_GROUPS="users audio video bluetooth shiny lpadmin scanner"/' \
            "$adduser_conf"
    fi
    log "live account: $live_user"
}

add_group_member() {
    local group=$1 user=$2 file="$ROOTFS/etc/group"
    awk -F: -v g="$group" -v u="$user" 'BEGIN { OFS=":" }
        $1 == g {
            found = 0
            n = split($4, a, ",")
            for (i = 1; i <= n; i++) if (a[i] == u) found = 1
            if (!found) {
                if ($4 == "") $4 = u
                else $4 = $4 "," u
            }
        }
        { print }
    ' "$file" > "$file.tmp"
    mv "$file.tmp" "$file"
}

# The generic kernel is Debian's linux-image-amd64, the other one the T2
# kernel; each live initrd is made in the image, with the live-boot hooks.
GENERIC_KVER=

build_live_initrd() {
    local kver=$1 name=$2
    rm -f "$ROOTFS/tmp/$name"
    as_root chroot "$ROOTFS" /usr/sbin/mkinitramfs -o "/tmp/$name" "$kver" \
        >"$BUILD/mkinitramfs-$name.log" 2>&1 || {
            tail -40 "$BUILD/mkinitramfs-$name.log" >&2
            die "could not build the live initrd for $kver"
        }
    [ -s "$ROOTFS/tmp/$name" ] || die "initrd for $kver was not created"
    cp "$ROOTFS/tmp/$name" "$BUILD/$name"
    rm -f "$ROOTFS/tmp/$name"
}

build_initrds() {
    log "building the live-boot initrds"
    [ -x "$ROOTFS/usr/sbin/mkinitramfs" ] || die "mkinitramfs absent from the live rootfs"
    GENERIC_KVER=$(find "$ROOTFS/lib/modules" -mindepth 1 -maxdepth 1 ! -name '*-t2-*' -printf '%f\n' | sort -V | tail -1)
    [ -n "$GENERIC_KVER" ] && [ -f "$ROOTFS/boot/vmlinuz-$GENERIC_KVER" ] || die "the generic kernel is missing"
    build_live_initrd "$GENERIC_KVER" initrd-generic.img
    build_live_initrd "$T2_KVER" initrd-t2.img
}

assemble_boot() {
    log "assembling live boot tree"
    rm -rf "$ISO_STAGE"
    install -d "$ISO_STAGE/live" "$ISO_STAGE/boot/grub" "$ISO_STAGE/.disk"
    install -m 0644 "$ROOTFS/boot/vmlinuz-$GENERIC_KVER" "$ISO_STAGE/live/vmlinuz"
    install -m 0644 "$BUILD/initrd-generic.img" "$ISO_STAGE/live/initrd.img"
    install -m 0644 "$BUILD/initrd-t2.img" "$ISO_STAGE/live/initrd-t2.img"
    install -m 0644 "$ROOTFS/boot/vmlinuz-$T2_KVER" "$ISO_STAGE/live/vmlinuz-t2"
    install -m 0644 "$REPO/scripts/live/grub.cfg" "$ISO_STAGE/boot/grub/grub.cfg"
    # The boot menu's theme, as installed systems show it.
    install -d "$ISO_STAGE/boot/grub/themes"
    cp -r "$REPO/packaging/boot/grub-theme/liteaura" "$ISO_STAGE/boot/grub/themes/"
    sed "s|@VERSION@|VERSION ${PKG_VERSION%%[-+~]*} · LIVE|" "$REPO/packaging/boot/grub-theme/liteaura/theme.txt.in" \
        > "$ISO_STAGE/boot/grub/themes/liteaura/theme.txt"
    rm -f "$ISO_STAGE/boot/grub/themes/liteaura/theme.txt.in"
    echo "LiteAura ${PKG_VERSION%%[-+~]*} live amd64 ($(date -u +%Y%m%d))" > "$ISO_STAGE/.disk/info"

    log "building squashfs (owners and modes as the packages set them)"
    as_root mksquashfs "$ROOTFS" "$ISO_STAGE/live/filesystem.squashfs" \
        -comp zstd -noappend -no-xattrs -no-progress >/dev/null
}

build_iso() {
    log "building UEFI ISO with GRUB"
    local grubdir=/usr/lib/grub/x86_64-efi
    [ -d "$grubdir" ] || grubdir="$TOOLS/usr/lib/grub/x86_64-efi"
    [ -f "$grubdir/modinfo.sh" ] || die "GRUB x86_64-efi modules not found"
    rm -f "$OUT"
    grub-mkrescue --directory="$grubdir" -o "$OUT" "$ISO_STAGE" \
        --compress=xz >"$BUILD/grub-mkrescue.log" 2>&1 || {
            tail -40 "$BUILD/grub-mkrescue.log" >&2
            die "grub-mkrescue failed"
        }
    sha256sum "$OUT" > "$OUT.sha256"
    cat > "$OUTDIR/$ISO_NAME.build-manifest.json" <<EOF
{
  "iso": "$ISO_NAME",
  "base": "Debian 13 (trixie) minbase via mmdebstrap",
  "generic_kernel": "$GENERIC_KVER",
  "t2_kernel": "$T2_KVER",
  "package": "liteaura $PKG_VERSION amd64",
  "apt_repo": "$APT_URL",
  "built_at": "$(date -u +%Y-%m-%dT%H:%M:%SZ)",
  "t2_repo": "$T2_REPO_TRIXIE",
  "note": "rootless UEFI build from a minimal Debian; liteaura and the T2 kernel installed with apt from their repositories; no Apple firmware included; real install engine enabled"
}
EOF
    log "done"
    ls -lh "$OUT" "$OUT.sha256"
    cat "$OUT.sha256"
}

install_tools
create_base
stage_package
seed_live_account
stage_voice
stage_ollama
stage_t2
stage_overlay
verify_audio_runtime
verify_package
stage_boot_theme
build_initrds
assemble_boot
build_iso
