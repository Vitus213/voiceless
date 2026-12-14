## ADDED Requirements

### Requirement: Independent dictionaries on a resident GGUF model
The daemon MUST keep hotwords and context isolated across requests while reusing the same GGUF weights on the same configured device.

#### Scenario: A scoped dictionary changes
- **WHEN** the only native option that changes is the requested vocabulary
- **THEN** the new decoder uses the requested words and the prior decoder retains its own words
- **AND** the model stays loaded only once

#### Scenario: Invalid dictionary
- **WHEN** the native engine rejects the new words
- **THEN** preparation fails and the old decoder remains usable

#### Scenario: Incompatible model or device
- **WHEN** the model or requested device changes or a forced reload bypasses the warm engine
- **THEN** the resident session is not reused
