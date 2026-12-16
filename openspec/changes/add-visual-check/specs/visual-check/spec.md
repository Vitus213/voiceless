## ADDED Requirements

### Requirement: Automated visual acceptance
The development command SHALL launch isolated GPUI, Chromium, Tauri and Eww surfaces, exercise their visual behavior and produce fresh screenshots and reports.

#### Scenario: Complete a run
- **WHEN** a developer runs `just visual-check` with the documented prerequisites
- **THEN** all four surfaces are captured without using personal data, microphone input or the existing desktop, and automated checks cover visible content, layout, popups, themes and interactions across the suite

#### Scenario: Detect a failure
- **WHEN** a check fails, a suite is unavailable or required evidence is missing or blank
- **THEN** the command exits nonzero, retains available evidence and identifies the failed suite without accepting previous captures
