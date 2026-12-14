## Context

The bounded history preview cannot serve clients that immediately copy or expose a complete recent result. Recent items can have legacy identifiers and missing counts.

## Goals / Non-Goals

Avoid loading unrelated text and probing audio. Preserve full final text, ordering, filters, cursors and independent refresh of statistics. No change to storage, retention, editing or playback.

## Decisions

Use the existing records endpoint with recent=true so older servers can ignore the parameter and return compatible full rows. Select the required columns using the existing pagination helper. An explicit preview takes precedence to preserve the existing excerpt limit. Return zero for a missing count as in full records. Native and web clients keep their existing copy and summary behavior.

## Risks / Trade-offs

Long final text still costs memory. Compare payloads and timing on identical synthetic records and verify long text, legacy rows, refreshes and errors against both clients.
