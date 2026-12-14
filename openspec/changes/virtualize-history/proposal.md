## Why

The native history and export picker build every loaded record on each draw. Loading older pages makes interaction increasingly expensive and returning from a detail can lose the reading position.

## What Changes

- Render the visible part of the history and export lists with a small margin.
- Retain the reading position across details and page appends. Start fresh searches at the first match.
- Preserve full transcripts, selection by ID, and existing cursor APIs.

## Capabilities

### New Capabilities

- `native-history-navigation` governs bounded rendering and stable navigation across records and export selection.

### Modified Capabilities

None.

## Impact

The GPUI client and its tests. No server, file or wire format change.
