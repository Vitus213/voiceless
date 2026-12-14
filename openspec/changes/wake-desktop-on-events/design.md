# Design

## Context

GPUI owns the UI thread. Blocking HTTP, D-Bus and tray bridges live on independent threads. A single consumer drains multiple queues for the window and another for the tray. Statistics requests must coalesce, including requests made while an earlier load is pending.

## Goals / Non-Goals

Avoid fixed idle timers without waking a window after release. Keep asynchronous model, configuration and history work separate. Maintain batch draining, event order, session fallback and retry deadlines. Leave warm engines and storage unchanged.

## Decisions

- Pair each consumer with a Tokio Notify. Producers enqueue before signalling. One retained permit covers all pending queues, including sends before the await. Continue to drain messages in batches.
- Cancel the window task on release so the associated stream handle is dropped. Schedule discovery only while disconnected and the meter fade only while it has work. Wake pending refreshes when earlier loads finish.
- Keep line framing at the HTTP boundary. Accumulate data fields in one reusable buffer. Preserve comments, CRLF, multiline JSON, malformed-event isolation and reconnect ordering.

## Risks / Trade-offs

Lost permits can leave an action waiting indefinitely. Test early delivery, multiple messages, window release and statistics rescheduling. Measure the main thread only. The compositor, runtime threads and external tray infrastructure can still cause wakeups.