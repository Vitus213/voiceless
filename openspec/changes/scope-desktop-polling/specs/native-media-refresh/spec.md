## ADDED Requirements

### Requirement: Refresh the active media page

The window MUST stop periodic media refresh when leaving a tab and refresh current data on return while preserving local drafts and server work.

#### Scenario: Leave and return
- **WHEN** the user opens File transcription, Meeting capture or Meeting review, then visits another page
- **THEN** periodic requests from the hidden page stop, and returning reloads the latest data unless a draft or operation prevents a safe refresh

#### Scenario: Active recording
- **WHEN** the desktop already knows the runtime identity before opening Meeting capture
- **THEN** the first matching list response is usable and an ongoing recording continues to refresh while visible
