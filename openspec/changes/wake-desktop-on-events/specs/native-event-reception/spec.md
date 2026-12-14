# Spec Delta

## Purpose

Keep the desktop responsive while avoiding fixed polling in a connected idle state.

## ADDED Requirements

### Requirement: Desktop event handling

A connected, idle window and its tray SHALL wait for work and process queued events without a polling delay. Shutdown SHALL release window subscriptions independently of new messages.

#### Scenario: Events arrive before the wait
- **WHEN** a producer enqueues a burst before its consumer begins waiting
- **THEN** the consumer can immediately read the batch in order

#### Scenario: Reconnect and release
- **WHEN** the console restarts and then the window closes
- **THEN** discovery and new snapshots restore state while open and the closed window releases its feed

#### Scenario: Multiline event
- **WHEN** a stream contains comments, multiline data and an invalid event followed by a valid event
- **THEN** the valid events are delivered in order without carrying data over from other messages

#### Scenario: Refresh requested during a load
- **WHEN** a user requests a new date range during an earlier load
- **THEN** the newer range loads even when no runtime event follows