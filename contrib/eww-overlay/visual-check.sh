#!/usr/bin/env bash
# Run from the project root. Only the private headless Sway session launches grim.
set -euo pipefail
out=${1:-}
if [[ $out != /* || ! -d $out || -n $(ls -A -- "$out") ]]; then
    echo 'Eww needs an empty absolute output directory' >&2
    exit 2
fi
src=$(cd "$(dirname "$0")" && pwd)
root=$(mktemp -d /tmp/vl-eww.XXXXXXXX)
trap 'rm -rf -- "$root"' EXIT
config=$root/.config/eww-voiceless
mkdir -p "$config" "$root/.config/voiceless-ui" "$root/run"
chmod 700 "$root/run"
cp "$src"/{eww.yuck,eww.scss,voiceless-overlay-listen.sh,voiceless-overlay.py,voiceless-overlay.conf} "$config/"
mkfifo "$root/run/voiceless-overlay.fifo"
# Forward only the synthetic JSON stream sent to the watcher's stdin.
cat > "$root/watch" <<'EOF'
#!/bin/sh
[ "$*" = 'ctl watch' ] && exec cat
EOF
chmod +x "$root/watch"
cat > "$root/sway.conf" <<'EOF'
output * mode 1220x800
exec python3 "$CHECK_SCRIPT"
EOF
printf '# Eww FAIL\n\nStartup or capture interrupted. See [log](eww.log).\n' > "$out/report.md"
unset DISPLAY WAYLAND_DISPLAY WAYLAND_SOCKET SWAYSOCK NIRI_SOCKET DBUS_SESSION_BUS_ADDRESS
nix shell --inputs-from . nixpkgs#{sway-unwrapped,grim,eww,imagemagick,dbus,python3} \
    -c timeout -k 5 60 env HOME="$root" XDG_RUNTIME_DIR="$root/run" XDG_CONFIG_HOME="$root/.config" \
    XDG_CACHE_HOME="$root/cache" XDG_DATA_HOME="$root/data" XDG_STATE_HOME="$root/state" \
    WLR_BACKENDS=headless WLR_HEADLESS_OUTPUTS=1 WLR_RENDERER=pixman GDK_BACKEND=wayland \
    GIO_USE_VFS=local XDG_SESSION_TYPE=wayland EWW_BIN=eww EWW_CONFIG="$config" VOICELESS_BIN="$root/watch" \
    CHECK_SCRIPT="$src/visual_check.py" CHECK_OUTPUT="$out" \
    dbus-run-session --config-file=frontend/e2e/fixtures/session.conf -- sway -c "$root/sway.conf" > "$out/eww.log" 2>&1 || {
        tail -30 "$out/eww.log" >&2
        exit 1
    }
cat "$out/report.md"
test -f "$root/passed"
