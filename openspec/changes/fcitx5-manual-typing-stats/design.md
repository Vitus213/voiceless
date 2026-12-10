# Design: Fcitx5 Manual Typing Stats

## Context

`fcitx5-bridge/voiceless-bridge.cpp` runs inside the user's `fcitx5` process (`OnDemand=False`) and exposes `/voiceless` (`dev.voiceless.Fcitx5Bridge1`) on `org.fcitx.Fcitx5`. `voiceless-ui` reads `~/.local/share/voiceless/history.sqlite3` for voice dictation statistics and drives the GPUI Overview tab and the Noctalia top-bar widget and popup panel (`--summary-json`, `--donut`).

## Goals / Non-Goals

**Goals:**
- Count manual text input passing through Fcitx5 without storing any typed text.
- Distinguish input-method commits (`ime_chars`, e.g. Rime Chinese) from direct printable keystrokes (`direct_chars`, e.g. ASCII passthrough).
- Never count Voiceless voice injections twice, and never count password fields.
- Keep `fcitx5-bridge` free of new third-party dependencies (standard C++20 + Fcitx5::Core only).
- Merge manual typing stats into `voiceless-ui` (GPUI Overview, `--summary-json`, `--donut`) and the Noctalia popup panel, degrading to today's voice-only views when the bridge is absent or older.

**Non-Goals:**
- Capturing keystrokes in windows that bypass Fcitx5 entirely (e.g. native Wayland terminals without an input-method client).
- Storing per-keystroke logs, typed text, or per-application text.
- Adding a second daemon or changing the `rust/` headless daemon's SQLite schema.

## Decisions

### 1. Event Interception & Filtering in `fcitx5-bridge`

- **Input-method commits**: watch `EventType::InputContextCommitString` and `EventType::InputContextCommitStringWithCursor` at `EventWatcherPhase::PostInputMethod`.
  - Skip while the `committingFromVoiceless_` guard is set (an RAII guard around `ic->commitString(text)` in `BridgeObject::commitString`, so a Voiceless injection is never manual typing).
  - Skip when `ic->capabilityFlags()` has `CapabilityFlag::Password`.
  - Count UTF-8 code points with `fcitx::utf8::lengthValidated`, the same measure as the voice `character_count` (`str::chars().count()`).
- **Direct printable keys**: watch `EventType::InputContextKeyEvent` at `EventWatcherPhase::PostInputMethod`.
  - Count only key presses the input method did not consume: `!isRelease()` and `!filtered()`. Consumed keys come back as a `CommitString`.
  - Skip password contexts as above.
  - Skip keys whose state has `Ctrl`, `Alt`, `Super`, `Hyper`, `Super2`, `Hyper2` or `Meta`: shortcuts are not typing.
  - Count when `Key::keySymToUnicode(key.sym())` is at least `0x20` and not `0x7F`: printable characters including space, excluding Enter, Tab, BackSpace, Escape, arrows and modifiers.

### 2. Storage Format & Persistence

- Path: `$XDG_DATA_HOME/voiceless/typing_stats.json`, or `$HOME/.local/share/voiceless/typing_stats.json` without `XDG_DATA_HOME`.
- Permissions: the snapshot is written to `typing_stats.json.tmp`, created with mode `0600`, and renamed over the stats file, so no reader sees a wider mode or a half-written file. The directory gets mode `0700` only when the store creates it.
- The store runs on Fcitx5's event loop, so nothing on this path throws: every filesystem call uses the non-throwing overload, and a failed flush is retried on the next one.
- Schema (serialized and parsed by hand, with no external JSON library):
  ```json
  {
    "version": 1,
    "days": {
      "2026-12-08": { "ime_chars": 890, "direct_chars": 350, "commits": 142 }
    }
  }
  ```
- Retention: at most 90 day buckets, the oldest by date being dropped when flushing.
- Flush policy: counts accumulate in memory under the local date and reach disk when a flush is due (at most once every 10 seconds after a change), on `GetTypingStats` when dirty or the file is missing, and when the addon unloads.

### 3. D-Bus Contract Addition

- `GetTypingStats() -> (b ok, s json)` on `dev.voiceless.Fcitx5Bridge1` at `/voiceless`.
  - Returns `(true, <json>)` with the live snapshot, after flushing it when needed.
  - `CommitString`, `SetPreedit`, `ClearPreedit` and `Status` are unchanged.

### 4. `voiceless-ui` & Noctalia Integration

- `data.rs`:
  - `TypingDayStats { ime_chars, direct_chars, commits }` per date.
  - `load_typing_stats()` calls `GetTypingStats` with a 250 ms budget and uses the first non-empty result; otherwise it reads `typing_stats.json`. A missing or malformed source yields an empty map.
  - `merge_typing_stats` folds the map into `StatsSnapshot` (`manual_today_chars`, `manual_today_ime`, `manual_today_direct`, `manual_week_chars`, `manual_total_chars`) and into each `DailyBucket` (`manual_chars`, `manual_ime_chars`, `manual_direct_chars`).
- `--summary-json` adds `manual_today_chars`, `manual_today_ime`, `manual_today_direct`, `manual_week_chars`, `manual_total_chars`, `voice_share_pct` (rounded 0–100 share of voice in today's input, `0` when nothing was input) and `spark7_manual`, the manual counterpart of `spark7`.
- `--donut` renders Voice (`#5EC6A8`) against Manual (`#7AB3F0`) with `"{pct}%"` and `语音占比` in the center when today's manual count is above zero; otherwise it keeps the ASR provider breakdown with today's voice characters and `今日字数`.
- GPUI Overview: with manual data, the first two KPI cards become `今日语音` (voice share, manual total) and `今日手动` (IME count in the badge, direct count in the footer); the streak and total cards do not change. The 7-day manual total stays in `--summary-json` only: three numbers do not fit the footer of a card at its 140 px minimum width. KPI footers wrap instead of running over the card edge.
- Noctalia panel and tooltip: with manual data they add the manual count, the voice share and the IME/direct split, each on a line short enough for the card; without it the existing layout is unchanged.

## Testing

`just bridge-test` runs the live tests against a throwaway Fcitx5 in a private D-Bus session:

- the script seeds `typing_stats.json` with one day, which every `GetTypingStats` call must still report (load and flush);
- with a real locale and `XLOCALEDIR`, the keyboard engine composes a dead key and a letter into one commit, which exercises the input-method commit path Rime uses;
- the private bus has no service files, so it can never activate the desktop's Fcitx5, and the tests refuse to run outside that sandbox.

## Risks / Trade-offs

- **System Fcitx5 C++ ABI**: `libvoiceless-bridge.so` must be compiled against the nixpkgs `fcitx5` that is running. `nix-config` locks the voiceless flake to a remote commit, so the bridge reaches the desktop when that lock moves to a commit with this change and Fcitx5 restarts.
- **Native Wayland apps without an input method**: apps like Tern that do not attach to Fcitx5 do not contribute to the counts.
- **Text injected as keystrokes**: text Voiceless injects with `wtype` reaches an app attached to Fcitx5 as key events, which Fcitx5 cannot tell from typing; it is counted as manual. The `fcitx5` and `clipboard` methods are not.
