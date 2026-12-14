# Proposal

## Why

Turning on fast previews can load another complete primary model while the previous one is resident. SenseVoice ignores hotwords, yet changing them also reloads its weights. Conversely, copying an old engine wholesale can leave history replay on an earlier segment limit and model management with outdated denoiser leases.

## What Changes

- Reuse compatible offline decoders independently of preview and per-session settings.
- Keep recognition, replay and the model list consistent with the active revision, including after a failed load.
- Keep explicit reload, forced language, integrity verification and foreground priority intact.

## Capabilities

### New Capabilities

- `offline-decoder-reuse` — share loaded model resources while applying current settings.

### Modified Capabilities

None.

## Impact

The Rust recognition engine, daemon configuration apply, foreground sessions, history and file jobs. No new config fields or API migrations.
