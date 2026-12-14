## ADDED Requirements

### Requirement: One desktop event source
An open desktop MUST consume the console stream after a valid snapshot and suspend the duplicate bus event subscription. It MUST fall back to D-Bus when there is no active console snapshot.

#### Scenario: Warning in a connected window
- **WHEN** an in-order warning or error arrives for the current runtime and session
- **THEN** the message appears and older or unrelated session notices cannot replace it

#### Scenario: Stream lost or window released
- **WHEN** a connected window loses the console stream or leaves the tray running alone
- **THEN** the desktop resumes bus status and pause updates and an open window accepts fallback transcripts

#### Scenario: Console reconnects
- **WHEN** the window accepts a new snapshot
- **THEN** it discards queued bus copies and suspends fallback delivery again
