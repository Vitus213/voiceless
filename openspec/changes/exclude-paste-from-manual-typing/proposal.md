# Proposal

## Why

The manual typing counters treat every text that reaches an input field through Fcitx5 as typed by hand, so pasting a long passage inflates "manual" exactly like typing it key by key. The user wants manual input to mean key-by-key typing only; pasted text is still worth seeing, but as its own number next to the manual counts, so voice can be compared against real typing.

## What Changes

- **Fcitx5 bridge (`fcitx5-bridge/`)**:
  - Count as manual typing only what arrives key by key: input-method commits produced from typed keys (e.g. Rime) still add to `ime_chars` and `commits`, and printable keys the input method passes through still add to `direct_chars`.
  - Count text that reaches the field through Fcitx5's clipboard history, QuickPhrase or Unicode (a paste or phrase expansion committed by Fcitx5) instead under a new per-day counter `paste_chars`, next to `ime_chars`, `direct_chars` and `commits` in `$XDG_DATA_HOME/voiceless/typing_stats.json` and in the `GetTypingStats` JSON. Paste is never dropped silently and never counted twice. A Ctrl+V the application handles itself never passes through Fcitx5 and is counted nowhere.
  - Keep every existing exclusion (the bridge's own Voiceless commits, password fields, Ctrl/Alt/Super/Hyper shortcut chords); a paste into a password field is counted nowhere.
- **Console and summary (`rust/`, `voiceless-ui/`)**:
  - Read `paste_chars` with the typing counts and expose it as its own number in `/api/stats` (`manual_typing[<date>].paste_chars`), `voiceless-ui --summary-json` (`paste_today_chars`, `paste_week_chars`, `paste_total_chars`, `spark7_paste`) and the snapshot the GPUI Overview renders.
  - Manual totals (`manual_chars`, `manual_today_chars`, `manual_week_chars`, `manual_total_chars`, `spark7_manual`, `voice_share_pct`) stay the sum of `ime_chars + direct_chars`: they are computed without paste. Files written by an older bridge without `paste_chars` load as zero paste.
- **Surfaces**:
  - GPUI Overview and the Noctalia panel show today's paste count as its own line; the Voice vs Manual donut and the voice share stay voice against key-by-key typing.
  - Web console Overview shows the paste count under today's manual count.
- **Docs**: `README.md`, `docs/architecture.md`, `docs/architecture.zh.md`, `docs/console-api.md` and `CHANGELOG.md` describe the new counter, what "manual" now means, and which pastes Fcitx5 can see.

## Capabilities

### New Capabilities

- None.

### Modified Capabilities

- `manual-typing-stats`: manual typing counts mean key-by-key typing; text pasted or expanded through Fcitx5 is kept in a separate per-day `paste_chars` counter that is served and displayed on its own, and every manual total excludes it.

## Impact

- `fcitx5-bridge/voiceless-bridge.cpp`: the typing-statistics header comment, `DayCounts`, `TypingStatsStore` (load, serialize, a paste recorder), the commit watchers, a new PreInputMethod and InputMethod key watcher that record which context's key is in flight, and the pure commit classifier (see design.md).
- `scripts/fcitx5-bridge-test.sh`, `rust/tests/fcitx5_bridge_live.rs`: the seeded day gains `paste_chars`; live tests drive a paste and typed keys through the D-Bus frontend and check which counters move.
- `rust/src/history/typing_stats.rs`, `rust/src/console/library.rs`, `rust/tests/console.rs`: `TypingDayStats.paste_chars`, its default for older files, and the `/api/stats` contract.
- `voiceless-ui/src/data.rs`, `voiceless-ui/src/api/stats.rs`, `voiceless-ui/src/app/mod.rs`: `TypingDayStats.paste_chars`, `DailyBucket.manual_paste_chars`, the `StatsSnapshot` paste fields, `build_summary_json`, the Overview KPI cards.
- `frontend/src/overview.ts`, `frontend/src/strings.en.json`, `frontend/e2e/overview.spec.ts`: the paste readout and its string.
- Noctalia plugins `voiceless-panel.luau` (and `voiceless.luau` if it shows the manual split): one more line for today's paste.
- No new dependencies. The `GetTypingStats` signature and the `typing_stats.json` shape stay additive: `version` stays `1`, and readers treat a missing `paste_chars` as `0`.
