## Why
Manual screenshots are hard to reproduce and can hide stale output or broken interaction.

## What Changes
- Add a single acceptance command for native GPUI, Chromium, Tauri and Eww.
- Capture isolated real surfaces and report failures together with fresh images.

## Capabilities
### New Capabilities
- `visual-check` provides unattended visual acceptance.
### Modified Capabilities
None.

## Impact
Development scripts, Justfile, ignored output and documentation. Runtime dependencies remain unchanged.
