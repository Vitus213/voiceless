# Capability: manual-typing-stats

## Purpose

Provide privacy-preserving manual typing statistics captured inside the Fcitx5 bridge and merged with Voiceless voice dictation statistics across the CLI summary, GPUI desktop client, and Noctalia top-bar panel.

## ADDED Requirements

### Requirement: Manual IME Commit Counting
The Fcitx5 bridge SHALL count UTF-8 characters committed by manual input methods (e.g. Rime) into non-password input contexts and accumulate them under the current local date's `ime_chars` and `commits` counters.

#### Scenario: Manual IME commit increments ime_chars and commits
- **WHEN** an input method commits `"你好世界"` to a focused non-password input context
- **THEN** today's `ime_chars` increases by 4 and `commits` increases by 1

### Requirement: Voiceless Self-Commit Exclusion
The Fcitx5 bridge SHALL NOT count text committed through its own `dev.voiceless.Fcitx5Bridge1.CommitString` D-Bus method as manual typing.

#### Scenario: Voice dictation commit does not increment manual stats
- **WHEN** Voiceless invokes `CommitString("语音测试")` on `dev.voiceless.Fcitx5Bridge1`
- **THEN** `ime_chars`, `direct_chars`, and `commits` remain unchanged

### Requirement: Direct Printable Key Counting
The Fcitx5 bridge SHALL count unfiltered, non-release, printable key events (Unicode >= 0x20 and != 0x7F) without Ctrl/Alt/Super/Hyper modifiers in non-password input contexts under `direct_chars`.

#### Scenario: Printable ASCII key press increments direct_chars
- **WHEN** a user presses an unfiltered printable key such as `'a'` without Ctrl/Alt/Super modifiers in a non-password input context
- **THEN** today's `direct_chars` increases by 1

#### Scenario: Control shortcut or non-printable key is ignored
- **WHEN** a user presses `Ctrl+c`, `Return`, or `BackSpace`
- **THEN** `direct_chars` remains unchanged

### Requirement: Password Field Exclusion and No Plaintext Storage
The Fcitx5 bridge SHALL NOT count commits or key events for input contexts with `CapabilityFlag::Password`, and SHALL NEVER persist typed text content to disk.

#### Scenario: Password context typing is excluded
- **WHEN** a focused input context has `CapabilityFlag::Password` set and receives commits or printable key presses
- **THEN** `ime_chars`, `direct_chars`, and `commits` remain unchanged

### Requirement: Atomic 0600 Persistence and D-Bus Query
The Fcitx5 bridge SHALL persist daily aggregate counts atomically with `0600` permissions to `$XDG_DATA_HOME/voiceless/typing_stats.json` (retaining at most 90 days) and expose `GetTypingStats() -> (b, s)` on `dev.voiceless.Fcitx5Bridge1`.

#### Scenario: GetTypingStats returns valid JSON snapshot and persists to disk
- **WHEN** a client calls `GetTypingStats()` on `dev.voiceless.Fcitx5Bridge1`
- **THEN** the bridge returns `(true, json)` containing `version: 1` and daily `ime_chars`/`direct_chars`/`commits` buckets, and writes the same data atomically with `0600` permissions

#### Scenario: Counts from an earlier run are loaded and kept
- **WHEN** Fcitx5 starts with an existing `typing_stats.json`
- **THEN** `GetTypingStats()` reports the stored days and every later flush keeps them

### Requirement: Merged Voice vs Manual Reporting in UI and Summary
`voiceless-ui` SHALL merge manual typing stats (via D-Bus `GetTypingStats` with file fallback and zero fallback when unavailable) into `--summary-json`, `--donut`, and the GPUI Overview tab.

#### Scenario: Summary JSON includes voice and manual totals and voice share
- **WHEN** `voiceless-ui --summary-json` runs with voice history and manual typing stats present
- **THEN** the JSON output includes `manual_today_chars`, `manual_today_ime`, `manual_today_direct`, `manual_week_chars`, `manual_total_chars`, `voice_share_pct`, and a seven-day `spark7_manual` array

#### Scenario: Graceful fallback when Fcitx5 bridge or stats file is absent
- **WHEN** neither the Fcitx5 bridge `GetTypingStats` method nor `typing_stats.json` is available
- **THEN** `voiceless-ui` succeeds with zero manual typing counts and renders existing voice-only views without error
