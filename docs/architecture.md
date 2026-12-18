# Voiceless architecture

This document describes how the `voiceless` binary is put together: the
process model, the realtime session pipeline and its invariants, the ASR
backends, text processing and injection, the resident daemon, the web
console, persistence, the model supply chain, quality gates and packaging.
It is the reference for anyone changing the code; the user-facing contract
(commands, configuration keys, console pages) lives in
[`README.md`](../README.md), and the console's HTTP API in
[`console-api.md`](console-api.md). 中文版见
[`architecture.zh.md`](architecture.zh.md).

Module-level details are in the Rust source itself: every module starts
with a `//!` comment that states its purpose and guarantees, and
`cargo doc --no-deps --document-private-items` renders them.

## 1. Design constraints

- **One native binary.** No Python runtime, no desktop shell. Everything a
  session needs (capture, transport, text processing, injection, history)
  is linked into `voiceless`; the only subprocesses are `pw-record`,
  `wtype`/`wl-copy`/`xdotool` for injection, `pw-play` for cues and
  `nvidia-smi` for diagnostics.
- **User data stays in the user's XDG directories**, never in the Nix
  store. Model weights are downloaded on demand and verified; they are not
  part of the repository or the package.
- **Stable identifiers.** CLI commands and flags, TOML keys, JSON event
  fields, model ids and D-Bus names are not translated and not renamed
  silently. Unknown config keys and removed legacy values are errors.
- **Explicit failure.** A backend that cannot open fails the session (or
  falls back once, loudly, to `[asr] fallback_backend`). Audio is never
  dropped or reordered; a full queue fails the session instead.
- **One injection per session, never on cancel.** The final text is typed
  at most once, and a cancelled session types nothing, not even the partial
  text that was already recognized.
- **Old `type4me-linux` directories are never read, moved or deleted.**

## 2. Process model

Voiceless runs in three shapes that share one session implementation:

| Shape | Entry | Control source | Output |
| --- | --- | --- | --- |
| One-shot CLI | `voiceless stream` | SIGINT (first: stop, second: cancel), SIGTERM (cancel), end of capture | stdout/stderr, or JSON lines with `--json`; exit code 0 / 1 / 130 (cancelled) |
| Resident daemon | `voiceless daemon` (systemd user unit from the Home Manager module) | D-Bus `dev.voiceless.Daemon`, evdev push-to-talk key, portal `GlobalShortcuts`, web console | `Event` D-Bus signals (same JSON lines), console SSE, overlay |
| Batch | `voiceless transcribe <wav>`, `voiceless record --seconds N` | none | text, optional injection, history row |

The daemon holds an exclusive lock on its data directory. `voiceless stream`
uses that daemon when it shares the directory and has no explicit `--config`
or `--backend`. The CLI subscribes to events before starting, follows the
ID the daemon returns, and sends stop or cancel for that ID. An explicit
standalone session can start when it can acquire the directory lock.
Realtime and batch recording also share a capture lock.

## 3. Module map (`rust/src`)

| Layer | Modules | Responsibility |
| --- | --- | --- |
| Entry | `main.rs`, `lib.rs` | clap command tree, exit codes, crate docs |
| Session core | `coordinator.rs`, `session.rs`, `capture.rs`, `stream.rs`, `engine.rs` | `run_session` (the only side-effect boundary), transcript accumulator, `pw-record` capture with `WavRecorder`, backend selection and fallback, injection methods, warm engine handle |
| Streaming backends | `realtime.rs`, `doubao.rs`, `local_asr.rs`, `offline_asr.rs`, `gguf_asr.rs` | DashScope realtime WebSocket, Volcengine Doubao binary protocol, Sherpa-ONNX online Paraformer, VAD-segmented offline decoders (Sherpa offline or transcribe.cpp GGUF) |
| Audio input | `wav.rs`, `capture.rs` | RIFF chunks, PCM capture, sample conversion and recording headers |
| Batch | `batch.rs`, `batch_cmd.rs` | Batch format rules, DashScope multimodal batch, Sherpa SenseVoice |
| Text | `text.rs`, `processing.rs`, `modes.rs` | `[text]` cleanup, LLM modes over OpenAI-compatible or Ollama APIs, mode repository |
| Daemon and desktop | `daemon.rs`, `ctl.rs`, `hotkey.rs`, `media.rs`, `fcitx5.rs`, `doctor.rs` | gateway state machine, D-Bus interface, hotkey gesture machine, portal shortcut, MPRIS pause and cues, Fcitx5 bridge client with ordered preedit, dependency checks |
| HTTP | `console/` | Loopback, token and origin checks, SSE, masked settings, JSON responses and ranged audio delivery |
| Configuration | `config.rs`, `config/store.rs` | TOML validation, file permissions, writer lock, revision checks, field conflicts and engine reload decisions for CLI, daemon and HTTP callers |
| Storage | `history.rs`, `history/`, `models.rs` | SQLite history and revisions (schema v4), filtering, retention, export and verified model installs |
| Quality gates | `benchmark.rs`, `benchmark_cmd.rs`, `latency.rs`, `latency_cmd.rs` | CER replay against the corpus, stage-timestamped latency trials, thresholds and versioned reports |
| CLI adapters | `model_cmd.rs`, `mode_cmd.rs`, `history_cmd.rs` | thin wrappers that print tables or `--json` |

