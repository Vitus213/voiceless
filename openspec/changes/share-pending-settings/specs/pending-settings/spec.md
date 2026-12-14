## ADDED Requirements

### Requirement: Preserve intent while saving

The native editor MUST keep the submitted values unchanged for the current request and apply later changes only to the next save.

#### Scenario: Revert a field outside the submission
- **WHEN** a user changes and reverts an unrelated field during a save and the server returns a new value for it
- **THEN** the editor shows the returned value and sends no override

#### Scenario: Edit the submitted list
- **WHEN** the user edits a submitted list again before a reply arrives
- **THEN** the request keeps its original contents and the later list remains editable after a successful, failed or malformed reply
