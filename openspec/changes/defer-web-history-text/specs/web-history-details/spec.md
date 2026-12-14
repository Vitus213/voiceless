## ADDED Requirements

### Requirement: Row summaries and complete detail

The web console MUST show bounded summaries with source chips. Transcript actions MUST operate on a complete selected record. A closed detail MUST release rendered transcripts and reject late replies.

#### Scenario: Load and retry
- **WHEN** a record fails to open and the user retries
- **THEN** the row offers retry and only enables copy and correction after a complete read

#### Scenario: Reopen during a pending read
- **WHEN** an earlier response arrives after the reader has collapsed and reopened a row
- **THEN** only the current response updates the transcript and summary

#### Scenario: Collapse while saving
- **WHEN** the user closes a row before the server confirms a replacement
- **THEN** the saved text updates the summary without reopening the row or retaining its comparison

#### Scenario: Long output
- **WHEN** a user copies a transcript longer than the summary
- **THEN** the clipboard includes its last characters
