# Proposal: Voiceless Top-Bar Attached Panel & Tooltip Polish

## Motivation
The Noctalia top-bar `voiceless` widget currently opens the full GPUI window directly on left-click and displays a dense multi-line text tooltip that wraps mid-word (`累\n计`) and renders awkward ASCII block bars. Users want an experience matching `tail-panel`:
1. Clean, non-wrapping hover tooltip with concise daily stats and 7-day sparkline.
2. Left-click opens a compact Noctalia attached popup panel (`vitus/desktop:voiceless-panel`) with:
   - Header (`Voiceless · YYYY-MM-DD`, refresh button, `详情` button to open the full native GPUI window).
   - Hero summary card with a crisp 2x HiDPI donut chart PNG (engine distribution) + today's char count, sessions, duration, streak, and total chars.
   - Daemon status pill row.
   - Native scrollable (`ui.scroll`) list of engine share rows and recent dictations below.

## Scope
- `voiceless-ui`: add fast CLI sub-modes `--summary-json` (JSON snapshot for bar/panel, replacing slow Python SQLite spawning) and `--donut <PATH> [--size N]` (2x HiDPI anti-aliased RGBA PNG donut chart).
- Noctalia plugin (`~/nix-config/home/linux/gui/base/noctalia/plugins/desktop/`):
  - Add `voiceless-panel.luau` with `ui.scroll` for the bottom list.
  - Register `voiceless-panel` in `plugin.toml`.
  - Polish `voiceless.luau` hover tooltip (zero mid-word wrap, clean layout) and bind left-click to `noctalia.togglePanel("vitus/desktop:voiceless-panel")` and middle-click to open full GPUI window.
