#!/usr/bin/env bash
# Runs the app on a virtual X display with the software Vulkan driver (lavapipe)
# and saves a screenshot of the display, so the UI can be checked without a desktop.
#
# Usage: scripts/screenshot.sh OUT.png SECONDS [APP ARGS...]
# The app defaults to target/debug/imutlet; set APP to run another binary.
# Set SCREENSHOT_KEYS to a list of xdotool key names to type before the capture.
set -euo pipefail

if [[ "${1:-}" == "--inside-xvfb" ]]; then
    shift
    out=$1
    seconds=$2
    shift 2
    "$APP" "$@" &
    app=$!
    sleep "$seconds"
    if [[ -n "${SCREENSHOT_KEYS:-}" ]]; then
        # shellcheck disable=SC2086
        # Without a window manager, X gives the keyboard to the window under the pointer.
        xdotool mousemove 640 400
        xdotool key --delay 50 $SCREENSHOT_KEYS
        sleep 1
    fi
    import -window root "$out"
    kill "$app" 2>/dev/null || true
    wait "$app" 2>/dev/null || true
    exit 0
fi

if [[ $# -lt 2 ]]; then
    echo "usage: $0 OUT.png SECONDS [APP ARGS...]" >&2
    exit 2
fi

root=$(cd "$(dirname "$0")/.." && pwd)
export APP=${APP:-$root/target/debug/imutlet}
export VK_DRIVER_FILES=${VK_DRIVER_FILES:-/usr/share/vulkan/icd.d/lvp_icd.json}
unset WAYLAND_DISPLAY
exec xvfb-run -a -s "-screen 0 1280x800x24" bash "$0" --inside-xvfb "$@"
