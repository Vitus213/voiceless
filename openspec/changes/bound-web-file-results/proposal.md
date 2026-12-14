## Why

Opening file results currently builds a row for every segment. Progress on a different job downloads this entire transcript again and replaces it. Late reads can repaint an outdated result.

## What Changes

- Read only requested segments from the queue, retaining the full response by default.
- Present 24 segments at a time in the web console with direct range selection, a full transcript option and a close control.
- Preserve the reading position on progress updates. Ignore late responses and remove stale details when a job goes away.

## Capabilities

### New Capabilities

- `web-file-results` defines bounded reading and stable selection for long file jobs.

### Modified Capabilities

None.

## Impact

Job queue reads, loopback API, web file page and translations. The journal and export formats stay unchanged.
