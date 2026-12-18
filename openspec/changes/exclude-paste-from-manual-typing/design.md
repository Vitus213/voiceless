# Design: Exclude Paste from Manual Typing Stats

## Context

`fcitx5-bridge/voiceless-bridge.cpp` counts manual typing per local date: `InputContextCommitString` / `InputContextCommitStringWithCursor` at `PostInputMethod` become `ime_chars` and `commits`, and unfiltered printable `InputContextKeyEvent` presses become `direct_chars`. Nothing in those watchers asks how the text came to be, so a paste that shows up as a commit (Fcitx5's clipboard addon, QuickPhrase, or an application inserting clipboard text) is added to `ime_chars` as if the user had typed it. A human Ctrl+V is already invisible to the counts (Ctrl is a shortcut modifier), so today paste is either overcounted or not counted at all, depending on the path it takes.

The counters flow out through three readers that all compute `manual = ime + direct`:
- `rust/src/history/typing_stats.rs` for `/api/stats` (`manual_typing[date]` with `ime_chars`, `direct_chars`, `commits`, `manual_chars`), consumed by `frontend/src/overview.ts`.
- `voiceless-ui/src/data.rs` (`TypingDayStats`, `merge_typing_stats`, `build_summary_json`, `--donut`) and `voiceless-ui/src/app/mod.rs` (Overview KPI cards), with `voiceless-ui/src/api/stats.rs` reading the same shape from the console.
- `voiceless-panel.luau` in Noctalia, which reads `--summary-json`.

## Goals / Non-Goals

**Goals:**
- Manual typing means key-by-key typing: IME commits from typed keys (Rime) and direct printable keys keep counting; pasted text stops inflating them.
- Paste is not lost: a new per-day `paste_chars` sits next to `ime_chars`/`direct_chars`/`commits`, in the file, in `GetTypingStats`, in `/api/stats`, in `--summary-json` and on every surface that shows the manual count.
- Manual totals stay `ime_chars + direct_chars` everywhere, so the voice share compares voice against real typing.
- Additive only: `typing_stats.json` stays `version: 1`, `GetTypingStats` keeps its signature, and a file from an older bridge (no `paste_chars`) loads with zero paste.

**Non-Goals:**
- Deciding, in this change, how the paste is detected: that comes from the research report (see decision 2).
- Classifying text Voiceless delivers itself (`fcitx5`, `clipboard`, `wtype` methods): its Fcitx5 commits are already excluded by the bridge's own guard, and its clipboard and keystroke deliveries are not commits seen by the bridge.
- Counting a Ctrl+V that the application handles itself: the text never passes through Fcitx5, so no addon can see it. `paste_chars` covers pastes and expansions made through Fcitx5 only.- Per-application or per-window paste statistics, or any record of the pasted text.
- Migrating old day buckets: days recorded before this change keep their counts as they are.

## Decisions

### 1. Counter Model: `paste_chars` Is a Fourth Per-Day Counter, Never Part of Manual

- `DayCounts` gains `pasteChars`; `TypingStatsStore` gains `recordPaste(chars)`, which adds to today's bucket exactly like `recordImeCommit` and `recordDirectChar` (dirty flag, 10 s flush, `0600` atomic write, 90-day retention, unload flush).
- `serializeJson` writes `"paste_chars":N` after `commits` in every bucket; `load` reads it with `extractUintField(obj, "paste_chars")`, which already yields `0` for a file without the key.
- `commits` stays the number of input-method commits from typed keys. A paste is not a commit and does not move it.
- Readers keep `manual = ime + direct`:
  - `rust/src/history/typing_stats.rs`: `Counters` gains `paste_chars: i64` (default `0` through the existing `#[serde(default)]`), clamped at `0` like the others; `TypingDayStats` serializes it after `manual_chars`. The existing `manual_chars` computation is untouched.
  - `voiceless-ui/src/data.rs`: `TypingDayStats` gains `paste_chars: i64` (the struct is `#[serde(default)]`), clamped in `typing_days`; `total_chars()` stays `ime + direct`. `merge_typing_stats` fills `snap.paste_today_chars`, `paste_week_chars`, `paste_total_chars` with the same date windows as the manual fields, and `DailyBucket.manual_paste_chars` for every day in range. `build_summary_json` adds `paste_today_chars`, `paste_week_chars`, `paste_total_chars` and `spark7_paste` next to their manual counterparts; `voice_share_pct`, `spark7_manual` and the donut stay computed from `manual_today_chars` only.
  - `voiceless-ui/src/api/stats.rs` needs no logic change: `manual_typing` deserializes through `data::typing_days`, so `paste_chars` arrives with the console payload.
- Windows for `paste_week_chars`/`paste_total_chars` are the same rolling 7-day and all-days windows the manual fields use, so the two sets can be compared line by line.

### 2. Commit Classification by Key-Phase State

**What the research established** (Fcitx5 5.1.23; paths below are in its source tree):
- A commit carries no origin. `CommitStringEvent` holds only `text()` (`src/lib/fcitx/event.h`), and `InputContext::commitString` posts it synchronously through `pushEvent` → `postEvent` (`src/lib/fcitx/inputcontext.cpp`). A commit made inside a key handler is therefore delivered *nested*, before that key's own PostInputMethod phase. `inputMethodEntry(ic)` names the active input method, not the committing addon, so it is no marker either.
- `Instance::postEvent` runs ReservedFirst → PreInputMethod → InputMethod → PostInputMethod → ReservedLast and stops at the first handler that filters, within a phase and across phases (`src/lib/fcitx/instance.cpp`). Handlers within a phase run in registration order; every core handler is registered in the `Instance` constructor, before any addon loads, so a bridge watcher at a phase always runs after the core's.
- Two kinds of commit exist, and they differ in what happens to the carrying key:
  - **Temp-mode commits** (clipboard history, QuickPhrase, Unicode; `TempModeManager` at PreInputMethod in `src/lib/fcitx/tempmodemanager.cpp`): the manager calls `keyEvent.filter()` *first*, then the mode handles the key, and the candidate's `select(ic)` commits (`src/modules/clipboard/clipboardtempmode.cpp`). The key is filtered at PreInputMethod, so neither its press nor anything after reaches InputMethod or PostInputMethod.
  - **Input-method commits** (Rime in `engine->keyEvent` at InputMethod; the keyboard engine's compose, candidate and `commitBuffer` paths in `src/im/keyboard/keyboard.cpp`): the commit is nested too, but only the keys the engine consumes are filtered, and that happens in the same handler; a word-break key commits the buffer and passes on unfiltered.
- A human Ctrl+V (the application pastes) and Voiceless's `wtype` Ctrl+V produce key events only: no commit, and the Ctrl state already keeps them out of `direct_chars`. The pasted text never passes through Fcitx5, so it cannot be counted by any addon.

**Rule.** The bridge cannot see what produced a commit, but it can see whether the key the commit rode on passed the bridge's own InputMethod-phase watcher. Input methods commit inside a key the bridge saw there; temp modes commit inside a key that was filtered before any addon ran. The bridge keeps one pointer:

```cpp
// The context whose key press is in flight and that the input method is
// handling: set at PreInputMethod, cleared unconditionally at InputMethod.
// Compared only, never dereferenced after the dispatch it was set in.
fcitx::InputContext *typingKey_ = nullptr;

// Pure classifier, side-effect free, so the rule is reviewable in one place:
//   Ignored: Voiceless's own commit, or a password context.
//   Typing:  a commit delivered while typingKey_ names this context, i.e.
//            nested in the key the input method is handling (Rime, keyboard
//            compose, word hint).
//   Paste:   a commit delivered with typingKey_ not naming this context. Only
//            a temp mode can produce that: it filtered the key before the
//            bridge's PreInputMethod watcher ran. See Risks for the one other
//            case (a commit outside any key dispatch).
enum class CommitKind { Typing, Paste, Ignored };
CommitKind classifyCommit(bool fromVoiceless, bool password, bool typingKeyForContext);
```

What each key path looks like from the bridge (verified against `Instance::postEvent`, which stops a phase at the first filter and runs handlers in registration order, core first; `EventWatcherPhase::Default` is `PostInputMethod`, and that is where `TempModeManager::checkModeTrigger` filters a mode's trigger key):

| key path | bridge PreInputMethod | bridge InputMethod | bridge PostInputMethod | a commit it makes arrives |
|---|---|---|---|---|
| temp-mode trigger (`Ctrl+;`, `Ctrl+Alt+Shift+U`, `Super+grave`) | runs, sets `typingKey_` | runs (the engine ignores it), **clears `typingKey_`** | filtered by `checkModeTrigger` before the bridge's watcher | none |
| temp-mode selection key (digit, hex digit, Return) | not run (TempModeManager filtered it) | not run | not run | with `typingKey_ == nullptr` → Paste |
| input method consumes the key (Rime, keyboard compose/candidate) | runs, sets `typingKey_` | runs after the engine; the engine's nested commit was delivered here; then **clears `typingKey_`** | not run (filtered) | with `typingKey_ == ic`, inside the engine's handler → Typing |
| key passes through | runs, sets `typingKey_` | runs, clears `typingKey_` | runs, `direct_chars` | none |

1. **PreInputMethod key watcher** (new): on a press, `typingKey_ = ke.inputContext()`. It runs after both core PreInputMethod handlers (`TempModeManager`, which handles a key only while a temp mode is already active; and `togglePreedit` on Ctrl+Alt+P, which resets the context and never commits), so a key that reaches it is one no active temp mode consumed.
2. **InputMethod key watcher** (new): runs after the input method. **Unconditionally** clear `typingKey_`, whether or not the key is filtered. This is what keeps the state clean across a temp mode's trigger: the trigger is filtered at PostInputMethod, so it passes PreInputMethod and InputMethod, and the commit the temp mode makes on the *next* key (a key the bridge never sees) must not find the trigger's context still recorded.
3. **PostInputMethod key watcher** (existing): clear `typingKey_` first thing, before the release/filtered/password early returns, so a key the engine let through also leaves nothing behind.
4. **Commit watchers** (existing, both `CommitString` and `CommitStringWithCursor`), in this order: Voiceless guard → password check → `classifyCommit(guard, password, typingKey_ == ce.inputContext())`. `Typing` adds to `ime_chars` and `commits` as today; `Paste` adds to `paste_chars` only.

**Consequences, stated honestly:**
- `paste_chars` means *text pasted or expanded through Fcitx5*: clipboard-history selections, QuickPhrase expansions (including Return over a typed buffer and the typed-key auto-commit, which are expansions of a stored phrase rather than the typed characters) and Unicode entries. Ctrl+V handled by the application is invisible to Fcitx5 and is counted nowhere; the README says so.
- Keyboard word-hint and compose commits from typed keys stay `ime_chars`, because their key reaches the bridge's watchers.
- Rime stays `ime_chars`: its commit is nested in a key the input method consumed at InputMethod, after the bridge's PreInputMethod watcher recorded the key.

**Tests, within what the sandbox can do.** `scripts/fcitx5-bridge-test.sh` today loads only `keyboard,dbus,dbusfrontend,voiceless-bridge`. The `unicode` addon is in the same Nix closure (`libunicode.so`), depends on core only (clipboard is optional) and is headless, so the script enables it. Its temp mode is a real paste path: the trigger `Ctrl+Alt+Shift+U` is filtered at PostInputMethod by `TempModeManager::checkModeTrigger`, the hex digits are filtered at PreInputMethod, and `Return` commits `commitString(UCS4ToUTF8(value))` inside that key (`src/modules/unicode/unicodetempmode.cpp`). Through `ProcessKeyEvent` (keycode `0`) the live test types the trigger, `4`, `1`, `Return` and expects `paste_chars +1` with `ime_chars`, `direct_chars` and `commits` unchanged. The rest of the suite covers the paths it already reaches: Ctrl+V moves no counter; the dead-key compose commit stays `ime_chars`; Voiceless `CommitString` and `CommitToContext` leave all four counters alone; a password context counts nothing; typing after a Ctrl+V counts again. The clipboard and QuickPhrase addons are not in the sandbox (they need a clipboard connection), so those two temp modes are covered by the manual check in tasks.md section 5. No test-only D-Bus method is added to the bridge.

| `fromVoiceless` | `password` | `typingKeyForContext` | kind |
|---|---|---|---|
| true | any | any | `Ignored` |
| false | true | any | `Ignored` |
| false | false | true | `Typing` |
| false | false | false | `Paste` |

Why the rule holds: `postEvent` is synchronous, so an input method's commit is delivered inside the engine's own handler at InputMethod, after the bridge's PreInputMethod watcher recorded the key and before the bridge's InputMethod watcher clears it: `typingKey_ == ic`. A temp mode's commit is delivered inside a key that never reached the bridge (filtered at PreInputMethod by `TempModeManager`), and the trigger key that opened the mode passed through InputMethod and cleared the pointer, so the commit finds `typingKey_ == nullptr`. Because the InputMethod-phase clear is unconditional, no key path leaves the pointer set after its dispatch: a consumed key is filtered and skips PostInputMethod, which is exactly why the clear lives at InputMethod and not only at PostInputMethod.

### 3. Surfaces Show Paste as Its Own Number

- **GPUI Overview** (`voiceless-ui/src/app/mod.rs`, KPI cards): the manual card (`kpi-week` slot, titled `今日手动`) gains a third footer line `粘贴 N 字` / `Paste N` when `paste_today_chars > 0`; its main number stays `manual_today_chars`. The `今日语音` card, the voice share badge and the inline chart (`manual_today_chars` against `today_chars`) are unchanged.
- **`--summary-json`**: `paste_today_chars`, `paste_week_chars`, `paste_total_chars`, `spark7_paste` (7 entries, `0` without data). Noctalia reads `paste_today_chars`; the panel's `stats` column adds `粘贴 N 字` under the `输入法 · 直出` line, only when it is above zero, so a panel fed by an older `--summary-json` renders exactly as before.
- **`--donut`**: unchanged. It is voice against key-by-key manual typing.
- **Web console Overview** (`frontend/src/overview.ts`): the today card adds `粘贴（主机时区）` / `Paste (host time zone)` after the manual readout, `—` when the day has no bucket, `0 字` when the bucket exists without paste. `manual_typing[date].manual_chars` from `/api/stats` is already `ime + direct`.

### 4. Documentation Wording

`README.md`, `docs/architecture.md`, `docs/architecture.zh.md` and the `CHANGELOG.md` entry state: manual typing counts key-by-key typing only; text pasted or expanded through Fcitx5 (clipboard history, QuickPhrase, Unicode) is counted separately as `paste_chars`; manual totals exclude it; a Ctrl+V that the application handles itself never passes through Fcitx5 and is counted nowhere; older files load with zero paste.

## Testing

`just bridge-test` (live, private D-Bus session, keycode `0` through `ProcessKeyEvent`; the throwaway Fcitx5 additionally enables the `unicode` addon):
- the seeded day `2000-01-01` gains `"paste_chars":5`, and `counts_of` returns a 4-tuple so every `GetTypingStats` check also proves the seeded paste count survives load and flush;
- the Unicode temp mode (`Ctrl+Alt+Shift+U`, `4`, `1`, `Return`) commits `"A"` and moves only `paste_chars`, by 1;
- Ctrl+V (press and release of `v` with the Ctrl state) moves none of the four counters;
- the existing `input_method_commit_counts_as_manual_typing` (dead key + letter through the keyboard engine) must keep passing: a real input-method commit from typed keys stays `ime_chars` and `commits`, and moves neither `paste_chars` nor `direct_chars`;
- Voiceless `CommitString` and `CommitToContext` leave `ime_chars`, `direct_chars`, `commits` and `paste_chars` unchanged;
- a password context counts nothing for keys, temp-mode commits or Voiceless commits;
- a printable key typed after the Ctrl+V still counts under `direct_chars`.

The clipboard-history and QuickPhrase temp modes are verified by the manual check in tasks.md section 5 with a real desktop Fcitx5; the rule itself is pinned by the classifier truth table above.

`just test`: `rust/src/history/typing_stats.rs` unit tests (file with `paste_chars`, file without it, negative clamp) and `rust/tests/console.rs` `stats_endpoint_reports_daily_totals_streaks_breakdowns_and_manual_typing` (the seeded bucket gains `paste_chars`, the response must echo it and keep `manual_chars: 1000`).

`just ui-test`: `data.rs` parse/merge tests for `paste_chars` and the zero default; `app/mod.rs` `typing_stats_json_parses_and_merges_into_summary_json` extended with the new summary keys and a GPUI test that the manual KPI card renders the paste line and keeps its number equal to `manual_today_ime + manual_today_direct`.

`just e2e`: `frontend/e2e/overview.spec.ts` seeds `paste_chars` in `typing_stats.json` and asserts the paste readout and that the manual readout stays `4 字`.

## Risks / Trade-offs

- **`paste_chars` is not every paste on the desktop.** A Ctrl+V the application handles itself, and Voiceless's own `clipboard` delivery, never pass through Fcitx5; they are counted nowhere. The docs say this instead of implying the counter is complete.
- **QuickPhrase over a typed buffer counts as paste.** Return over typed characters and the typed-key auto-commit commit a stored phrase expansion, which is not the typed text; by the rule they are temp-mode commits and land in `paste_chars`. This is a deliberate choice, stated in the README.
- **A commit outside any key dispatch** (an asynchronous engine replying later) and a temp-mode commit both arrive with `typingKey_` not naming the context, so the rule classifies both as paste. No input method shipped with Fcitx5 commits asynchronously: Rime and the keyboard engine commit inside their key handler. This is accepted deliberately: the other default (typing) would put every temp-mode paste back into `ime_chars`, which is the defect this change fixes. The manual check in tasks.md section 5 runs with Rime specifically to catch an asynchronous IME before release.
- **State that could survive a key.** The pointer is cleared at InputMethod unconditionally and at PostInputMethod first thing, so no key path leaves it set: a consumed key is filtered and skips PostInputMethod, which is why the clear must not live only there. Clipboard `PastePrimaryKey` (default unbound) commits from the Default phase of a key that reached InputMethod, so it is classified as typing; rare, unbound by default, documented.
- **A second addon that filters keys at PreInputMethod and then commits** would be classified like a temp mode (paste). No such addon ships with Fcitx5; if one appears, this is the place to look.
- **A keyboard-layout translation (custom xkb layout when the input method's layout differs from the group default) is committed by core at the ReservedLast phase, after the bridge's PostInputMethod clear, so it counts as `paste_chars`. Rare; documented, not handled.**
- **Existing history keeps its old meaning.** Days recorded before this change may contain paste inside `ime_chars`; they are left as recorded.
- **Noctalia plugin lives outside this repository** (`~/nix-config/.../noctalia/plugins/desktop/`), as in the previous change; its update and the `noctalia.service` reload are a deployment step, not part of `just` recipes.
