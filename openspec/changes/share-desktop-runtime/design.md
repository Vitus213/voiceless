## Context

The window validates the runtime identity and event sequence before each update. Pages repeat validation and deserialize a newly serialized snapshot on entry. That representation omits transient meter values and can retain old transcripts in hidden pages.

## Goals / Non-Goals

Keep one canonical session and audio level per window. Keep local drafts and independent work such as catalog loads on each page. Preserve D-Bus fallback and SSE behavior without changing the daemon.

## Decisions

The window writes the shared state on the GPUI thread, then dispatches only relevant notifications. Readers borrow the current state for a synchronous operation and release it before an asynchronous request. The meeting page still receives meeting payloads. The engine and practice pages read typed state directly. Avoid copying the entire status at each sample, including when a page is hidden.

## Risks / Trade-offs

Drop the write borrow before notifying any view. A disconnect must clear pending practice commands and local indicators, and old instance events must never reach pages. Verify with a delayed first visit, source replacement, control clicks and the live desktop.
