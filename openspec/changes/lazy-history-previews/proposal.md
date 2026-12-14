# Proposal

## Why

Browsing a page fetches up to 100 complete WAVs and builds all detail controls before a user opens a row. Desktop details download a recording even for text-only work.

## What Changes

- Serve bounded waveform summaries for retained speech with the existing local console and WAV reader.
- Defer web detail construction and preview only visible rows. Fetch playback audio on demand in both clients.
- Keep text, playback and seeking usable when a preview fails. Accept older rows with unknown durations in the desktop client.

## Capabilities

### New Capabilities

- `history-previews` covers waveform summaries and on-demand history playback.

### Modified Capabilities

None.

## Impact

Authenticated history routes, local WAV processing, web and desktop history clients. Existing playback URLs and stored data remain compatible.
