#!/usr/bin/env bash
suite='Tauri · WebKitGTK'
source scripts/visual-console.sh
nix develop .#desktop -c sh -c 'exec cargo build --config "$VOICELESS_CARGO_CONFIG" --manifest-path desktop/Cargo.toml --locked'
nix shell --inputs-from . nixpkgs#xvfb-run nixpkgs#xdotool nixpkgs#xprop nixpkgs#imagemagick \
    -c nix develop .#desktop -c "${isolated[@]}" env GDK_BACKEND=x11 GDK_SCALE=1 GDK_DPI_SCALE=1 \
    LANGUAGE=zh_CN LC_ALL=zh_CN.UTF-8 GTK_THEME=Adwaita:dark \
    xvfb-run -a -s '-nolisten tcp -dpi 96 -screen 0 1600x1000x24' python3 scripts/visual_console.py tauri "$out"
