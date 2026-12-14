# Design

## Context

The command loop serializes keyboard, D-Bus and HTTP actions. Configuration loads may finish while a session is active. A bounded broadcast queue serves observers that can miss events. The desktop client needs both typed replies and editable JSON documents.

## Goals / Non-Goals

Keep one active session, one pending model load, ordered events and private error handling. Preserve warm-model latency, public JSON keys and the ability to read dynamic configuration values. No changes to persistence or model selection.

## Decisions

- The gateway and the apply queue retain their join handles. The command loop awaits borrowed handles alongside control input. A command winning the race leaves the pending handle with its owner. Configuration commits remain idle-only.
- Capture monotonic timestamps on ready and normal stop. Publish stopping before notifying the worker. Use the final transcript already owned by the current session to produce metrics immediately after finalization, under the same status lock. Observers cannot delay or invalidate this update.
- Let Serde decode successful responses to the caller's requested type. Preserve JSON error documents, request retry policy and a null response for empty successes. Keep flexible values at endpoints that edit arbitrary fields.

## Risks / Trade-offs

A detached load could overwrite newer settings. Keep the existing supersession and file revision checks. A final transcript on its own does not guarantee delivery. Require a normal stop, readiness and finalization for a metrics update. Typed decoding must omit reply contents from malformed-response errors.