Keep transport code at the edges. For example, an HTTP handler masks secrets
and maps a conflict to 409. The configuration store compares fields against a
shared immutable revision and writes a validated change under the writer lock.
The daemon decides when to activate it. The model loader resolves and verifies
files and constructs decoders. Session and job owners control leases, priority
and cancellation. Replays reuse model weights with a fresh recognition stream.

Outside the crate: `fcitx5-bridge/` (C++ Fcitx5 addon), `contrib/eww-overlay/`
(overlay driven by `voiceless ctl watch`), `nix/` (Home Manager module,
bridge package), `scripts/asr_benchmark/` (corpus and TTS generation).

## 4. The realtime session

`coordinator::run_session` owns one session end to end. It is generic over
six traits so the CLI, the daemon and the tests share the same code:

| Trait | Production implementation | Test fake |
| --- | --- | --- |
| `AudioCapture` | `stream::PwCapture` (`pw-record --raw`, 16 kHz mono PCM16, 32 ms chunks), wrapped in `capture::WavRecorder` when audio retention is on | scripted chunk sequences |
| `BackendTransport` | one of the backends in section 5 | scripted `RealtimeEvent`s, blocking sends |
| `TextProcessor` | `stream::PipelineProcessor` (`[text]` cleanup, then the mode's LLM call) | identity / failing processor |
| `TextInjector` | `stream::ConfiguredInjector` | recording injector |
| `HistoryRecorder` | `stream::SqliteHistory` | in-memory list |
| `EventSink` | stdout/JSON sink, daemon broadcast sink, optionally wrapped in `fcitx5::PreeditSink` | collected events |

### 4.1 Lifecycle

```mermaid
flowchart LR
    R[ready gate<br/>backend connects] --> C[pw-record capture]
    C --> Q[bounded queue<br/>16 x 32 ms]
    Q --> S[transport.send_audio<br/>500 ms deadline]
    S --> T[transcript accumulator]
    T --> E[events: partial / confirmed / level]
    Stop[Stop or EOF] --> F[flush: tail frame -> finish -> final]
    F --> X[text cleanup + mode processing]
    X --> I[inject once]
    I --> H[history row + WAV]
```

1. **Ready gate.** The transport connects and authenticates before capture
   exists (`DEFAULT_READY_TIMEOUT` 5 s). A missing API key or a broken
   model never produces audio.
2. **Capture.** `pw-record` streams raw PCM16; chunks enter a queue of 16
   slots. The coordinator also publishes an RMS level event at most every
   66 ms when a live UI asked for it.
3. **Send.** Each chunk must be accepted by the backend within
   `DEFAULT_SEND_DEADLINE` (500 ms). A full queue or a missed deadline fails
   the session; nothing is dropped or reordered.
4. **Transcript.** `session::RecognitionSession` folds backend events into
   a `TranscriptSnapshot` (`authoritative_text`, `partial_text`,
   `confirmed_segments`, `is_final`) and decides which updates are worth an
   event.
5. **Stop.** Stop accepting chunks, signal `pw-record`, drain queued audio and
   the aligned tail in order, submit `finish` once, and wait for the final
   event before processing text, injecting at most once, and writing history.
   The shared flush deadline defaults to 2 s. Local offline uses 20 s for
   capture shutdown, audio drain and finish submission. Its final-event wait
   then ends on the worker's result, error, channel closure or cancellation.
   Empty text completes with a warning and no injection.
6. **Cancel.** Second SIGINT, SIGTERM or daemon `Cancel`: capture and
   backend are aborted, a `cancelled` event is published, and nothing is
   processed, injected or recorded. The partial WAV is deleted.

### 4.2 Events

The sink receives `OutputEvent`s; the JSON sink prints one object per line
with a `type` field: `ready`, `level` (`rms`), `transcript`
(`transcript` snapshot), `finalized` (`injection` result or `null`),
`warning`, `error`, `cancelled`, `completed`. The daemon adds
`state`, `session` (metrics) and `log` lines. `voiceless ctl watch`, the
overlay and the console all consume this schema, so a new event type must
be added to the README table and `docs/console-api.md`.

### 4.3 Audio retention

`WavRecorder<C>` decorates any `AudioCapture`: it mirrors every chunk into
`<data>/audio/<id>.wav.partial`, finalizes the RIFF header and renames on
success, and deletes the partial file on cancel, failure, empty text or
drop. A mirror failure only disables saving for that session. The history
row stores `audio_path` and `duration_seconds`; deleting the row deletes
the file.

## 5. Backends

| `streaming_backend` | Module | Reads | Model | Partial / confirmed |
| --- | --- | --- | --- | --- |
| `cloud-realtime` (default) | `realtime.rs` | `[cloud] api_key`, `realtime_endpoint`, `realtime_model` | DashScope `qwen3-asr-flash-realtime` | server deltas / server commits |
| `doubao-realtime` | `doubao.rs` | `[doubao]` (`api_key` or `app_key`+`access_key`, `resource_id`, ITN/punctuation/DDC flags, hotwords) | Volcengine Seed ASR bigmodel | per-utterance results; optional second-pass `enable_nonstream` |
| `local-streaming` | `local_asr.rs` | `[asr] local_model_dir` or the managed model | Sherpa-ONNX `streaming-paraformer-bilingual-zh-en` | online recognizer partials / endpoint-detected finals |
| `local-offline` | `offline_asr.rs` (+ `gguf_asr.rs` with the `transcribe` feature) | `[local] model`, `provider`, `num_threads`, `partial_interval_ms`, `max_segment_seconds`, hotwords | `qwen3-asr-1.7b-gguf` / `qwen3-asr-0.6b-gguf` on CPU or CUDA via transcribe.cpp, or `qwen3-asr-0.6b-int8` / `sense-voice-int8` on CPU via Sherpa-ONNX | re-decoded open segment every `partial_interval_ms` / final decode of each VAD-closed segment |

Both cloud backends share the bounded WebSocket queues and workers in `cloud_socket.rs`.
Each protocol owns its handshake, readiness and codec. Cancellation closes admission
immediately, discards incomplete audio and drains accepted frames before closing the socket.

Batch (`[asr] batch_backend`): `cloud` uses the DashScope multimodal API,
`local` uses Sherpa-ONNX SenseVoice. `transcribe` and `record` share
`batch.rs`.

Batch commands and benchmarks accept 16 kHz mono PCM16. Extra WAV chunks
are skipped when reading samples. Local batch recognition holds the complete
float input. Cloud batch sends the original file, including metadata, and
keeps one encoded request for retries. File imports and history previews use
the same RIFF reader but require complete frames. Imports can also mix
channels and resample audio.

### 5.1 Fallback

`stream::run_with_env` opens the primary backend; if that fails and
`[asr] fallback_backend` names a different backend, it emits a `warning`
event and opens the fallback once. Missing-model errors are reported as an
`error` event followed by `completed` with exit code 1, so JSON consumers
and overlays see them; configuration errors abort the command. Backends
never fall back internally.

### 5.2 `local-offline` in detail

Silero VAD (512-sample windows) splits the stream at pauses. Ten windows
of pre-roll are kept so the first syllable is not clipped. Every closed
segment is decoded once and published as confirmed text; the open segment
is re-decoded every `partial_interval_ms` for the live partial. A segment
longer than `max_segment_seconds` (default 30 s for GGUF, 15 s for Sherpa)
is force-closed. Decoding runs on a dedicated worker thread so a slow
decode never stalls capture; audio queued meanwhile is coalesced before the
next partial. Context-aware decoders receive the last 120 characters of
confirmed text to keep segments coherent. `[text] hotwords` are merged
into the recognizer's hotword list for models that support biasing.
The merge indexes incoming keys only for the duration of the operation. New
terms keep their input order. Scoped replacements update the first matching
entry in place, while imports preserve it and report conflicts.

### 5.3 Warm engine

The daemon lends `engine::WarmEngine` to each session through `stream::SessionEnv`.
Live sessions, history replay and media jobs can share verified primary or
preview weights. Selection checks model and requested device, thread count
for Sherpa and hotwords for Sherpa Qwen. GGUF dictionaries share a single
native session. The loading worker validates new words with silence before
activation. Each decoder keeps its own vocabulary and clears its prompt after
each segment. A fixed language requires a new recognizer. Each session creates
its own voice activity detector.

Applying a saved revision updates segmentation and model leases. Compatible
decoders stay resident. A forced reload verifies and loads every required
model again. The previous engine stays available until activation succeeds,
so incompatible changes and forced reloads can temporarily require both sets
of weights. Background jobs lease just the model and VAD they use.

## 6. Text pipeline

1. **`text::TextCleaner`** runs on every final result, in this order:
   filler removal (all `呃`, and `嗯` when it stands alone, with punctuation
   repair), pinyin-based hotword correction (Chinese hotwords of ≥ 2
   characters; candidate spans are compared syllable by syllable, common
   confusions such as zh/z, n/l and front/back nasals score 0.8, and a span
   is replaced when its score reaches `hotword_threshold`), exact
   `replacements` in order, regex `rules` in order, then the optional
   trailing-period strip.
2. **Modes.** `quick` injects the cleaned text. `voice-polish`,
   `prompt-optimize`, `translate-en` and user-defined modes send it to
   `[processing]` (`openai-compatible` or `ollama`) with the mode's prompt
   template (`{text}` placeholder; `[processing] prompt` overrides the
   prompt-optimize template). A processing failure keeps the cleaned text
   and emits a warning. Modes live in `<config>/modes.json`; built-ins
   cannot be deleted.
3. **History** records raw, processed and final text, the mode, backend
   and model, only for successful sessions.

## 7. Injection

`[inject] prefer` selects the method (`wtype`, `clipboard`, `fcitx5` or
`copy`); `clipboard_fallback = true` retries with the clipboard when
`wtype` or `fcitx5` fails. `timeout_seconds` bounds every external command.

- **`wtype`**: Wayland virtual keyboard, text split into `wtype`
  invocations (`stream::wtype_invocations`).
- **`clipboard`**: read the current clipboard, `wl-copy` the text, run
  `focus_command` if set, send the paste chord through `paste_tool`
  (`wtype` or `xdotool` with `paste_command`), optionally mirror to the X11
  clipboard (`x11_clipboard_command`, for rootless Xwayland), then restore
  the previous clipboard. Applications whose input method re-interprets
  key events (XWayland IME apps) receive clean text this way.
- **`fcitx5`**: `fcitx5::Fcitx5Client` is an actor owning one D-Bus
  connection to `org.fcitx.Fcitx5` at `/voiceless`
  (`dev.voiceless.Fcitx5Bridge1`). Requests are applied strictly in order
  and consecutive preedit updates collapse to the newest, so a stale
  preedit can never land after the commit that replaced it. With
  `preedit = true`, `PreeditSink` wraps the event sink and shows each
  partial as underlined preedit in the focused field; `CommitString`
  replaces it with the final text. The bridge (`fcitx5-bridge/`) is a
  small Fcitx5 addon that commits into the most recent focused input
  context and reports the target program. It also counts manual typing:
  input-method commits as `ime_chars`, printable keys the input method
  did not consume as `direct_chars`, and never its own commits, password
  fields or shortcut chords. Manual typing is `ime_chars + direct_chars`
  only. Text that reaches the field through Fcitx5's own paste paths (the
  clipboard history, QuickPhrase and Unicode temp modes) is a third
  per-day counter, `paste_chars`, and never part of a manual total. Only
  per-day totals are kept, served by `GetTypingStats` and written to
  `typing_stats.json` with mode `0600`:

  ```json
  {"version": 1, "days": {"2026-12-18": {"ime_chars": 120, "direct_chars": 40, "commits": 9, "paste_chars": 500}}}
  ```

  A file written before `paste_chars` existed loads with zero paste.

  The bridge cannot see what produced a commit, only which key it arrived
  in, so it classifies by key phase (bridge 0.2.2): an input method commits
  inside its key handler in the `InputMethod` phase, after the bridge's
  `PreInputMethod` watcher marked the context as typing, so that commit is
  typing; a temp mode commits inside a key it filtered at `PreInputMethod`
  before the bridge's watcher ran, so nothing marked the context and that
  commit is paste. The bridge keeps one `typingKey` mark between
  `PreInputMethod` and `InputMethod` and clears it unconditionally in the
  `InputMethod` phase and first thing in `PostInputMethod`. Known limits:
  a key the input method consumes skips `PostInputMethod`, so its mark stays
  until the next key and only a commit arriving before any further key can
  see it (an asynchronous input-method commit is therefore counted as typing,
  the intended reading); a commit outside any key dispatch has no mark and
  is counted as paste (Rime and the keyboard engine commit synchronously, so
  this is accepted over the alternative of putting every temp-mode paste back
  into `ime_chars`); the clipboard addon's `PastePrimaryKey`, unbound by
  default, is filtered after the input method and its commit is counted as
  typing; and core's keyboard-layout translation (a custom xkb layout when
  the input method's layout differs from the group default) is committed at
  `ReservedLast`, after the bridge's `PostInputMethod` clear, so it counts
  as paste. A `Ctrl+V` the application handles itself never passes through
  Fcitx5 as a commit, so it is counted nowhere.
