## ADDED Requirements

### Requirement: Bounded editable ranges
The console SHALL display at most 24 paragraph editors by default and allow users to reach every paragraph and opt into the complete transcript.

#### Scenario: Edit on multiple pages
- **WHEN** the reviewer edits early and late paragraphs, renames a speaker, switches ranges and saves
- **THEN** changes across the meeting persist, including offscreen speaker confirmations, and the selected range remains available

#### Scenario: Save fails
- **WHEN** the server rejects an edit
- **THEN** the draft survives navigation between ranges and blocks summaries until saved or reverted

### Requirement: Review integrity
The console SHALL apply edits by paragraph ID without changing transcript order or disclosing unselected text.

#### Scenario: Select in reverse order
- **WHEN** the reviewer selects saved excerpts across ranges in reverse order
- **THEN** confirmation, submitted IDs and resulting excerpts follow transcript order and exclude unselected content

#### Scenario: Invalid bulk edit
- **WHEN** an edit contains an unknown paragraph after valid updates
- **THEN** the entire request fails and the stored revision and paragraphs remain intact
