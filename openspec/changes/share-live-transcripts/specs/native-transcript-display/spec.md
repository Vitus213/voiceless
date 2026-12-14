## ADDED Requirements

### Requirement: Consistent live text

Native views MUST show the same transcript from a snapshot, an event or the fallback bus.

#### Scenario: Interim text without segments
- **WHEN** only authoritative text is available during recording
- **THEN** the text is visible until replaced, cancelled or disconnected

#### Scenario: Completion
- **WHEN** a final transcript arrives
- **THEN** the authoritative final takes precedence, or the segments and partial are joined exactly once if it is absent
