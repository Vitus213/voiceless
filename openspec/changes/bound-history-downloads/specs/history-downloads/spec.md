# Spec Delta

## Purpose

Keep recording downloads usable alongside a loaded speech model without retaining complete recordings in application buffers.

## ADDED Requirements

### Requirement: Bounded recording delivery

The HTTP server and native client SHALL transfer recordings with bounded application buffers and preserve the existing history selection and download contracts.

#### Scenario: Selected ZIP exceeds the memory spool
- **WHEN** a selected recording spans multiple transfer buffers
- **THEN** the ZIP has a valid directory, lengths, checksums, document reference and complete audio, and the desktop save starts at byte zero

#### Scenario: Unavailable or oversized audio
- **WHEN** a selected recording is absent before selection or the payload exceeds 256 MiB
- **THEN** an absent file is omitted and an oversized export returns HTTP 413 before any ZIP bytes are sent

#### Scenario: Opening the native export controls
- **WHEN** the user opens History and clicks Export records in a compact or wide window
- **THEN** the export and ZIP actions are readable, reachable and remain so after resizing

#### Scenario: Client cancels or encounters an error
- **WHEN** the save dialog is cancelled, the request fails, or the download closes
- **THEN** temporary file ownership ends with the operation and a failed transfer never prompts to save an incomplete download
