# Spec Delta

## Purpose

Keep browsing local dictations responsive and allow listening without requiring a successful waveform preview.

## ADDED Requirements

### Requirement: Bounded recording waveform
The authenticated console SHALL provide up to 900 chronological min/max pairs for a retained PCM recording without buffering the recording in full.

#### Scenario: Inspecting a retained WAV
- **WHEN** a client requests a waveform with a valid bucket count
- **THEN** every sample contributes to one bucket, including after odd padded metadata and at the tail of uneven buckets

#### Scenario: Invalid or unavailable recording
- **WHEN** the recording is missing, expired or unreadable as PCM
- **THEN** the service reports a failure without delivering audio or exposing the path

### Requirement: Deferred history work
Clients SHALL defer WAV transfer until playback and preserve access to text independent of waveform availability.

#### Scenario: Browsing a long web page
- **WHEN** the user searches, scrolls and expands a recording
- **THEN** only visible rows need preview data, details are created on demand, and repeated expansion reuses the waveform

#### Scenario: Opening old desktop history
- **WHEN** a record with unknown duration is opened and a preview cannot be obtained
- **THEN** text remains readable, the first play action requests the recording and the user can retry after failure
