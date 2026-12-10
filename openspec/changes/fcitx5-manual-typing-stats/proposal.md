# Proposal

## Why

Voiceless records only voice-dictated characters, so there is no way to see how much of a day's text input came from voice and how much from the keyboard. The `voiceless-fcitx5-bridge` addon already runs inside the user's Fcitx5, so it can count manual typing as per-day totals, without a key logger, a new service, or keeping any typed text.

## What Changes

- **Fcitx5 bridge (`fcitx5-bridge/`)**:
  - Count input-method commits as `ime_chars` and printable keys the input method passes through as `direct_chars`; never count the bridge's own commits (Voiceless injections), password fields, or keys with Ctrl, Alt, Super or Hyper.
  - Keep per-day counts (`ime_chars`, `direct_chars`, `commits`) and write them atomically with mode `0600` to `$XDG_DATA_HOME/voiceless/typing_stats.json`, at most 90 days.
  - Add `GetTypingStats() -> (b, s)` to `dev.voiceless.Fcitx5Bridge1`, returning the counts as JSON.
- **Voiceless UI & CLI summary (`voiceless-ui/`)**:
  - Load the counts through `GetTypingStats`, falling back to `typing_stats.json`, and to zero counts when neither exists.
  - Extend `--summary-json` with `manual_today_chars`, `manual_today_ime`, `manual_today_direct`, `manual_week_chars`, `manual_total_chars`, `voice_share_pct` and `spark7_manual`.
  - With manual data, render `--donut` as Voice against Manual and turn the first two GPUI Overview KPI cards into a Voice vs Manual comparison; without it, keep the ASR provider breakdown and today's voice KPIs.
- **Noctalia top-bar widget and popup panel**:
  - With manual data, add today's manual count, the voice share and the IME/direct split to the tooltip and the panel.

## Capabilities

### New Capabilities

- `manual-typing-stats`: Per-day manual typing counts captured by the Fcitx5 bridge, kept without any typed text, served through D-Bus or `typing_stats.json`, and shown next to the voice dictation statistics in `voiceless-ui` and the Noctalia panel.

### Modified Capabilities

- None.

## Impact

- `fcitx5-bridge/voiceless-bridge.cpp`: event watchers, the per-day store, atomic `0600` persistence and `GetTypingStats`; no new C++ dependencies.
- `scripts/fcitx5-bridge-test.sh`, `rust/tests/fcitx5_bridge_live.rs`: live tests for both counting paths, the exclusions, the reload of an existing file and its permissions; the private D-Bus session can no longer activate the desktop's Fcitx5.
- `voiceless-ui/src/data.rs`, `voiceless-ui/src/main.rs`: the loader, the merged summary JSON, the Voice vs Manual donut and KPI cards, with tests.
- `voiceless-panel.luau`, `voiceless.luau` (Noctalia plugins): the manual count, voice share and IME/direct split.
- `README.md`, `docs/architecture.md`, `docs/architecture.zh.md`, `CHANGELOG.md`: the new D-Bus method and the typing statistics.
