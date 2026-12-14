## Context

The console and D-Bus both supply confirmed segments, a partial and authoritative text. The native views consume only two display strings and the final flag.

## Goals / Non-Goals

Keep confirmed and provisional text distinct. Avoid retaining redundant transport data and repeating concatenation on status events. Leave recording, insertion and server event formats unchanged.

## Decisions

Decode both transports to a common owned display value. Prefer the authoritative final, otherwise concatenate segments and partial for a final. For interim updates use the two parts, falling back to authoritative text only if neither has content. Share immutable text with the GPUI window. Practice input remains independently editable.

## Risks / Trade-offs

The native view no longer has original segment boundaries. Check ordering, cancellation, stale events, disconnect, terminal messages and practice edits. Measure synthetic SSE without using recording hardware.
