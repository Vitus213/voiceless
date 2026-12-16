#!/usr/bin/env bash
set -euo pipefail
out=${1:?expected a new absolute output directory}
[[ $out == /* && ! -L $out && -d $out && -z $(ls -A -- "$out") ]] || { echo 'GPUI needs an empty directory' >&2; exit 1; }
just ui-build
nix develop .#ui -c nix shell --inputs-from . nixpkgs#xvfb-run nixpkgs#xdotool nixpkgs#imagemagick nixpkgs#dbus nixpkgs#python3 -c \
    xvfb-run -a -s '-screen 0 1440x960x24 -dpi 96 -nolisten tcp' \
    dbus-run-session --config-file=frontend/e2e/fixtures/session.conf -- env VOICELESS_VISUAL_XVFB=1 python3 -B scripts/visual_gpui.py "$out"
