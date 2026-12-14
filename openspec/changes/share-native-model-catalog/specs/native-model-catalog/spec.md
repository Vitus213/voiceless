## ADDED Requirements

### Requirement: Installed models must be usable for file recognition

Desktop file transcription and history re-recognition MUST exclude uninstalled, non-offline and explicitly unsupported models. A missing device field from a legacy console MUST preserve previous file and history eligibility.

#### Scenario: Installed GGUF on a build with no compatible devices
- **WHEN** the catalog lists an installed GGUF with an empty device list and an installed CPU Sherpa model
- **THEN** the GGUF remains visible in model management and only the CPU model is offered for files and history
- **AND** its identifier supplies a missing display name

#### Scenario: Cloud model selection
- **WHEN** the file page receives a new cloud model name with unrelated vocabulary data
- **THEN** it displays that model and requires fresh upload consent
