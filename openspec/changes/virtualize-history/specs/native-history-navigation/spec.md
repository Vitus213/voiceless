## Purpose

Readers can browse long dictation histories, inspect a record and select exports without rebuilding all offscreen controls.

## ADDED Requirements

### Requirement: Stable native history navigation

The client MUST limit row construction to the visible region and nearby rows, retain the current position across details and page appends, and keep selected record IDs independent of which rows are visible.

#### Scenario: Browse and return
- **WHEN** the user scrolls a long history, opens a visible record and returns
- **THEN** the same record stays in view, the full detail text is preserved and distant rows are not mounted

#### Scenario: Append or search
- **WHEN** the user requests older records and then runs a new search
- **THEN** the appended page is reachable without restarting from the top and the new result starts at the beginning

#### Scenario: Choose exports
- **WHEN** the user selects an item then scrolls until it is off screen
- **THEN** that ID stays selected and returning to browsing restores the separate browsing position
