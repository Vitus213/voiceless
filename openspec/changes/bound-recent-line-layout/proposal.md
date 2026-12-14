## Why

Recent rows currently pass the entire first line to the desktop text system and display only an ellipsis for transcripts starting with a line break. This makes long transcriptions costly to redraw and hides useful context.

## What Changes

Show a bounded first nonempty line. Share grapheme slicing with the history reader and keep all original text for copying and summary consumers.

## Capabilities

### New Capabilities

- `recent-line-layout` defines the desktop excerpt and copy behavior.

### Modified Capabilities

None.

## Impact

Desktop overview and history reader. No server, persistence or web changes.
