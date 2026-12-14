## Why

The desktop constructs an editor for every vocabulary entry on open, even when only the first two rows are visible. Each keystroke deserializes and rewrites the whole dictionary.

## What Changes

- Let users choose hotwords, replacements or regular expressions, with a bounded set of editable rows and navigation to both ends.
- Share rendering and editing while preserving scope, full export and save semantics.

## Capabilities

### New Capabilities

- `bounded-term-editing` governs navigation and edits in the native vocabulary editor.

### Modified Capabilities

None.

## Impact

Native vocabulary and draft editing only. No server, format or web changes.
