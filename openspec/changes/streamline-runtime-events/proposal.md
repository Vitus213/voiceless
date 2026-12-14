# Proposal

## Why

An idle daemon wakes every 20 ms to check for work. A second task deserializes the daemon's own public event stream to infer session metrics and can miss a completion if the channel fills. Native pages also build intermediate JSON trees for typed responses.

## What Changes

- Wait for the active session or pending configuration load to finish while continuing to accept control commands.
- Compute timing and text counts at the session boundary. Publish the final status and metrics in sequence, independent of event subscribers.
- Decode typed native console responses directly and keep dynamic payloads for the settings editor and structured errors.

## Capabilities

### New Capabilities

- `runtime-event-delivery` — timely session completion and consistent metrics across status, event subscribers and desktop readers.

### Modified Capabilities

None.

## Impact

Rust gateway, configuration queue, daemon event sink, GPUI HTTP client and consumers. Keep model preloading and the existing configuration, history and event formats.
