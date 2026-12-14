## Why

A desktop window with a console snapshot also decodes the same transcript, levels and status on D-Bus. The extra subscription sends work to the UI thread and competes with the active stream.

## What Changes

- Suspend the fallback event subscription once a window accepts a console snapshot. Resume when disconnected or returning to tray-only operation.
- Display warnings and errors from the active stream, respecting runtime and session identity.
- Decode fallback signals into the desktop event type directly.

## Capabilities

### New Capabilities

- `desktop-event-source` defines desktop event ownership across connection transitions.

### Modified Capabilities

None.

## Impact

Native window and tray only. Control calls and daemon event formats are unchanged.
