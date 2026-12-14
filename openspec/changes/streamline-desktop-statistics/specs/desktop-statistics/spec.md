## ADDED Requirements

### Requirement: Consistent daily statistics

The desktop MUST count valid manual days once, clamp negative counters, and ignore malformed dates. The displayed window MUST preserve voice and manual-only days in chronological order. Lifetime counts MUST include valid earlier dates without retaining them as chart rows.

#### Scenario: Bridge history extends beyond the chart
- **WHEN** an earlier valid date and an impossible date appear alongside current typing
- **THEN** only the valid earlier day contributes to lifetime totals and neither appears as a chart row

#### Scenario: Mixed activity
- **WHEN** the selected period has days with typing, dictation, both or neither
- **THEN** both seven-day series align to the same dates and show zero for missing counts
