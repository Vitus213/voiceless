## Why

The desktop downloads three full transcripts per history row even though only two lines are visible. Long records increase memory use before the user selects one.

## What Changes

- Project a bounded final text excerpt for native browsing and export selection.
- Fetch the complete record and revisions together on demand. Leave full listings, filters and exports available.

## Capabilities

### New Capabilities

- `history-list-preview` covers bounded text and full detail retrieval.

### Modified Capabilities

None.

## Impact

SQLite history reads, console API, desktop History and its user guide. No schema or data changes.
