## Why

Switching vocabulary on the same GGUF model and device can load a second set of weights while the previous engine remains resident. The native session accepts vocabulary per run. Keep the hotkey path warm and protect previous settings on failure.

## What Changes

- Reuse the serialized native GGUF session with separate run options for different dictionaries.
- Validate new vocabulary before use, on the existing loading worker. Keep incompatible settings, fixed languages and forced reloads on the existing path.

## Capabilities

### New Capabilities

- `gguf-vocabulary-reuse` covers weight sharing and isolation between requests using different hotwords.

### Modified Capabilities

None.

## Impact

Rust offline engine selection and transcribe.cpp adapter. No new persisted settings, network operations or UI controls.
