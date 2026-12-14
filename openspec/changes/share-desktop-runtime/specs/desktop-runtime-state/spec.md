## ADDED Requirements

### Requirement: Current desktop state on page entry

Native pages MUST use a single accepted desktop status and microphone level, including on the first frame of a newly opened page.

#### Scenario: Enter practice between samples
- **WHEN** a practice session is recording and the user opens First phrase after a nonzero level event
- **THEN** the displayed meter immediately reflects the latest accepted sample and the active session controls are shown

#### Scenario: Reconnect while pages are retained
- **WHEN** the feed disconnects and a new instance publishes a snapshot
- **THEN** the old live meter and pending practice state are cleared, the new state is displayed and later events from the old instance are ignored

#### Scenario: Refresh pages without replay
- **WHEN** the user opens engine settings or file transcription with the console connected
- **THEN** each page initiates one initial catalog or list request per resource and later accepted changes refresh the relevant resource
