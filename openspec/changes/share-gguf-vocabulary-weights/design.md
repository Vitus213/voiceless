## Context

The daemon retains the applied engine for hotkeys and rollback. File recognition, scoped hotwords and new revisions can request different words. Native GGUF inference takes a vocabulary on every call. Sherpa Qwen binds it at construction.

## Goals / Non-Goals

Avoid duplicate resident weights without changing preload, idle behavior, file validation on cold loads, model leases or device selection.

## Decisions

Keep exact decoder matching separate from reuse with new options. Prepare an independent decoder with its own prompt and vocabulary, sharing the same native session lock. Validate options with the existing silence warm-up on the loading worker, before publishing a new engine. Ignore vocabulary on models that lack support. Keep explicit reloads cold and protect failure rollback. Avoid a global cache extending the model lifetime.

## Risks / Trade-offs

Shared inference serializes requests, including warm-up. Check contention, previous vocabulary isolation, unsupported models, failed validation and actual resource use with a local model.
