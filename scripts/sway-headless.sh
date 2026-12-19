#!/bin/bash
# A private headless sway for tests: the Wayland counterpart of Xvfb. Never
# touches the live session (its own runtime dir, no input devices, no GPU
# output).
#
#   eval "$(scripts/sway-headless.sh start [WIDTHxHEIGHT])"   # exports below
#   ... run the shell, a plugin, Playwright (Chromium with --ozone-platform=wayland)
#   scripts/sway-headless.sh stop "$SWAY_TEST_DIR"
#
# `start` prints shell exports: XDG_RUNTIME_DIR (the private dir),
# WAYLAND_DISPLAY (an absolute path, so a test that moves XDG_RUNTIME_DIR
# elsewhere still finds it), SWAYSOCK and SWAY_TEST_DIR. The config is the
# session's (scripts/liteaura-compositor.sh: liteaura full screen, scale 1)
# plus a solid background and the headless output size.
set -eu

cmd=${1:-}
case "$cmd" in
start)
    size=${2:-1920x1080}
    dir=$(mktemp -d /tmp/sway-test.XXXXXX)
    chmod 700 "$dir"
    cat > "$dir/sway.conf" <<CONF
xwayland disable
default_border none
default_floating_border none
focus_follows_mouse no
for_window [app_id="^liteaura\$"] fullscreen enable
output * scale 1 mode $size bg #202830 solid_color
CONF
    XDG_RUNTIME_DIR=$dir WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 \
        setsid sway -c "$dir/sway.conf" >"$dir/sway.log" 2>&1 </dev/null &
    echo $! > "$dir/sway.pid"
    for _ in $(seq 1 50); do
        sock=$(ls "$dir"/sway-ipc.*.sock 2>/dev/null | head -1 || true)
        [ -n "$sock" ] && [ -S "$dir/wayland-1" ] && break
        sleep 0.1
    done
    [ -S "$dir/wayland-1" ] || { echo "sway did not start: $dir/sway.log" >&2; exit 1; }
    printf 'export XDG_RUNTIME_DIR=%q WAYLAND_DISPLAY=%q SWAYSOCK=%q SWAY_TEST_DIR=%q\n' \
        "$dir" "$dir/wayland-1" "$sock" "$dir"
    ;;
stop)
    dir=${2:?usage: sway-headless.sh stop DIR}
    case "$dir" in /tmp/sway-test.*) ;; *) echo "not a test dir: $dir" >&2; exit 1 ;; esac
    if [ -f "$dir/sway.pid" ]; then
        kill "$(cat "$dir/sway.pid")" 2>/dev/null || true
        sleep 0.3
    fi
    rm -rf "$dir"
    ;;
*)
    echo "usage: $0 start [WIDTHxHEIGHT] | stop DIR" >&2
    exit 2
    ;;
esac
