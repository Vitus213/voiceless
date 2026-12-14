## ADDED Requirements

### Requirement: Conditional reads preserve configuration freshness

The console MUST validate GET requests against the current private file and MUST maintain revision-aware save behavior.

#### Scenario: Same revision
- **WHEN** a client sends a matching If-None-Match for an unchanged configuration
- **THEN** the console returns 304, an ETag and no body, and the native editor reuses the corresponding live base

#### Scenario: Changed file
- **WHEN** the file changes or becomes unreadable or invalid
- **THEN** a previously returned tag cannot hide the change or error and a new valid file returns the full masked configuration

#### Scenario: Older console
- **WHEN** the console ignores a conditional header and returns a full response
- **THEN** the editor uses the fresh response and preserves independent local drafts
