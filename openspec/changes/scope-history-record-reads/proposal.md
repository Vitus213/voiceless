## Why

A recording request currently decodes all text versions, so damaged text can break access to an intact recording. A correction also reads provenance before opening the transaction that checks the expected result.

## What Changes

- Read only the audio path for playback, waveform generation and re-recognition.
- Prepare corrections from the same record checked for conflicts. Reduce redundant reads, copies and JSON conversion in version changes.

## Capabilities

### New Capabilities

- `history-record-access` separates recording access from text decoding and keeps correction metadata consistent.

### Modified Capabilities

None.

## Impact

History storage, console handlers and contracts. Existing URLs, schema and UI interactions remain unchanged.
