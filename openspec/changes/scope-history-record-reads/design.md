## Context

Audio reads use only a saved path. Corrections need the current recognition source and the expected result under one write lock. The UI consumes full record and version objects after an edit.

## Goals / Non-Goals

Keep missing records distinct from missing paths and expired files. Preserve legacy behavior, conflict handling, complete versions and ordered restoration. Avoid schema or retention changes.

## Decisions

Select audio_path directly with a bound id, after the same identifier checks. Create the correction inside the immediate transaction. Store the first original with INSERT SELECT, reuse the calculated position and update the owned record on adoption. Serialize the version response on the blocking worker without a duplicate JSON tree.

## Risks / Trade-offs

A damaged transcript should remain an error for text operations. Check audio even then. Confirm stale updates leave no new version, and verify metadata and counts after adoption and restoration.
