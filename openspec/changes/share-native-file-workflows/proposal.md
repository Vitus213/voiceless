## Why

Native pages implement the same file dialog, background work and completion sequence. Vocabulary depends on the modes page for local files, and meeting review imports its export type from the job list.

## What Changes

Move single-file import and prepared exports into a shared native UI layer. Keep streaming, cancellation and stale-result checks intact.

## Capabilities

### New Capabilities

- `native-file-workflows` defines completion and cancellation for native file operations.

### Modified Capabilities

None.

## Impact

GPUI settings, vocabulary, history, jobs, review, diagnostics and the file helpers. No new server endpoints.
