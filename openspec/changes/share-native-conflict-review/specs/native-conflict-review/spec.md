## ADDED Requirements

### Requirement: Review conflicting settings safely
Desktop settings editors MUST allow review of changed collection entries without laying out the entire collection and MUST keep stored and newly typed credentials hidden.

#### Scenario: A large dictionary changes elsewhere
- **WHEN** the server rejects a save with a dictionary conflict
- **THEN** the editor shows a bounded page of differences with positions and controls to reach the last difference
- **AND** it does not repeat identical entries

#### Scenario: Resolve from another page
- **WHEN** the user adopts the current values or confirms overwrite on any page
- **THEN** the decision applies to every conflicting field and preserves unrelated edits
- **AND** a retry uses the new revision

#### Scenario: Credentials and malformed saves
- **WHEN** credentials conflict or a save response is malformed
- **THEN** only credential presence may be displayed and an invalid save must leave edits available for retry
