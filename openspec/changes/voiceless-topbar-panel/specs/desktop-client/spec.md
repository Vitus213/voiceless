# Capability: desktop-client

## Purpose

Provide the `voiceless-ui` command-line modes that shell integrations (a
top-bar widget and its attached panel) use to show dictation statistics
without opening a window.

## ADDED Requirements

### Requirement: `--summary-json` prints a statistics snapshot

`voiceless-ui --summary-json` SHALL print one JSON object to stdout and exit
without opening a window. The object SHALL hold the daemon `state`, the
dictated characters and records for today, the week and in total, the manual
typing totals and voice share for today, the streaks, `avg_cpm`, the
configured `backend` and `hotkey`, and the seven-day `spark7` and
`spark7_manual` series.

#### Scenario: daemon absent

- **WHEN** the daemon does not answer `Status` within 350 ms
- **THEN** `state` is `down` and the statistics read from `history.sqlite3`
  and the typing totals are still printed

### Requirement: the summary lists engines and recent dictations

The `--summary-json` object SHALL hold up to five `providers` as
`{id, label, count, pct}` and up to 15 `recent` dictations as
`{id, text, chars, time, duration, provider}`. Each `pct` SHALL be the
engine's share of the summed counts, rounded.

#### Scenario: engine share

- **WHEN** two engines produced 503 and 218 dictations and nothing else
- **THEN** their `pct` values are 70 and 30

### Requirement: `--donut` writes a HiDPI PNG atomically

`voiceless-ui --donut <PATH> [--size N]` SHALL write a transparent RGBA PNG to
`<PATH>` through `<PATH>.tmp` and exit without opening a window. The image
SHALL be twice `--size` pixels on each side; `--size` defaults to 136 and is
clamped to 64–512.

#### Scenario: manual typing today

- **WHEN** today has manual typing
- **THEN** the ring shows the voice and manual shares and the centre shows the
  voice share

#### Scenario: no manual typing today

- **WHEN** today has no manual typing
- **THEN** the ring shows the four most used engines and the centre shows
  today's dictated characters

#### Scenario: no dictations

- **WHEN** the history is empty
- **THEN** a valid PNG is still written
