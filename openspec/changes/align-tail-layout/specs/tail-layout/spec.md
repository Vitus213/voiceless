## ADDED Requirements

### Requirement: Align with TaiL geometry
Voiceless SHALL align its normal desktop layout with TaiL while retaining access to every route.

#### Scenario: Open desktop surfaces
- **WHEN** the GPUI or Tauri application opens normally
- **THEN** the initial window requests 1220 by 800 logical pixels with an 860 by 560 minimum and a 72 pixel rail and 56 pixel toolbar at desktop width

#### Scenario: Open navigation panels
- **WHEN** the user opens search or preferences
- **THEN** the panel is anchored near the toolbar with a 336 by 360 logical pixel envelope, retains usable controls, and allows scrolling when needed

#### Scenario: Navigate and record
- **WHEN** the user navigates short windows, narrow web pages or records speech
- **THEN** all routes remain reachable and recording surfaces use compact readable controls and unclipped text within the available area
