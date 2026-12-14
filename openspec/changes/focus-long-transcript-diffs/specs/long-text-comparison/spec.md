## ADDED Requirements

### Requirement: Show edits in context

Web comparisons MUST preserve both originals without splitting Unicode code points and keep unchanged surrounding text unmarked on long inputs.

#### Scenario: One edit in a long transcript
- **WHEN** only one scalar differs between two long versions
- **THEN** only the removed and inserted scalars are marked and the proposal is still available for adoption

#### Scenario: Large replacement
- **WHEN** the changed middle exceeds four million comparison cells
- **THEN** the middle is marked as a replacement and common surrounding text is shown once

#### Scenario: Unbroken text on a narrow screen
- **WHEN** a revision contains a long token with no spaces
- **THEN** the comparison wraps within its panel without widening the document
