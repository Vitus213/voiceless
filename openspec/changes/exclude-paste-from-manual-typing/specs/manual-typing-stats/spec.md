# Spec Delta

## MODIFIED Requirements

### Requirement: Manual IME Commit Counting
The Fcitx5 bridge SHALL count UTF-8 characters committed by manual input methods (e.g. Rime) from keys the user typed into non-password input contexts and accumulate them under the current local date's `ime_chars` and `commits` counters. A commit that carries pasted text SHALL NOT be counted here (see "Pasted Text Is Counted Separately").

#### Scenario: Manual IME commit increments ime_chars and commits
- **WHEN** an input method commits `"你好世界"` after the user typed its keys into a focused non-password input context
- **THEN** today's `ime_chars` increases by 4 and `commits` increases by 1

#### Scenario: Paste through the input method does not count as manual typing
- **WHEN** a multi-character string reaches the focused non-password input context through a paste made by Fcitx5 (a clipboard-history selection, a QuickPhrase expansion or a Unicode entry) instead of keys typed one by one
- **THEN** `ime_chars`, `direct_chars` and `commits` remain unchanged and today's `paste_chars` increases by the number of pasted UTF-8 characters

#### Scenario: Application paste is invisible to the bridge
- **WHEN** the user presses `Ctrl+V` and the application inserts the clipboard text itself
- **THEN** no counter changes: the paste never passes through Fcitx5, and the `Ctrl+v` key events are shortcut chords

### Requirement: Voiceless Self-Commit Exclusion
The Fcitx5 bridge SHALL NOT count text committed through its own `dev.voiceless.Fcitx5Bridge1.CommitString` or `CommitToContext` D-Bus methods as manual typing or as paste.

#### Scenario: Voice dictation commit does not increment manual stats
- **WHEN** Voiceless invokes `CommitString("语音测试")` on `dev.voiceless.Fcitx5Bridge1`
- **THEN** `ime_chars`, `direct_chars`, `commits` and `paste_chars` remain unchanged

### Requirement: Direct Printable Key Counting
The Fcitx5 bridge SHALL count unfiltered, non-release, printable key events (Unicode >= 0x20 and != 0x7F) without Ctrl/Alt/Super/Hyper modifiers in non-password input contexts under `direct_chars`.

#### Scenario: Printable ASCII key press increments direct_chars
- **WHEN** a user presses an unfiltered printable key such as `'a'` without Ctrl/Alt/Super modifiers in a non-password input context
- **THEN** today's `direct_chars` increases by 1

#### Scenario: Control shortcut or non-printable key is ignored
- **WHEN** a user presses `Ctrl+c`, `Return`, or `BackSpace`
- **THEN** `direct_chars` remains unchanged

#### Scenario: Typing after a paste counts again
- **WHEN** the user presses an unfiltered printable key in a non-password input context after a paste into the same field
- **THEN** that key counts under `direct_chars` exactly as it would without the earlier paste

### Requirement: Password Field Exclusion and No Plaintext Storage
The Fcitx5 bridge SHALL NOT count commits or key events for input contexts with `CapabilityFlag::Password`, SHALL NOT count pasted text for such contexts, and SHALL NEVER persist typed or pasted text content to disk.

#### Scenario: Password context typing is excluded
- **WHEN** a focused input context has `CapabilityFlag::Password` set and receives commits or printable key presses
- **THEN** `ime_chars`, `direct_chars`, and `commits` remain unchanged

#### Scenario: Paste into a password context is excluded
- **WHEN** text is pasted into a focused input context that has `CapabilityFlag::Password` set
- **THEN** `paste_chars` remains unchanged

#### Scenario: An input-method commit from typed keys is still typing
- **WHEN** an input method such as Rime commits a string the user composed with typed keys, or the keyboard engine commits a composed or word-hint candidate
- **THEN** the commit counts under `ime_chars` and `commits`, and `paste_chars` remains unchanged

### Requirement: Atomic 0600 Persistence and D-Bus Query
The Fcitx5 bridge SHALL persist daily aggregate counts atomically with `0600` permissions to `$XDG_DATA_HOME/voiceless/typing_stats.json` (retaining at most 90 days) and expose `GetTypingStats() -> (b, s)` on `dev.voiceless.Fcitx5Bridge1`. Each day bucket SHALL carry `ime_chars`, `direct_chars`, `commits` and `paste_chars`, and a file or snapshot without `paste_chars` SHALL be read as `paste_chars: 0`.

