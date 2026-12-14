## Context

The console masks settings and attaches a revision to the effective values. The file revision alone cannot prove the effective values are equal across daemon restarts.

## Goals / Non-Goals

Retain one immutable copy of equal fetched settings per console while keeping mutable edits independent. Do not skip refresh requests, cache failed reads or change save semantics.

## Decisions

Parse the effective response on the request worker. Compare fresh data with the last live snapshot for that client, including its revision. A weak reference allows the entire payload to be freed when the last editor closes. An edit overlays a field in the existing per-page draft. A successful save or conflict resolution replaces that draft's own base. General settings reuses the window client, including endpoint changes. An unavailable client can still trigger discovery.

## Risks / Trade-offs

Equality checking costs a traversal on repeated reads. Measure retained memory separately from decoding and check that a changed response with the same revision stays visible. Test clicks, saves, rollback on rejection and disconnected behavior.
