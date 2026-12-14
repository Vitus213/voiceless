## Why

Desktop Overview and the panel summary decode equivalent daily counts into several intermediate types and repeatedly index the same dates. Local snapshots also count malformed calendar keys that the daemon drops.

## What Changes

- Decode daily counts directly into shared native types. Keep only valid dates and nonnegative bridge counters.
- Combine voice and typing without rebuilding each map or indexing the entire chart again for the panel.
- Preserve lifetime, week, streak, provider, recent transcript and local fallback behavior.

## Capabilities

### New Capabilities

- `desktop-statistics` covers consistent daily counts across the runtime and fallback.

### Modified Capabilities

None.

## Impact

Native data layer, Overview and `--summary-json`. No daemon, database or public output schema change.
