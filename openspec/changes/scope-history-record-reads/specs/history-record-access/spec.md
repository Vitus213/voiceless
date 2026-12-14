## ADDED Requirements

### Requirement: Recording retrieval is independent of transcript decoding

The console MUST retrieve intact recordings without decoding unrelated text columns.

#### Scenario: Invalid legacy text
- **WHEN** a retained WAV is valid but a text column cannot be decoded
- **THEN** the player and waveform still read the recording while invalid ids and missing recordings return 404 and expired files return 410

### Requirement: Corrections use one consistent original

Corrections MUST inherit the raw text and recognition provenance of the record checked for conflict in the same transaction.

#### Scenario: Recovery and stale edits
- **WHEN** a user proposes an edit, adopts it and restores the original
- **THEN** both versions remain available with the correct text, source and count, and stale proposals create no revision