#### Scenario: GetTypingStats returns valid JSON snapshot and persists to disk
- **WHEN** a client calls `GetTypingStats()` on `dev.voiceless.Fcitx5Bridge1`
- **THEN** the bridge returns `(true, json)` containing `version: 1` and daily `ime_chars`/`direct_chars`/`commits`/`paste_chars` buckets, and writes the same data atomically with `0600` permissions

#### Scenario: Counts from an earlier run are loaded and kept
- **WHEN** Fcitx5 starts with an existing `typing_stats.json`
- **THEN** `GetTypingStats()` reports the stored days, with `paste_chars` read as `0` for days written before the counter existed, and every later flush keeps them

### Requirement: Merged Voice vs Manual Reporting in UI and Summary
`voiceless-ui` SHALL merge the Fcitx5 typing stats (via D-Bus `GetTypingStats` with file fallback and zero fallback when unavailable) into `--summary-json`, `--donut`, and the GPUI Overview tab. Every manual total SHALL be computed from `ime_chars + direct_chars` only; `paste_chars` SHALL be reported as its own number and SHALL NOT enter the voice share or the donut.

#### Scenario: Summary JSON includes voice and manual totals and voice share
- **WHEN** `voiceless-ui --summary-json` runs with voice history and manual typing stats present
- **THEN** the JSON output includes `manual_today_chars`, `manual_today_ime`, `manual_today_direct`, `manual_week_chars`, `manual_total_chars`, `voice_share_pct`, and a seven-day `spark7_manual` array, where every manual total equals the sum of `ime_chars` and `direct_chars` only

#### Scenario: Summary JSON reports paste as its own number
- **WHEN** `voiceless-ui --summary-json` runs with typing stats whose today bucket has `paste_chars` above zero
- **THEN** the JSON output includes `paste_today_chars`, `paste_week_chars`, `paste_total_chars` and a seven-day `spark7_paste` array, while `manual_today_chars`, `voice_share_pct` and `spark7_manual` keep the values they would have with `paste_chars: 0`

#### Scenario: Stats without paste_chars load with zero paste
- **WHEN** the typing stats come from a bridge or a `typing_stats.json` without `paste_chars`
- **THEN** `voiceless-ui` reports `paste_today_chars`, `paste_week_chars` and `paste_total_chars` as `0` and every manual field keeps its previous value

#### Scenario: Graceful fallback when Fcitx5 bridge or stats file is absent
- **WHEN** neither the Fcitx5 bridge `GetTypingStats` method nor `typing_stats.json` is available
- **THEN** `voiceless-ui` succeeds with zero manual and zero paste counts and renders existing voice-only views without error

## ADDED Requirements

### Requirement: Pasted Text Is Counted Separately
The Fcitx5 bridge SHALL count UTF-8 characters of text that a paste through Fcitx5 (its clipboard history, QuickPhrase or Unicode) commits into a non-password input context under the current local date's `paste_chars`, SHALL NOT add them to `ime_chars`, `direct_chars` or `commits`, and SHALL keep only the count, never the text.

#### Scenario: Pasting a passage counts it as paste only
- **WHEN** the user selects a 500-character entry from Fcitx5's clipboard history into a focused non-password input context
- **THEN** today's `paste_chars` increases by 500 and `ime_chars`, `direct_chars` and `commits` remain unchanged

#### Scenario: Each paste is counted once
- **WHEN** one paste through Fcitx5 reaches the focused input context
- **THEN** `paste_chars` increases by the length of that paste exactly once, whichever of the bridge's event paths observe it

### Requirement: Paste Count in Web Console and Panel
The web console's `/api/stats` SHALL report `paste_chars` for each day next to the manual counters with `manual_chars` equal to `ime_chars + direct_chars`, and the web console Overview, the GPUI Overview and the Noctalia panel SHALL each show today's paste count as its own number apart from the manual count.

#### Scenario: Web console API and Overview show paste apart from manual
- **WHEN** `/api/stats` is requested on a day whose `typing_stats.json` bucket has `ime_chars`, `direct_chars` and `paste_chars`
- **THEN** the day's `manual_typing` entry has `manual_chars` equal to `ime_chars + direct_chars` and `paste_chars` equal to the pasted characters, and the Overview's today card lists the paste count under the manual count

#### Scenario: GPUI Overview shows paste apart from manual
- **WHEN** the GPUI Overview renders with a typing snapshot whose today bucket has `paste_chars` above zero
- **THEN** the manual KPI card shows today's paste count as its own line and its manual number stays `manual_today_ime + manual_today_direct`

#### Scenario: Noctalia panel shows paste apart from manual
- **WHEN** the Noctalia panel renders `--summary-json` output with `paste_today_chars` above zero
- **THEN** the panel shows today's paste count on its own line and the manual line and voice share are unchanged
