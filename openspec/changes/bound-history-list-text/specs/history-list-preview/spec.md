## ADDED Requirements

### Requirement: Bounded desktop history rows

The desktop MUST request limited excerpts for browsing and export selection. A preview MUST NOT be copied, edited or exported as the full transcript.

#### Scenario: Search beyond the preview
- **WHEN** the search matches text after the displayed prefix or only in the raw transcript
- **THEN** the same record and cursor remain available and the preview contains at most 241 Unicode scalar values

#### Scenario: Open a result
- **WHEN** the user selects a preview
- **THEN** the full record and its revisions are read together before copy and correction become available

#### Scenario: Failed or outdated detail
- **WHEN** the selected record fails to load or the user leaves before its response arrives
- **THEN** the client offers recovery for the active failure and ignores obsolete results

#### Scenario: Existing consumers
- **WHEN** a client requests a regular listing or exports a selection
- **THEN** complete transcripts remain available
