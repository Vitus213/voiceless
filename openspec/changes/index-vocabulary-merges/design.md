## Context

Live transport, preview and import merge ordered lists. A linear search inside each merge turns a large set of distinct words into quadratic work.

## Goals / Non-Goals

Keep first occurrence order, existing duplicates, case sensitivity and separate conflict semantics. Do not change recognition algorithms or thresholds.

## Decisions

Build a temporary index from borrowed incoming keys, then find the first existing position for each key. Append in input order and update the index on first insertion. In scoped cleanup replace earlier entries at that position. In imports preserve them and report duplicates and conflicts. Discard the index after each merge. Keep empty inputs allocation-free.

## Risks / Trade-offs

The temporary index requires memory proportional to distinct incoming keys. Compare elapsed time at two list sizes and verify both recognition backends and HTTP results on duplicate, conflicting and nested entries.
