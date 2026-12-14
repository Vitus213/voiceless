## Context

The opaque revision covers all source bytes and is scoped to one process. A restart changes the revision even if a new build reads an unchanged file. The store retains a bounded history of field fingerprints for conflict checks.

## Goals / Non-Goals

Avoid transferring identical settings to a client that still has them. Preserve permissions, conflict detection, masking and full GET semantics. Do not persist configuration in a browser cache.

## Decisions

Use the quoted revision as the validator. Read the file through the existing permission gate and compute its current revision on a blocking worker. Reuse a known validated revision and refresh its position in the bounded history. On a miss, parse the same bytes and establish the conflict baseline. Only a 304 response to a conditional request reuses the requested snapshot. A full response always takes precedence.

## Risks / Trade-offs

Each request still reads the file. A missing or evicted snapshot requires a complete read. Test file changes, invalid data, explicit revalidation, repeated requests and a live desktop with and without conditional response support.