- **`copy`**: `wl-copy` the text and leave it for the user to paste.

`ConfiguredInjector` reads the focused window when recording starts and again
when text is ready. Niri supplies its window ID, single-seat Sway supplies
the focused client ID through `swaymsg`, and native X11 uses `xdotool`.
Fcitx5 can also confirm the original input context through the bridge. If
the target changes or cannot be confirmed, guarded delivery returns
`Delivery::NotDelivered` and keeps the text available to the user.
Into a terminal (`desktop::focus::is_terminal`: the application id, or
one of `terminal_apps`), text with line breaks is pasted with
`terminal_paste_command` instead of typed, since a terminal runs each
typed line. Every `InjectionResult` carries a `Delivery`: `committed`
(an Fcitx5 commit), `unconfirmed` (keystrokes or a paste were sent),
`copied` or `not-delivered`.

## 8. The daemon

`daemon::serve` loads settings, warms the engine and starts the console when
`[console] enabled` is set. The gateway waits for commands, the active session
or a pending configuration load. Only an idle gateway can install new settings.
A control command can interrupt the wait without losing the pending result.

For `local-streaming`, the daemon keeps the Paraformer model loaded and
opens a fresh Sherpa stream for each recording. Engine reload applies a
changed model path or a newly activated managed model. The console's file
retranscription and replay benchmark require a loaded `local-offline` engine.

