## Why

The local and Doubao recognizers linearly scan the growing engine list for every incoming hotword. Scoped cleanup and import repeat the same search for each word, replacement and rule. This delays recording for large vocabularies.

## What Changes

- Use one ordered merge with a temporary key index across recognition, scope resolution and import.
- Preserve user order and conflict reports and avoid copying preview input unnecessarily.

## Capabilities

### New Capabilities

- `ordered-vocabulary-merge` governs stable dictionary preparation for large lists.

### Modified Capabilities

None.

## Impact

Rust settings, text vocabulary and console preview and import. No wire format changes.
