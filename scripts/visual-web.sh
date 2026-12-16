#!/usr/bin/env bash
suite='Web · Chromium'
source scripts/visual-console.sh
browser=${PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH:-$(command -v chromium || command -v google-chrome || true)}
[[ -x $browser ]] || { echo 'Set PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH to a Chromium executable' >&2; exit 1; }
export PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH=$browser GLASS_SCREENSHOTS=$out
export PLAYWRIGHT_JSON_OUTPUT_FILE="$out/tests.json"
nix shell --inputs-from . nixpkgs#imagemagick -c nix develop -c "${isolated[@]}" bash -eu -c '
    frontend/node_modules/.bin/playwright test --config=frontend/playwright.config.ts layout.spec.ts \
        --forbid-only --workers=1 --trace=retain-on-failure --output="$1/playwright" --reporter=list,json
    python3 scripts/visual_console.py web "$1"
' _ "$out"
