## ADDED Requirements

### Requirement: Recent results preserve the entire final text

The records API MUST support a recent view containing the full final text and overview metadata, without raw or processed text, audio information or application identity.

#### Scenario: Older history and long results
- **WHEN** an overview loads records with long results or missing counts
- **THEN** the page and summary keep the full final text and display zero for unknown counts

#### Scenario: Existing callers
- **WHEN** a client requests full rows or explicit excerpts
- **THEN** existing response fields, ordering and cursor behavior are preserved
