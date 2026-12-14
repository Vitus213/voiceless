## Why

Batch transcription currently materializes a full WAV and a PCM copy before selecting a decoder. Cloud uploads then reopen the path and rebuild a large JSON body on every retry. The job reader has its own RIFF walk and repeatedly moves pending samples.

## What Changes

- Share RIFF chunk traversal and retain separate batch and import format rules.
- Skip large non-audio chunks when decoding PCM. Validate and encode a cloud file through the same handle and reuse its exact request across attempts.
- Consume decoded job samples without shifting the tail on small reads. Use the common recording header for cues.

## Capabilities

### New Capabilities

- `wav-input` covers bounded metadata reads, batch payload fidelity, and the distinction between tolerant batch lengths and strict job frames.

### Modified Capabilities

None. Backend selection stays the same.

## Impact

Rust batch, benchmark loaders, native job decoder, waveform previews and Linux cues. No changes to command arguments, cloud schema, stored files, dependency versions or UI controls.
