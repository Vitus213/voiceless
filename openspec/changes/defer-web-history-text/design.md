## Context

Native history already requests a 241-character projection and a full record with revisions. The browser additionally displays mode, provider and app.

## Goals / Non-Goals

Share that projection, preserve full-text search and actions, and release full transcripts after collapse. Leave audio and CSV APIs unchanged.

## Decisions

Keep a small row summary and separate expanded state. Only enable transcript actions after a complete matching record arrives. Older full-list responses remain usable. Ignore stale detail reads on replacement or collapse. Retain the existing audio player while a row is closed and allow re-expansion. Show a retry for read failures.

## Risks / Trade-offs

Repeated expansion fetches details again. Test a delayed response after reopening, mutation followed by collapse, keyboard navigation and long records on a narrow screen. Check transfer with a synthetic library.
