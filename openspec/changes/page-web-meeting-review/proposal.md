## Why

A long meeting builds a form for every paragraph. Each keystroke can read every editor and saving a speaker rename scans the transcript once per edit. This makes the cost of reviewing a meeting depend on its full length even when only a few lines are visible.

## What Changes

- Reuse file transcript range controls in web meeting review. Keep corrections, speaker confirmations and excerpt selection independent of visible controls.
- Keep edits and remote consent in transcript order. Avoid repeated paragraph searches on bulk saves.

## Capabilities

### New Capabilities
- `web-meeting-review-ranges`: Bound the default editor set and keep review actions consistent across ranges.

## Impact

The web console and review edit handler change. Existing review journals, revision checks, audio, export and API formats stay compatible.
