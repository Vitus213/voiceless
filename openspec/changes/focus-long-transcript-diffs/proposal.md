## Why

One correction in a long transcript can mark the entire recording as deleted and reinserted. The comparison also expands both full texts into arrays before deciding whether to skip detailed alignment.

## What Changes

- Keep shared context readable and mark only the changed middle on long inputs.
- Preserve complete text and existing short-input alignment in history, vocabulary previews and diagnostics.

## Capabilities

### New Capabilities

- `long-text-comparison` covers long, nearly identical and unrelated transcripts in the web console.

### Modified Capabilities

None.

## Impact

Shared browser comparison and Playwright coverage. No new dependencies or server changes.
