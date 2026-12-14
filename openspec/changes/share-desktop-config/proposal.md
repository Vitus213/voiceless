## Why

Opening several settings pages retains multiple copies of the full masked configuration, including the vocabulary. General settings also discovers a second console for every settings operation and can use a different endpoint from the one shown in the window.

## What Changes

- Read settings through the window's active console when available, with discovery as a fallback for an unavailable client.
- Let editable pages share equal, immutable responses. Keep changes, conflicts and pending saves local to each editor.

## Capabilities

### New Capabilities

- `desktop-config-reads` covers editor data ownership and refresh behavior.

### Modified Capabilities

None.

## Impact

Native settings, shortcuts, recognition, setup, modes and vocabulary. No API or file format changes.
