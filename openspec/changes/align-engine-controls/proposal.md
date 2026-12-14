# Proposal

## Why

The web slider shows one second when the segment limit is unset and offers values that Sherpa rejects. A valid 45-second GGUF setting can prevent switching to SenseVoice from settings or first-run setup. The model list can also stay stale after activation.

## What Changes

Show the effective limit for the selected family, keep an unset limit implicit and adjust an incompatible explicit limit on a deliberate model switch in both clients. Keep active model usage current after applying a revision.

## Capabilities

### New Capabilities

- `model-aware-controls` — consistent, valid local model selection and feedback.

### Modified Capabilities

None.

## Impact

Web and native model selection, setup, model status, tests and user documentation. No settings schema changes.