- **Gateway.** `Gateway<R: SessionRunner>` holds at most one session.
  States: `idle` → `recording` (start) → `stopping` (normal stop) → `idle`
  (session task finished). `activate`/`toggle` start when idle, stop when
  recording and are rejected while stopping; `start`/`stop` are the
  hold-to-talk press/release; `cancel` aborts from any active state.
- **Command sources** feed one `DaemonCommand` channel: the D-Bus interface
  `dev.voiceless.Daemon.Controller` at `/dev/voiceless/Daemon` (`Activate`,
  `Toggle(mode)`, `Start(mode)`, `StartSession(mode, inject)`, `Stop`,
  `Cancel`, `Status`), the evdev listener, the portal shortcut and the
  console's `/api/session/*` endpoints.
- **Hotkey gestures.** The evdev listener watches every keyboard that has
  `[hotkey] key` (read-only, never grabbed; needs the `input` group),
  follows hotplug through an inotify watch on `/dev/input` (a replugged or
  re-enumerated keyboard is picked up again) and reports presses with Ctrl
  state. `daemon::HotkeyMachine` turns them into
  gestures: a press while idle starts a session (`ctrl_mode` when Ctrl is
  held, else `mode` or the daemon default); releasing after
  `hold_threshold_ms` stops it (hold-to-talk); releasing earlier keeps
  recording until the next press (tap-to-toggle); any press while
  recording stops.
  `key` may be a chord (`Ctrl+KEY_F8`), matched with exactly its modifiers
  and so without the Ctrl mode; the five action-specific shortcuts are
  chords too. A chord made of modifiers alone (`Ctrl+KEY_RIGHTMETA`, Ctrl
  with either Win key) has no key to press last: the listener presses it
  when the modifier that completes it goes down and releases it with the
  Win key.
