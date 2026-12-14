## ADDED Requirements

### Requirement: Native file workflows preserve caller outcomes

The desktop MUST distinguish cancellation from errors and MUST write prepared exports through a reader without making a second in-memory copy.

#### Scenario: User cancels a save
- **WHEN** the save dialog is dismissed
- **THEN** the view receives cancellation and no file is written

#### Scenario: Export succeeds
- **WHEN** the reader is saved to a selected path
- **THEN** the view receives that path and the file contains the complete bytes

#### Scenario: Import limit
- **WHEN** a local script or dictionary exceeds its specified byte limit
- **THEN** the import fails without updating the draft
