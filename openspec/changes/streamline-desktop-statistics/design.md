## Context

The daemon filters malformed day keys. The native fallback accepts them and counts them in lifetime totals. Both runtime and local paths decode intermediate daily types. Each refresh rebuilds date maps for presentation.

## Goals / Non-Goals

Keep totals across all valid dates and retain manual daily detail only for the chart window. Preserve existing time zone handling, the legacy response without weekly totals, and all summary fields. Keep the UI crate independent of the daemon.

## Decisions

Use the same daily count types for deserialization and presentation. Validate incoming bridge keys once and clamp counters. Consume the manual map when joining with ordered voice days, moving keys for manual-only days. Derive panel series from the resulting daily buckets. Keep SQL grouping in SQLite.

## Risks / Trade-offs

Old days must still contribute to lifetime counters. Test historical and invalid days, the first day of the selected period, manual-only dates, old servers and gaps in both seven-day series. Compare the real summary command with isolated snapshots.