- **Portal.** `GlobalShortcuts` is best effort: when the compositor has no
  portal backend the daemon logs it and relies on compositor bindings that
  call `voiceless ctl`.
- **Events.** The gateway publishes `stopping` before sending the stop command
  to the session worker. When the worker finalizes a transcript, the session
  updates `last_session` and emits its metrics. D-Bus and SSE subscribers can
  fall behind without affecting the measurements. A fresh snapshot includes
  the latest completed metrics.
- **Session side effects.** With `[audio] pause_media` the session pauses
  every playing MPRIS player and resumes exactly those afterwards;
  `[audio] cues` plays start/stop sounds through `pw-play`.
- **Settings.** Each session pins the active configuration. The daemon
  queues resource changes, validates the candidate after the session ends,
  and switches only if that revision is still current and valid.
- **Audio routing.** PipeWire owns the default source. An explicit source
  resolves to a PipeWire node serial at start. The desktop audio API reports
  the real connection to the recorder once it is linked.

## 9. Web console

`console::serve_daemon` (full API) and `console::serve_standalone`
(`voiceless history serve`: everything except live control, which answers
503) share one axum router. Guards, in order: the `Host` header must be
loopback on the served port (421 otherwise, blocks DNS rebinding); every
`/api/*` request must carry the per-start random token, as a header or as
`?token=` for `EventSource` and `<audio>` URLs (403 otherwise; the token is
embedded in the page, which cross-site documents cannot read); mutating
requests with an `Origin` must come from the console's own origin. Secrets
are write-only. Settings are patched into `config.toml` with `toml_edit`
so comments survive, validated with the normal loader before writing, and
the response says whether the engine must be reloaded. Vite builds the embedded
page from `frontend/src`. `main.ts` owns navigation, `console.js` manages the
session and recording controls, and pages use `api.js` and the shared controls.
Periodic refresh pauses when hidden. See [`console-api.md`](console-api.md).

