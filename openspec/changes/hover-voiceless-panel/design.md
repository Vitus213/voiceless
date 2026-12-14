## Context

The top bar and panel run in separate Noctalia Luau environments. Only the innermost interactive target receives hover.

## Goals / Non-Goals

One hover for interactive stats, one click for the native app. Keep existing recording and playback behavior.

## Decisions

Use the widget interval for a short dwell and shared plugin state for pointer transitions. Allow a grace period between surfaces. Keep ticks disabled when idle except existing refreshes. Use a common launcher to focus an existing Niri window or open the native overview. Keep existing panel shortcuts and distinguish explicit opens.

## Risks / Trade-offs

A panel can intercept the next click or close over controls. Test both click timings and pointer traversal in an isolated Wayland session.
