## ADDED Requirements

### Requirement: Bounded native transcript views
The desktop MUST limit the segments and paragraph editors rendered together while making the entire result reachable.

#### Scenario: File transcript grows
- **WHEN** a job adds segments while the reader is on a later page
- **THEN** the existing page remains selected, and the reader can navigate to the last segment or back to the start

#### Scenario: Multi-page correction
- **WHEN** the reviewer edits several pages, renames a speaker and saves
- **THEN** unsaved changes and speaker confirmations from all pages use the same revision and preserve paragraph order
- **AND** a rejected save retains the edits and current page

#### Scenario: Selected excerpts
- **WHEN** a reviewer includes excerpts on several pages
- **THEN** only selected paragraphs in transcript order are used for highlights
