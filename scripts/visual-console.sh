# Shared build and isolation for the two console renderers. Source from the repo root.
set -euo pipefail
out=${1:?expected a new absolute output directory}
[[ $out == /* && ! -L $out && -d $out && -z $(ls -A -- "$out") ]] || { echo "Expected an empty directory: $out" >&2; exit 1; }
printf '# %s\n\n' "$suite" > "$out/report.md"
work=$(mktemp -d)
cleanup() {
    local status=$?
    if ((status)); then
        printf '\n**FAIL** (exit %d). See the suite log for the failing command and diagnostics.\n' "$status" >> "$out/report.md"
    fi
    rm -rf -- "$work"
}
trap cleanup EXIT
unset VOICELESS_CONSOLE_DIST CARGO_TARGET_DIR
just console
nix develop -c sh -c 'exec cargo build --config "$VOICELESS_CARGO_CONFIG" --manifest-path rust/Cargo.toml --locked --bin voiceless'
# Apply after Nix has resolved its dependencies, before launching any application.
isolated=(env -u DISPLAY -u WAYLAND_DISPLAY -u DBUS_SESSION_BUS_ADDRESS -u XAUTHORITY
    -u VOICELESS_E2E_MODEL_STORE -u VOICELESS_BIN -u PIPEWIRE_REMOTE
    HOME="$work" XDG_RUNTIME_DIR="$work" XDG_DATA_HOME="$work/data" XDG_CONFIG_HOME="$work/config"
    XDG_STATE_HOME="$work/state" XDG_CACHE_HOME="$work/cache" PULSE_SERVER="unix:$work/pulse"
    ALSA_CONFIG_PATH=/dev/null PIPEWIRE_RUNTIME_DIR="$work" OMP_NUM_THREADS=1
    dbus-run-session --config-file=frontend/e2e/fixtures/session.conf --)
