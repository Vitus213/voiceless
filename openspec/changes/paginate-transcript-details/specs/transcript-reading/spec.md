## ADDED Requirements

### Requirement: Long transcripts remain usable

History MUST present all text in reading order without splitting graphemes. Copy and correction MUST use the full final text regardless of the visible portion.

#### Scenario: Move between pages
- **WHEN** a reader advances to the final portion of a long field and returns
- **THEN** the portions cover the source exactly once and the other fields keep their positions

#### Scenario: Copy the transcript
- **WHEN** a reader clicks Copy final text while a later portion is visible
- **THEN** the clipboard receives the entire current transcript