History requests `preview=true` for the list. Expanding a row reads the current
record and its revisions in one SQLite transaction. Copy and correction wait for
that response. Collapsing the row drops the transcript and comparisons, and a
late response cannot update a reopened row. Playback lives at the page level.
History, vocabulary previews and diagnostics share a text comparison. For texts
above four million character pairs, it separates the common beginning and end.
If the middle still exceeds the limit, only that part is marked as replaced.

Overview reads `/api/stats` and the six latest `/api/records`. The history
store groups recognition counts by date using the browser's fixed UTC offset
and computes both seven-day windows and streaks. Fcitx5 stores manual counts
by host-local date. The day comparison uses a separate host-local recognition
count and keeps the heatmap on the browser's calendar. Both sources are
available in standalone mode. The shared event stream refreshes Overview when
a dictation completes or a fresh snapshot arrives. Live remains the
default for an already configured console.

Two native front ends sit beside the web console. `voiceless-desktop`
(`desktop/`, Tauri 2) is the packaged desktop host: one window over the
console the daemon serves, plus a tray. `voiceless-ui` (GPUI) is a separate
crate that draws its own interface and uses the daemon's loopback HTTP and SSE
APIs. Each GPUI window updates one session model from the event stream.
First phrase and Recognition engine read the same status as Live, while
unsaved settings and editable practice results remain local to their pages.
SSE and D-Bus decode transcripts into the same confirmed and provisional text.
The window shares these strings across phase changes. A final result replaces
both runs, and cancellation clears them.
Editors share immutable masked settings. Each load checks with the console.
For the same endpoint, a live draft can send its quoted revision in
`If-None-Match`. The store checks permissions and hashes the current file.
A known matching revision skips TOML parsing and the response body. Full
responses replace the base if the revision or any effective value changed.
Only open drafts keep the settings data alive.

The GPUI crate carries a copy of TaiL's Noctalia geometry and RGBA values in
`voiceless-ui/src/noctalia.rs`. Sync the whole module when changing a shared
role. `theme.rs` converts the values into GPUI gradients, borders and shadows.
Each client stores its own display preferences. The daemon has no dependency
on either renderer or the TaiL checkout.

Native pages supply the data and handle the result of a file operation. The shared
UI layer opens a dialog on the window thread and runs import or export work in
the background. The platform layer validates paths and writes from a reader,
so a history archive can go from its temporary file to disk without a full copy
in memory. Cancelling the dialog leaves the draft unchanged.
Local SQLite, configuration and D-Bus provide fallback access. See
[`desktop-client.md`](desktop-client.md).

