## Why

Opening File transcription, Meeting capture and Meeting review starts three independent background loops that survive tab switches. Hidden pages keep waking and can request data long after the user left.

## What Changes

- Keep periodic refresh active only for the selected media page. Refresh on return without losing drafts or restarting a job.
- Initialize meeting capture with the current runtime identity before its first request.

## Capabilities

### New Capabilities

- `native-media-refresh` covers the lifetime of periodic refresh in desktop media views.

### Modified Capabilities

None.

## Impact

Desktop tab navigation and media pages. No changes to the queue, meeting recorder or server APIs.
