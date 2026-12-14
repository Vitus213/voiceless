# Proposal

## Why

A selected recording can currently occupy its full size twice in application memory during a desktop history export. This competes with the resident recognizer.

## What Changes

- Write large HTTP exports to an automatically cleaned up file and serve bounded chunks. Preserve the library's in-memory API.
- Reuse the native file download path for POST exports. Keep the original save dialog, cancellation and error behavior.

## Capabilities

### New Capabilities

- `history-downloads` covers history documents and ZIP delivery under bounded application memory.

### Modified Capabilities

None.

## Impact

History storage, HTTP response handling, desktop downloads and file saving. Large downloads need temporary storage. No new dependencies or HTTP formats.
