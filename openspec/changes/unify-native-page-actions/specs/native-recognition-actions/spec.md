## ADDED Requirements

### Requirement: Disabled recognition controls have no effects
The desktop MUST ignore disabled recognition actions, regardless of input method, and preserve user feedback until an applicable action occurs.

#### Scenario: Already selected model
- **WHEN** a user clicks the disabled selection for the saved model
- **THEN** the saved confirmation remains and no draft changes are introduced

#### Scenario: Already selected recognition mode
- **WHEN** a request failed and the current mode is clicked again
- **THEN** the error stays visible
- **AND** choosing another enabled mode still updates the settings
