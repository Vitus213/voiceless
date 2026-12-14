# Spec Delta

## Purpose

Ensure session completion and timing remain consistent across live controls, observers and reconnecting clients.

## ADDED Requirements

### Requirement: Event-driven completion

The daemon SHALL wait for commands and task completion without periodic gateway polling and SHALL keep applying settings restricted to idle sessions.

#### Scenario: Completion without another command
- **WHEN** a session ends or an eligible model load finishes with no further user input
- **THEN** the daemon publishes the idle state or the apply result and accepts the next session

#### Scenario: Input during a pending load
- **WHEN** a session starts while replacement settings are loading
- **THEN** the session keeps its active settings and only the latest eligible revision may take effect after it ends

### Requirement: Reliable final metrics

The daemon SHALL publish final metrics from the current session even when the observer queue overflows or has no listeners.

#### Scenario: Lagging observer
- **WHEN** a ready session produces more events than the queue can hold, stops normally and finalizes with text
- **THEN** the status immediately contains the final backend and character count and the session event follows finalization

#### Scenario: Cancellation or silence
- **WHEN** a subsequent session cancels or concludes without speech
- **THEN** it leaves the previous completed metrics intact

### Requirement: Typed desktop responses

The desktop SHALL consume typed response data directly while keeping structured HTTP errors and avoiding exposure of invalid success payloads.

#### Scenario: Wrong response shape
- **WHEN** a successful HTTP reply includes a sensitive string in place of a numeric field
- **THEN** the caller receives an error with the HTTP status and no sensitive value or response body
