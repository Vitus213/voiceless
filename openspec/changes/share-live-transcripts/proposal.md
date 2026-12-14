## Why

The native event stream and D-Bus interpret the same transcript differently when only authoritative text is available. The runtime retains redundant strings and the window rebuilds them on phase changes.

## What Changes

- Normalize each incoming transcript once. Give Live, the dictation bar and First phrase the same confirmed and partial text.
- Preserve editable practice results and discard cancelled or disconnected text.

## Capabilities

### New Capabilities

- `native-transcript-display` covers consistent text on both event transports.

### Modified Capabilities

None.

## Impact

Native runtime and views. No change to the daemon, recording or text delivery.
