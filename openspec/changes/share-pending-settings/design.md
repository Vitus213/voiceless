## Context

The edit map contains only changes against masked defaults. A pending request must keep the original submitted value even if the user edits the same list, cancels a new change, or resets a credential.

## Goals / Non-Goals

Avoid copying the submission to the request and the JSON envelope. Keep one in-flight save, stale reply rejection, credential masking, reset semantics and conflict decisions. Leave the daemon and secret store unchanged.

## Decisions

Move the draft map into a shared immutable snapshot. Read newer edits first. Keep a return to the old baseline only when the in-flight request also changed that field. Reuse the draft map after success. Recover the submitted map on failure, overlay later changes and drop reversions. Serialize a borrowed field map.

## Risks / Trade-offs

Failed requests need the submitted fields back. Check invalid replies, conflicts, concurrent array edits, rejected requests and explicit resets. Verify the exact HTTP body and native save from a large dictionary.
