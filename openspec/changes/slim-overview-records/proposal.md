## Why

The two overviews request complete history rows just to display and copy final text. Each refresh reads and serializes the original and processed versions and checks the filesystem for audio.

## What Changes

Add an optional recent-record view to the history list. Keep final text complete for instant copying and desktop panel summaries. Preserve full and preview responses.

## Capabilities

### New Capabilities

- `recent-dictations` provides final text and metadata to overview clients.

### Modified Capabilities

None.

## Impact

SQLite history reads, the console records endpoint, web and native overviews, desktop panel summaries. No schema or installation changes.
