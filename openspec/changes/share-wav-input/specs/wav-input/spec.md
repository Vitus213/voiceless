## Purpose

Keep WAV input predictable across batch transcription, audio imports and history previews while limiting work on large files.

## ADDED Requirements

### Requirement: Read only required audio ranges

PCM consumers MUST skip unneeded chunks of seekable WAV files and preserve each command's input policy.

#### Scenario: Large metadata before a short utterance
- **WHEN** a mono 16 kHz PCM16 batch file has a large padded metadata chunk
- **THEN** reading its samples skips the metadata body and returns only complete samples within the declared data range

#### Scenario: Stream placeholders and incomplete samples
- **WHEN** a recording overstates the data size or ends inside a frame
- **THEN** batch clamps to complete samples while imports reject incomplete frames and unknown inflated lengths, retaining support for their recognized streaming placeholders

### Requirement: Preserve the original cloud payload

Cloud batch transcription MUST validate the selected input and send the entire original WAV as one base64 data URL with the configured model. Retries MUST reuse the same body.

#### Scenario: A transient response during an upload
- **WHEN** the first request fails transiently and the source path changes
- **THEN** the next request contains the original file bytes including metadata and the same correctly escaped model name
