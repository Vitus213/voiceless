## ADDED Requirements

### Requirement: Single-line recent transcript

The desktop overview MUST skip leading line breaks and show up to 240 whole graphemes of the next line with an ellipsis when more text follows. Copy MUST preserve every character of the source, including line breaks.

#### Scenario: A long transcript begins with CRLF
- **WHEN** a transcript begins with CRLF and a combining sequence ends its first 240 graphemes
- **THEN** the preview starts with readable text, preserves that cluster and marks the omitted tail
- **AND** copy and the summary still contain the complete transcript
