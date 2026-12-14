## Context

Desktop pages retain unsaved data when the tab changes. A page lifetime therefore exceeds its period of visibility. Meeting capture must know the current instance before it starts fetching data.

## Goals / Non-Goals

Remove periodic work on hidden tabs. Keep the existing cadence and in-flight guards for visible pages. Do not cancel user-triggered actions or alter background media tasks.

## Decisions

Have the window own one cancellable timer. Start it when mounting a media tab, drop it on leave and request fresh data on a later visit. Preserve event-driven updates and each page's own checks for recording, pending jobs and edited text. Passing the runtime ID into the meeting constructor avoids discarding the first response as stale.

## Risks / Trade-offs

Keep the page entities alive and use the normal non-forced refresh paths so edits and remote previews survive navigation. Allow already started requests to finish. Exercise time and navigation with the GPUI test clock.