## 10. Persistence and XDG layout

```text
config  ${XDG_CONFIG_HOME:-~/.config}/voiceless/     config.toml (0600 when it holds a key), modes.json
data    ${XDG_DATA_HOME:-~/.local/share}/voiceless/  history.sqlite3 (WAL, 0600), audio/<id>.wav, models/
cache   ${XDG_CACHE_HOME:-~/.cache}/voiceless/       model-downloads/
```

- **Config** (`config.rs`): sections `asr`, `cloud`, `doubao`, `local`,
  `text`, `hotkey`, `audio`, `console`, `inject`, `processing`, `history`,
  all optional with defaults; `deny_unknown_fields` everywhere. Legacy
  values (`cloud-vad`, `sensevoice-vad`, `final_backend`) are rejected
  with a message rather than rewritten. A file containing an API key must
  be mode 0600 or stricter. `local_engine()` and `doubao_engine()` merge
  `[text] hotwords` into the recognizer hotwords.
- **History** (`history.rs`): table `recognition_history` (id, created_at,
  duration_seconds, raw_text, processing_mode, processed_text, final_text,
  status, character_count, asr_provider, asr_model, audio_path). Schema
  version is `PRAGMA user_version`; v1 databases gain `audio_path` on open.
  Cursor pagination, totals and per-day usage back the CLI and the
  console.
- **Models** (`models.rs`): `models/versions/<id>/<version>-<digest12>/`
  holds the payload plus `manifest.json`; `models/<id>/current` is a
  symlink swapped atomically on activation.

## 11. Model supply chain

| Id | What | Runs on | Used by |
| --- | --- | --- | --- |
| `streaming-paraformer-bilingual-zh-en` | Sherpa-ONNX online Paraformer | CPU | `local-streaming` |
| `qwen3-asr-1.7b-gguf` | Qwen3-ASR 1.7B, Q8_0 GGUF | CPU or CUDA (transcribe.cpp) | `local-offline` (default) |
| `qwen3-asr-0.6b-gguf` | Qwen3-ASR 0.6B, Q8_0 GGUF | CPU or CUDA (transcribe.cpp) | `local-offline` |
| `qwen3-asr-0.6b-int8` | Qwen3-ASR 0.6B int8 ONNX | CPU (Sherpa-ONNX) | `local-offline` |
| `sense-voice-int8` | SenseVoice int8 ONNX | CPU (Sherpa-ONNX) | `local-offline`, batch `local` |
| `silero-vad` | Silero VAD ONNX | CPU | `local-offline` segmentation |

Every entry pins URL, byte size, SRI SHA-256, archive type, member
allow-list, required paths and a `license_status` string. `ModelManager::
install` downloads over HTTPS into the cache dir with progress, checks the
size and hash, rejects any archive member outside the allow-list, writes
the manifest and activates by rename plus symlink swap. `check` re-verifies
an installed model; the CLI and every cold session call it before use.

## 12. Quality gates

| Gate | Command | Threshold | Measured 2026-08-15 |
| --- | --- | --- | --- |
| Cloud CER (test split) | `benchmark asr --enforce` | ≤ 0.02 | 0.0070 (12 samples) |
| First partial p95 | `benchmark latency --enforce` | ≤ 1.0 s | 0.422 s |
| Stop → final p50 | same | ≤ 0.6 s | 0.252 s |
| Stop → inject p99 | same, `--inject` | ≤ 1.0 s | 0.535 s (100 trials, quick mode, wtype) |

Reports are written under `scripts/asr_benchmark/reports/`. Without
credentials, models or a Wayland session the commands exit 2 and mark the
report `unverified`; they never report a pass they did not measure.

### Console regression checks

Run `python3 scripts/asr_benchmark/console.py <baseline> <candidate>` on Linux.
Use binaries built with the same profile and features on an idle host. Each
process serves an isolated 5,000-row history on a random loopback port. The
script checks a 4 KiB seek into a 64 MiB file, 182 days of statistics, a
1,000-row page, one final-character edit in 2,000 characters and a selected
ZIP export. It verifies the ZIP directory, CRCs and recording reference.

