# Proposal

## Why

The desktop checks inboxes every 45 ms while a window is open and every 60 ms for tray and D-Bus activity. This delays new messages and wakes the application when no data has changed. The native event feed reconstructs strings already split by the HTTP reader.

## What Changes

- Wake the desktop when a producer enqueues work, when a user requests a statistics refresh, or when a discovery or meter timer is due.
- Process each complete event line directly and reuse storage across messages.
- Retain reconnect, window close, fallback and tray behavior.

## Capabilities

### New Capabilities

- `native-event-reception` — responsive idle desktop, reliable message delivery and resource release.

### Modified Capabilities

None.

## Impact

Native UI event, data, tray and app layers. The wire format and daemon stay unchanged.
