## ADDED Requirements

### Requirement: Hover displays an interactive colored summary
The Voiceless bar widget SHALL show the attached panel after a brief hover without a competing text tooltip. The panel SHALL preserve controls, voice and manual statistics, seven days of activity and recent records.

#### Scenario: Move through the panel
- **WHEN** the pointer moves from the widget into the panel or between its controls
- **THEN** the panel stays open and interactive until the pointer leaves both surfaces

#### Scenario: Passing over the widget
- **WHEN** the pointer leaves before the dwell expires
- **THEN** the panel stays closed

### Requirement: Direct dashboard access
Left click SHALL open or focus the native dashboard without toggling it closed.

#### Scenario: Click before or after hover
- **WHEN** the user clicks the widget immediately or after the summary appears
- **THEN** the dashboard opens, the summary closes and no delayed panel reappears
