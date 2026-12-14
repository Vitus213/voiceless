## Context

The platform layer exposes native dialogs and readers. Domain views decide what to import or export.

## Goals / Non-Goals

Share dispatch, completion and cancellation. Preserve specialized multi-file uploads, transfer progress, annotation clipboard behavior, and all existing file size checks.

## Decisions

Use generic functions taking background work and a typed page completion callback. Keep native prompts on the UI thread and retain a weak entity while preparing data. Pass a reader for history archives. Place bounded local reads beside file workflows. Keep API payloads separate from mode and job pages.

## Risks / Trade-offs

Move data into workers without materializing downloaded archives. A closed page cannot prompt after preparation. Cancel must release the prepared payload and clear busy indicators. Verify cancellation, writes, errors, and stale result handling.
