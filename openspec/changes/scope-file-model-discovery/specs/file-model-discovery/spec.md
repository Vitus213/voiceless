## ADDED Requirements

### Requirement: Limited settings read for file jobs

The authenticated model-only read MUST return only cloud.model after normal configuration validation, and clients MUST accept a complete configuration from older servers.

#### Scenario: Large private vocabulary
- **WHEN** a file transcription client reads the current cloud model
- **THEN** no vocabulary entries, credentials, revision or other configuration fields are returned
- **AND** forbidden or invalid files still produce errors

### Requirement: Web model choices respect build support

File transcription and history re-recognition MUST skip models the build explicitly reports as unusable.

#### Scenario: Mixed catalog
- **WHEN** the catalog includes unsupported GGUF, CPU Sherpa and legacy models with omitted devices
- **THEN** only eligible installed offline entries are offered, with an identifier for unnamed models
