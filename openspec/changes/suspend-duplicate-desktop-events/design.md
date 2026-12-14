## Context

The daemon forwards the same broadcast to the HTTP event stream and D-Bus. An open window currently checks for a configured endpoint after both copies have already been decoded. Bus messages bypass the stream sequence filter.

## Goals / Non-Goals

One active source after a valid snapshot. Preserve tray-only operation, warning visibility and reconnection. Leave control and discovery calls alone.

## Decisions

Use accepted snapshot state to pause the fallback subscription and explicitly release it on disconnect or leaving the window. Re-read status and pause on each new bus subscription. Reject queued bus copies at delivery while a snapshot is active. Use the existing runtime sequence and session checks for console notices. Deserialize the fallback wire format into one event enum.

## Risks / Trade-offs

A subscription switch can miss events before the replacement is ready. The fallback status probe recovers state and pause, and the next snapshot restores full session data. Check switching on a private session bus.
