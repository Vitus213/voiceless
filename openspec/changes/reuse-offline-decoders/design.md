# Design

## Context

A warm offline engine owns a primary decoder, an optional SenseVoice preview decoder, a verified VAD path, effective settings and model leases. Revision application currently decides whether to keep or rebuild the entire engine. This can duplicate expensive weights or retain an outdated segmentation policy.

## Goals / Non-Goals

Reuse immutable loaded weights for compatible settings and roles. Keep each live or file session's recognition state private. No global cache, eviction policy, new defaults or file format changes.

## Decisions

- Resolve each requested decoder from the active engine or a verified model directory. Keep disk verification before capture and native creation on the worker. Use the same path for live recognition, file jobs and revision application.
- Match primary model and device. Match hotwords for Qwen and GGUF and thread count for Sherpa. A CPU SenseVoice preview can serve as a primary decoder with the same model and thread count. Requests with a fixed language build their own recognizer. Explicit reload bypasses all reuse.
- Refresh the segment limit and denoiser leases even if the primary stays resident. Apply only after the new settings, leases and requested decoders are ready. Old jobs retain leases for the models they still use.

## Risks / Trade-offs

Different native decoder settings still require overlapping loads to keep the old engine available during failure. Verify settings and model identity with targeted tests. Measure RSS, high-water mark and elapsed time separately from inference speed. Protect the unloaded and fallback paths and keep the existing priority between live and background work.