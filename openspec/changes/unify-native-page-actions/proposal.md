## Why

Recognition settings and first phrase attach click handlers after styling disabled controls. Clicking an already selected option can silently clear a saved or failure message. They also share helpers through one page implementation.

## What Changes

- Build recognition buttons through the common enabled-state handler, retaining keyboard focus, localization and automation selectors.
- Separate recognition model choices and shared UI from either page. Keep configuration field access on the draft.

## Capabilities

### New Capabilities

- `native-recognition-actions` covers enabled and disabled controls in first phrase and recognition settings.

### Modified Capabilities

None.

## Impact

Native GPUI pages and helpers. Existing daemon and web contracts remain unchanged.