For history downloads, storage writes to a seekable destination. The console
keeps up to 256 KiB of output in memory before switching to an anonymous file.
It checks the ZIP payload limit before sending headers and serves files in
64 KiB chunks with the same reader as audio playback. Desktop clients hold a
temporary file while the user chooses a destination. The browser still uses a
Blob. The public Rust `HistoryStore::export` API returns the complete bytes.
`--check-export-memory` checks the server peak increase for the export step.
Temporary storage on tmpfs can still consume system RAM.

Compare the medians in milliseconds for the first four operations (5, 7, 5
and 3 requests). Export is one sample. `peak_kib` is the cumulative server
`VmHWM` after each stage. Subtract `initial_peak_kib` from the first peak to
isolate the seek's peak growth. Investigate growth proportional to file size
or repeatable latency increases with identical inputs. These timings cover
HTTP and history processing. Measure recognition and text delivery separately
with the gates above.
See the [matched Linux builds](../scripts/asr_benchmark/README.md#2026-12-12-linux-本地控制台对照)
for one baseline, including a separate local speech replay.

### Product workflow comparisons

The public descriptions below guide regression coverage. They do not establish
relative speed or accuracy. Compare identical audio, hardware, model, language
and delivery target before reporting performance differences.

| Public reference | Workflow to exercise in Voiceless | Scope still to compare |
| --- | --- | --- |
| [Handy](https://github.com/cjpais/Handy/blob/main/README.md) | Hold and toggle dictation, local VAD and recognition | Device-specific latency across operating systems |
| [Hex](https://github.com/anomalyco/hex/blob/dev/README.md) | Repaste, search history, app rules, screen annotation and meetings | Website-specific targeting and SDK coverage |
| [Voxtype](https://github.com/peteonrails/voxtype/blob/main/README.md) | Linux delivery fallback, local engines and meeting capture | Idle model unloading and long-running resident memory |
| [Wispr Flow](https://wisprflow.ai/) | Vocabulary, filler removal and output styles | Mobile sync and snippet workflows |
| [Superwhisper](https://superwhisper.com/) | Local and cloud modes, app rules, file and meeting transcription | Same-input quality and turnaround time |

## 13. Packaging

- **Flake outputs** (`flake.nix`): `packages.voiceless` (default; CUDA
  stack with transcribe.cpp built for `cudaArchitectures = "86"`, adjust for
  other GPUs), `packages.voiceless-cpu` (what CI builds and tests),
  `packages.voiceless-fcitx5-bridge`, `checks.default` (CPU package tests
  including doctests), `devShells.default` / `.cpu`, `overlays.default`,
  `homeManagerModules.default`. The binary is wrapped with `pipewire`,
  `wtype` and `wl-clipboard` on `PATH` and the Sherpa/ONNX runtime on
  `LD_LIBRARY_PATH`; the CUDA ONNX provider is patched to link NVRTC.
- **Portable releases** use the same native executable and libraries for the
  verified standalone archive and the matching Bun platform package. The
  `update` module identifies the owner of the running executable. It delegates
  Bun installs to Bun, and activates standalone releases through a versioned
  user directory and an atomic link. Application updates do not restart the daemon.
- **Home Manager module** (`nix/home-manager.nix`): `programs.voiceless`
  installs the package, generates `config.toml` from `settings`, and
  optionally enables `voiceless.service` (the daemon),
  `voiceless-overlay-eww.service` plus `voiceless-overlay.service` (the
  overlay watcher running `voiceless ctl watch`), and a Sway binding.
- **Fcitx5 bridge** (`nix/fcitx5-bridge.nix`, version 0.2.2): built against the
  consumer's nixpkgs so the addon matches the running Fcitx5 ABI; add
  `pkgs.voiceless-fcitx5-bridge` to `i18n.inputMethod.fcitx5.addons`.

## 14. Testing

`rust/tests/` holds integration tests that drive `run_session`, the
gateway, the console and the protocols with the fakes in
`tests/common/mod.rs`: scripted captures, transports that block or fail on
demand, recording injectors and in-memory history. Protocol tests replay
captured frames. Tests prefixed `real_` touch installed models or services
and skip when they are absent. `scripts/fcitx5-bridge-test.sh` starts a
private D-Bus session with a real Fcitx5 and exercises the bridge end to
end. CI (`.github/workflows/ci.yml`) runs `cargo fmt --check`,
`cargo test --all-targets` in the CPU shell and `nix flake check`.

## 15. Migration from type4me-linux

Voiceless only touches `voiceless`-named XDG directories. Configuration,
models and history of the old Python tool are left in place; the README
lists the manual steps and the rollback.
