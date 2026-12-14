# Proposal

## Why

A long recent dictation can end halfway through a glyph, making it hard to tell whether the transcript continues. The copy action needs to keep the entire result.

## What Changes

- Show an ellipsis for overflowing previews and reserve space for the copy control.
- Keep the full transcript available when copying, including text beyond the preview.

## Capabilities

### New Capabilities

- `native-transcript-preview` — readable recent dictations with lossless copying.

### Modified Capabilities

None.

## Impact

Native GPUI overview and its layout tests. No history format or protocol changes.
