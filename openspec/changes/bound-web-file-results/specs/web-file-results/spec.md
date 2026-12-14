## ADDED Requirements

### Requirement: Bounded transcript reading
The file page MUST request and display at most 24 segments at a time by default, preserve order and timestamps, and allow viewing or exporting the entire job.

#### Scenario: End of transcript
- **WHEN** a user selects a range reaching beyond the committed end
- **THEN** only remaining segments appear and progress reports the total
- **AND** an offset past the end returns no segments

#### Scenario: Legacy or full response
- **WHEN** a server ignores the range query or the reader selects all segments
- **THEN** the requested text remains accessible without changing full job exports

### Requirement: Stable reading position
The page MUST keep the chosen range until the user changes it or closes the result.

#### Scenario: Background polling
- **WHEN** another job progresses
- **THEN** the selected transcript is not requested or rendered again

#### Scenario: Late response
- **WHEN** an earlier request completes after navigation, closing, removal or choosing another result
- **THEN** only the current selection may be displayed
