## Why

The browser loads 100 original, processed and final transcripts into its history list. It keeps every expanded transcript and revision comparison after the row is closed.

## What Changes

- Request compact history summaries with mode, provider and app chips.
- Load full current text and versions on expansion. Keep playback independent, expose retry and discard collapsed detail content.

## Capabilities

### New Capabilities

- `web-history-details` describes on-demand transcript reading and action eligibility.

### Modified Capabilities

None.

## Impact

Browser history, optional preview metadata and Playwright tests. Default list and export contracts remain intact.
