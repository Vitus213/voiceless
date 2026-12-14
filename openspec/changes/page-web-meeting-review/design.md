## Context

The console returns one revision with all paragraphs. A web review currently treats the live DOM as the source of edits, so discarding offscreen controls would lose work.

## Goals / Non-Goals

Keep the journal, audio times and API stable. Bound the default editor set and avoid repeated scans while typing and saving. Retain the full response for bulk actions and explicit full view.

## Decisions

- Reuse the file result range selector with 24 entries per range. A fixed range keeps focus predictable for variable height textareas and avoids virtual scroll measurement.
- Store only modified paragraphs by ID and a separate selection set. Render from saved data plus pending changes. Compute consent from saved selections in transcript order and block it while dirty. Keep a valid range after a save and reset it on meeting change.
- Serialize the review directly and index paragraphs once for bulk edits. Apply updates in request order so repeated IDs retain existing semantics. Reject unknown IDs before persistence.

## Risks / Trade-offs

Initial JSON remains proportional to meeting length. Full view explicitly trades memory for browser find. Verify sparse last pages, reverted changes, manual labels, failed saves and selection in both directions with a real console and an isolated provider.