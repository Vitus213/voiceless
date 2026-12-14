# Spec Delta

## ADDED Requirements

### Requirement: Valid local model selections

Clients SHALL preserve supported segment limits and apply model-specific bounds to explicit model switches. The web slider SHALL show the family default for an unset value. Clients SHALL refresh model usage after activation.

#### Scenario: Implicit segment limit
- **WHEN** a user opens settings with no segment limit set
- **THEN** the web slider shows 30 seconds for GGUF or 15 for Sherpa without creating an edit

#### Scenario: Switching a long GGUF configuration to Sherpa
- **WHEN** the user selects Sherpa from settings or setup with a saved 45-second limit
- **THEN** saving sends a valid 25-second limit with the selected model

#### Scenario: Applied model usage
- **WHEN** a new engine becomes active on the model page
- **THEN** the model list reflects its updated usage and unrelated draft edits survive

#### Scenario: Reading catalog actions at different window sizes
- **WHEN** the model list includes many languages and device choices
- **THEN** the native filters wrap between buttons while each short code stays on one line and the web action hints fit within the viewport
