# Spec Delta

## Purpose

Keep live dictation responsive and maintain consistent history and configuration behavior across the daemon, web console and native desktop.

## ADDED Requirements

### Requirement: Shared configuration and recognition policy

Runtime adapters SHALL preserve the same validation, conflict, privacy and model-selection semantics across clients.

#### Scenario: Concurrent edits
- **WHEN** two clients update different fields from one revision
- **THEN** both edits survive and a stale write to a changed field reports a conflict without revealing secrets

#### Scenario: Local recognition
- **WHEN** live and background work select a supported offline model
- **THEN** they preserve device, language, model lease and priority behavior

### Requirement: Bounded recording and status requests

Playback SHALL stream with bounded working memory and concurrent status requests SHALL share GPU probes while keeping live state current.

#### Scenario: Seeking in a saved recording
- **WHEN** a client requests a supported byte range
- **THEN** only the requested bytes are returned with matching partial response metadata

#### Scenario: Multiple status clients
- **WHEN** clients request status during one GPU sampling window
- **THEN** a single probe supplies the GPU readings and each response reports current session state

### Requirement: Responsive clients

Clients SHALL maintain usable primary controls and recent results across window sizes while avoiding redundant rendering and refresh work.

#### Scenario: Opening a desktop during startup
- **WHEN** a desktop requests the console address while the daemon is still starting
- **THEN** it receives the bound address once ready, or an empty address if serving is disabled or fails

#### Scenario: No running daemon
- **WHEN** the daemon is offline
- **THEN** the live page does not report active listening and desktop status indicators agree

#### Scenario: Navigating during refresh
- **WHEN** a user changes views or reporting periods during a pending refresh
- **THEN** the new selection remains active and old results cannot replace the current view
