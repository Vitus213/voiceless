<p align="center">
  <img src="docs/images/console-live.png" alt="Voiceless console: live page while recording, with the push-to-talk key, the live waveform, the transcript and the engine strip" width="760">
</p>

<p align="center">
  <strong>Realtime voice input for NixOS and Wayland — one Rust binary, one hotkey.</strong><br>
  <a href="README.md">English</a> · <a href="README.zh.md">中文</a>
</p>

<p align="center">
  <a href="https://github.com/Vitus213/voiceless/actions"><img src="https://img.shields.io/github/actions/workflow/status/Vitus213/voiceless/ci.yml?style=flat&colorA=222222&colorB=3FB950" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/Vitus213/voiceless?style=flat&colorA=222222&colorB=58A6FF" alt="License"></a>
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/Rust-DEA584?style=flat&colorA=222222&logo=rust&logoColor=white" alt="Rust"></a>
  <a href="https://nixos.org"><img src="https://img.shields.io/badge/NixOS-5277C3?style=flat&colorA=222222&logo=nixos&logoColor=white" alt="NixOS"></a>
  <a href="https://pipewire.org"><img src="https://img.shields.io/badge/audio-PipeWire-7EB9D6?style=flat&colorA=222222" alt="PipeWire"></a>
</p>

Voiceless records 16 kHz mono PCM16 audio through PipeWire and transcribes while you speak. It uses DashScope cloud realtime by default and also supports the local Sherpa-ONNX streaming Paraformer. When you stop, it types the final text into the focused window with `wtype` or the clipboard method. The CLI runs as a single binary.

**Quick start**

```bash
nix run github:Vitus213/voiceless -- doctor   # Check recording and text injection
nix run github:Vitus213/voiceless -- stream   # Speak, press Ctrl-C, and Voiceless types the text
```

Contents: [Compatibility](#compatibility) · [Install](#install) · [First run](#first-run) · [Commands](#commands) · [Configuration](#configuration) · [Modes and injection](#modes-and-injection) · [History, recordings and web console](#history-recordings-and-web-console) · [Model catalog](#model-catalog) · [Design](#design) · [Migration from type4me-linux](#migration-from-type4me-linux) · [Development](#development)

## Compatibility

| Layer | Requirement | Note |
| --- | --- | --- |
| OS | NixOS or Linux, `x86_64` or `aarch64` | The flake declares only these two systems |
| Display server | Wayland | Injection uses `wtype`; the clipboard method and fallback use `wl-copy` |
| Audio | PipeWire | 16 kHz mono PCM16 with `pw-record`, or GStreamer `pipewiresrc` on older PipeWire releases such as Ubuntu 22.04's |
| Compositor shortcuts | XDG Desktop Portal `GlobalShortcuts` (best effort) | Without the portal, the `dev.voiceless.Daemon` D-Bus bus works; the Home Manager module ships a Sway binding |
| Cloud ASR | DashScope realtime endpoint (`qwen3-asr-flash-realtime`) | Requires an API key |
| Local ASR | Sherpa-ONNX streaming Paraformer (`streaming-paraformer-bilingual-zh-en`) | Install it with `voiceless model install`. The daemon verifies it when loading the model. |
| Batch ASR | DashScope multimodal or local SenseVoice | Used by `transcribe` and `record` |

The published packages target Wayland on Linux. Apple Silicon macOS and Windows x64 installers are undergoing desktop acceptance testing. [Candidate results](docs/non-nix-distribution.md#020-桌面候选包验收)

## Install

### Bun

On glibc Linux, install with `bun add -g voiceless` and update with
`voiceless update`. The x86-64 platform package includes the Vulkan GGUF
backend. The ARM64 package uses CPU inference through Sherpa-ONNX.
Install desktop and audio tools separately. Download models with
`voiceless model install`.

### Standalone Linux archive

For a standalone installation, download the matching archive from [GitHub
Releases](https://github.com/Vitus213/voiceless/releases) and obtain its SHA-256
from release metadata. Verify the archive before extracting it. From the
extracted directory, run `./bin/voiceless install /path/to/archive.tar.gz --sha256 DIGEST`
with that digest. The entry point is `~/.local/bin/voiceless`. Run `voiceless
update` to install a newer release or `voiceless update --rollback` to restore the
previous local release.

After an update, restart a running daemon when it is idle to use the new
binary. A Nix or Home Manager installation is updated through its owning flake
or profile. [Distribution design](docs/non-nix-distribution.md)

### Run with Nix

```bash
nix run github:Vitus213/voiceless -- doctor
```

For the Vulkan build on x86-64 Linux, use
`nix run github:Vitus213/voiceless#voiceless-vulkan -- doctor`.

### Run from a local checkout

```bash
nix run . -- doctor
```

### Install with the flake overlay

Add the input and the package to your NixOS or home configuration:

```nix
{
  inputs.voiceless.url = "github:Vitus213/voiceless";

  outputs = { nixpkgs, voiceless, ... }: {
    # For example in environment.systemPackages or home.packages:
    home.packages = [ voiceless.packages.${system}.voiceless ];
    # Or: nixpkgs.overlays = [ voiceless.overlays.default ]; then use pkgs.voiceless
  };
}
```

### Install with Home Manager

The flake includes `homeManagerModules.default`. The module performs these tasks:

- Install the package.
- Manage `~/.config/voiceless/config.toml`.
- Run the headless daemon (optional).
- Add a Sway hotkey (optional).

```nix
{
  inputs.voiceless.url = "github:Vitus213/voiceless";

  imports = [ inputs.voiceless.homeManagerModules.default ];

  programs.voiceless = {
    enable = true;
    settings.asr.streaming_backend = "local-offline";  # or "cloud-realtime", "doubao-realtime", "local-streaming"
    settings.local.model = "qwen3-asr-1.7b-gguf";      # see "Model catalog"
    service.enable = true;                             # run `voiceless daemon` persistently
    overlay.enable = true;                             # eww pill with the live transcript (contrib/eww-overlay)
    shortcuts.sway.enable = true;                      # $mod+Shift+d toggles recording
  };
}
```

Do not put API keys in `settings`: Home Manager writes the generated file into the world-readable Nix store, and Voiceless refuses to load a file that contains `api_key` or `access_key` unless its mode is `0600` or stricter. For a cloud backend, leave `settings` empty and write `~/.config/voiceless/config.toml` yourself with mode `0600`, or let the web console write the key into that file.

`shortcuts.sway` adds only the Sway binding. You configure the GlobalShortcuts portal backend at the NixOS level. Without the portal, the daemon still works through D-Bus.

### Build from source (development)

```bash
nix develop
cargo test --all-targets
cargo fmt && cargo clippy --all-targets --all-features -- -D warnings
nix flake check -L
```

The development shell provides `cargo`, `pipewire`, `wtype`, `wl-clipboard` and the Sherpa-ONNX and ONNX runtime libraries. `SHERPA_ONNX_LIB_DIR` is already set.

## First run

1. Run `voiceless doctor`. It reports the recording tools selected on this system and checks text injection and the data directory. On Ubuntu 22.04, install `pipewire-bin`, `gstreamer1.0-tools` and `gstreamer1.0-pipewire` for capture.
2. Run `voiceless stream`.
3. Speak.
4. Press Ctrl-C once. Voiceless stops the capture and types the final text.
5. Or press Ctrl-C twice. Voiceless cancels and types nothing.

Stop rules:

- The first Ctrl-C (or the second hotkey activation, or the end of the capture) stops the capture. Voiceless flushes the last audio frame, sends one finish signal and types the final text once.
- The second Ctrl-C or SIGTERM cancels the session. Voiceless never types partial text.

The configuration file is `~/.config/voiceless/config.toml`. The parser is strict: unknown keys are errors. A file that contains `api_key` must have mode `0600` or stricter.

```toml
[asr]
streaming_backend = "cloud-realtime"   # or "local-streaming"

[cloud]
api_key = "sk-..."
realtime_endpoint = "wss://dashscope.aliyuncs.com/api-ws/v1/realtime"
realtime_model = "qwen3-asr-flash-realtime"
```

To use the local backend, install the model once:

```bash
voiceless model install streaming-paraformer-bilingual-zh-en
voiceless stream --backend local-streaming
```

## Commands

| Command | Purpose |
| --- | --- |
| `voiceless stream` | Record and transcribe in realtime. Options: `--backend`, `--mode`, `--json`, `--no-inject` |
| `voiceless transcribe <wav>` | Transcribe one WAV file (cloud DashScope or local SenseVoice) |
| `voiceless record --seconds N` | Record for N seconds, then transcribe |
| `voiceless model list\|install\|import\|check\|remove` | Manage pinned catalog models and import compatible local GGUF files. |
| `voiceless mode list\|reload\|add\|update\|remove` | Manage text processing modes |
| `voiceless history list\|delete\|export\|totals\|usage` | Query the recognition history (SQLite) |
| `voiceless web` | Open the web console. `--no-open` prints its URL. `--port` overrides the configured port. |
| `voiceless history serve` | Serve the web console without the daemon (no live pages). Options: `--host`, `--port`. Default: `http://127.0.0.1:8790` |
| `voiceless daemon` | Run the resident daemon: it loads the local model once at startup (sessions never wait for a model load), exports `dev.voiceless.Daemon.Controller` on D-Bus and broadcasts every session event as an `Event` signal. Options: `--mode` (default `quick`), `--no-inject` |
| `voiceless ctl toggle\|start\|stop\|cancel\|repaste\|status\|watch` | Control the daemon. Use `toggle --mode raw` for verbatim dictation and `repaste` to deliver the last completed result to the focused window. |
| `voiceless doctor` | Check dependencies and the data directory |
| `voiceless install ARCHIVE --sha256 DIGEST` | Install a verified standalone application release into your user directory |
| `voiceless update [--rollback]` | Update the current Bun or standalone application installation. Rollback restores the previous standalone release. |
| `voiceless benchmark asr\|latency` | Run the CER and stop-to-inject latency gates. Without credentials or a Wayland injector they report skip and never report a pass |

## Configuration

Full key reference. All keys are optional; the values below are the defaults:

```toml
[asr]
streaming_backend = "cloud-realtime"   # cloud-realtime | doubao-realtime | local-streaming | local-offline
# fallback_backend = "doubao-realtime" # used when the primary cannot open (model missing, no key, offline)
batch_backend = "cloud"                # cloud | local (SenseVoice)
# local_model_dir / batch_model_dir: override the managed model locations

[cloud]
api_key = ""                           # required for cloud backends; file mode must be 0600
base_url = "https://dashscope.aliyuncs.com"
model = "qwen3-asr-flash-2026-02-10"
timeout_seconds = 60.0
realtime_endpoint = "wss://dashscope.aliyuncs.com/api-ws/v1/realtime"
realtime_model = "qwen3-asr-flash-realtime"

[doubao]                               # Volcengine (Doubao) bigmodel streaming ASR
endpoint = "wss://openspeech.bytedance.com/api/v3/sauc/bigmodel_async"
api_key = ""                           # new console: APP Key (X-Api-Key)
app_key = ""                           # legacy console: App ID ...
access_key = ""                        # ... and Access Token
resource_id = "volc.seedasr.sauc.duration"  # Seed ASR 2.0; volc.bigasr.sauc.* for 1.0; .concurrent for concurrency billing
enable_itn = true
enable_punc = true
enable_ddc = false                     # semantic smoothing (drops filler words)
enable_nonstream = false               # second-pass recognition of each sentence
# end_window_size = 800                # ms of silence that closes a sentence
hotwords = []                          # e.g. ["Voiceless", "NixOS"]

[local]                                # local-offline: offline model on VAD segments
model = "qwen3-asr-1.7b-gguf"          # qwen3-asr-1.7b-gguf | qwen3-asr-0.6b-gguf (requires a GGUF-enabled build)
                                       # qwen3-asr-0.6b-int8 | sense-voice-int8 (CPU, Sherpa-ONNX)
# provider = "vulkan"                  # cpu | cuda | vulkan | auto (GGUF models)
num_threads = 4                        # Sherpa-ONNX models only
partial_interval_ms = 500              # target update interval after the first live text
fast_preview = false                   # SenseVoice CPU previews with Qwen ONNX or GGUF
denoise = false                        # GTCRN and bounded gain before VAD and recognition
max_segment_seconds = 30.0             # longest segment before a forced split (≤ 60 GGUF, ≤ 25 Sherpa)
hotwords = []                          # Qwen3-ASR only

[text]                                 # cleanup of every final transcript, in every mode
remove_fillers = true                  # drop "呃" everywhere and a standalone "嗯", fixing punctuation
strip_trailing_period = false          # drop one trailing "。"/"." (chat boxes)
hotwords = []                          # bias the recognizers AND fix sound-alike spans (pinyin match, Chinese ≥ 2 chars)
hotword_threshold = 0.9                # 1.0 = identical syllables; zh/z, n/l, -ng/-n confusions score 0.8 each
# [[text.replacements]]                # exact, in order
# from = "receive test"
# to = "resume text"
# [[text.rules]]                       # regex, in order, after replacements
# pattern = '(\d+)点(\d+)分'
# replace = "$1:$2"

[hotkey]                               # daemon push-to-talk key read from evdev (user must be in the `input` group)
# key = "KEY_SCROLLLOCK"               # hold to speak or tap to toggle; or a chord such as "Ctrl+KEY_F8"
# hold_key = "Ctrl+KEY_F6"             # chords: Ctrl, Alt, Shift or Super before a KEY_ name
# toggle_key = "Ctrl+KEY_F7"
# cancel_key = "Ctrl+KEY_RIGHTMETA"    # Ctrl+Win: modifiers alone, either Win key, pressed in any order
# raw_key = "Ctrl+KEY_F9"
# repaste_key = "Ctrl+KEY_F10"
mode = ""                              # plain press; empty uses `voiceless daemon --mode`
ctrl_mode = "prompt-optimize"          # a single key pressed with Ctrl held
hold_threshold_ms = 350

[audio]
pause_media = true                     # pause MPRIS players while recording, resume them after
cues = false                           # short start/stop tones through pw-play
# source = "alsa_input.…"             # PipeWire node name, omit for the current system default
# overlay = false                      # hide the optional Eww overlay installed by the desktop setup

[inject]
prefer = "wtype"                       # wtype | clipboard | fcitx5 | copy
wtype_command = "wtype"
wl_copy_command = "wl-copy"
paste_command = "-M ctrl -k v"         # args passed to paste_tool
paste_tool = "wtype"                    # the paste-keystroke provider: wtype | xdotool | ...
focus_command = ""                     # optional: raise the target window before pasting
x11_clipboard_command = ""             # optional: mirror text to X11 clipboard (e.g. "xsel --clipboard --input"); the previous selection is restored after injection
clipboard_fallback = true
timeout_seconds = 10.0
preedit = true                         # with prefer = "fcitx5": live transcript as underlined preedit in the field
terminal_paste_command = "-M ctrl -M shift -k v"  # paste keystroke for terminals, where text with line breaks is pasted, never typed
terminal_apps = []                     # more application ids or window classes that are terminals

[processing]
provider = "none"                      # none | openai-compatible | ollama
base_url = "https://dashscope.aliyuncs.com/compatible-mode/v1"  # BaiLian OpenAI-compatible endpoint
model = "deepseek-v4-flash-0731"       # recognition/reformatting model (cloud recognition)
api_key = ""                           # direct key; takes precedence over api_key_env
api_key_env = ""                       # name of the environment variable that holds the key (fallback)
prompt = ""                            # optional: overrides the prompt-optimize organizing template ({text} placeholder)
timeout_seconds = 30.0

[history]
enabled = true
save_audio = true                      # keep one WAV per successful session
```

#### ASR migration

- For `cloud-vad`, set `asr.streaming_backend = "cloud-realtime"` and configure DashScope realtime credentials.
- For `sensevoice-vad`, set `asr.streaming_backend = "local-offline"` and `local.model = "sense-voice-int8"`. Install that model before starting.
- Remove `asr.final_backend`. The selected realtime backend produces the final transcript.
- Replace retired batch values such as `fake`, `qwen3-sherpa` and `hybrid` with `cloud` or `local`. `sensevoice` remains an alias for `local`, which uses `asr.batch_model_dir`.

`[inject]` selects how the final text reaches the focused window. `prefer = "wtype"` uses the Wayland virtual keyboard. `prefer = "clipboard"` copies it with `wl-copy` and synthesizes the `paste_command` keypress. With rootless Xwayland, set `x11_clipboard_command` (for example `xsel --clipboard --input`) to mirror the choice to the X11 clipboard. `prefer = "fcitx5"` commits through the Voiceless Fcitx5 bridge. With `clipboard_fallback = true`, a paste can follow when the typing tool could not start or the bridge was unavailable before sending. Unconfirmed sends retain the text for explicit repaste.

A session checks the window that had focus when recording began. On Linux, Voiceless reads its identity from Niri (`niri msg --json focused-window`), single-seat Sway (`swaymsg`), or native X11 (`xdotool`). Fcitx5 can also verify the original context for single-line text on other desktops. If focus changes or cannot be verified, the console keeps the result for copying or `voiceless ctl repaste`. Known terminals use `terminal_paste_command` for text with line breaks. `prefer = "copy"` puts the result on the clipboard. Delivery reports `committed`, `unconfirmed`, `copied` or `not-delivered`.

Update the Fcitx5 bridge along with the application to enable sessions bound to the original input context.

### Fcitx5 bridge

`fcitx5-bridge/` is a small Fcitx5 module. It exposes `dev.voiceless.Fcitx5Bridge1` at `/voiceless` on Fcitx5's own bus name (`org.fcitx.Fcitx5`): `CommitString(s) -> (b, s)` commits into the focused input context (replacing the bridge's preedit), `SetPreedit(s) -> (b, s)` shows underlined preedit there (inline in clients that render preedit, in the Fcitx5 panel otherwise), `ClearPreedit() -> (b, s)` removes it, `Status() -> (b, s)` reports the focused context without side effects, and `GetTypingStats() -> (b, s)` returns the manual typing counts below. With `inject.preedit = true` the live transcript follows your speech inside the field and the final text replaces it; one ordered D-Bus channel carries both, so a stale preview never lands after the commit. Build it against the Fcitx5 you run, through the overlay, and add it to the Fcitx5 addons:

```nix
nixpkgs.overlays = [ voiceless.overlays.default ];
i18n.inputMethod.fcitx5.addons = [ pkgs.voiceless-fcitx5-bridge ];
```

Then restart Fcitx5, set `prefer = "fcitx5"`, and run `voiceless doctor`; the `fcitx5 bridge` check calls `Status`.

The bridge also counts what you type by hand, as per-day totals that other tools can set against the voice statistics. Manual typing is key-by-key typing only: input-method commits (Rime and friends) add to `ime_chars`, printable keys the input method passes straight through add to `direct_chars`, and the two together are the manual total. Text that reaches the field through one of Fcitx5's own paste paths, the clipboard history, QuickPhrase and the Unicode temp modes, is kept apart as `paste_chars` and never counts as manual typing. A `Ctrl+V` the application handles itself never passes through Fcitx5, so it is counted nowhere. Never counted: the bridge's own commits (Voiceless injections), password fields, and keys with Ctrl, Alt, Super or Hyper. Only per-day totals are kept, never the text itself, in `$XDG_DATA_HOME/voiceless/typing_stats.json` (mode `0600`, the last 90 days), and `GetTypingStats` returns them as JSON. Keys typed where Fcitx5 is not the input method are invisible to it.

`voiceless-ui --summary-json` reports the manual totals as `manual_today_chars`, `manual_week_chars`, `manual_total_chars` and `spark7_manual`, and pasted characters alongside as `paste_today_chars`, `paste_week_chars`, `paste_total_chars` and `spark7_paste`; the voice share stays voice against key-by-key typing. The GPUI Overview card, the web console and the Noctalia panel each show today's pasted characters on their own line under the manual count.

## Modes and injection

Manual mode selection takes precedence over the first matching enabled application or site rule. With no match, Voiceless uses the selected default. `quick` runs local cleanup. `raw` delivers the recognized text directly. Enable a mode's model step to send its text to `[processing]`, which has its own `base_url`, `model`, and credentials. A failed output step keeps the recognized text available and reports the error.

In **Modes**, order the steps and see their effect with sample text. A local Rhai script receives `text` and returns a string. Approve the script after editing or importing it. It runs in a separate process with a deadline and text-only access.

```sh
voiceless mode preview --app-id kitty --project docs --json --text 'SDK /tmp/v1'
```

For OpenCode, enable local preview in **Modes** and configure the MCP command `["voiceless", "mode", "mcp"]` as a local server. Use `--site docs.example.com` with `voiceless stream` to supply a hostname after allowing site context. The receipt identifies the application or site source.

## History, recordings and web console

Successful dictation saves a 16 kHz mono PCM16 WAV in `~/.local/share/voiceless/audio/` (1.92 MB per minute). Set `[history] save_audio = false` to keep text alone. Voiceless migrates older history databases in place and keeps their text searchable, including records whose audio is missing. On Unix the database stays private to its owner (`0600`).

`audio_days` and `text_days` set independent retention periods in `[history]`. Both default to `0`, which keeps existing data until you delete it. The History page previews the affected items. You can export selected or filtered records as text, Markdown, CSV or JSON and choose whether to include recordings in a ZIP. Deleting a record also removes its owned recording.

Set `save_failed_audio = true` to recover audio from a failed session. The separate recovery area defaults to seven days and 512 MB (`failed_audio_days`, `failed_audio_mb`). Its files have mode `0600` in a `0700` directory on Unix. You can replay, discard or submit them for local transcription. Cancelling a session discards the recording.

Run `voiceless web` to open the console in your browser. The command uses
`[console] host` and `port`, which default to <http://127.0.0.1:8790/>.
A running daemon provides live controls. Without one, the command serves
history and settings until you exit. `voiceless web --no-open` prints the URL.

![Console history page with demo records grouped by day; the oldest row predates audio retention and shows the no-recording chip](docs/images/history-console.png)

![An expanded demo record: waveform, progress bar, final text, and the re-transcribe / fix / delete actions](docs/images/history-console-playing.png)

The embedded console works offline. A session strip with the push-to-talk key, the mode picker, the live waveform and the last session's numbers stays above every page. The theme follows the OS unless pinned from the rail.

- **总览 / Overview**. Daily dictation and manual typing, the previous-week comparison, streaks, voice charts, recognition backends, and recent dictations you can copy.
- **实时 / Live**: the transcript as it forms, start/stop/cancel, the loaded engine and GPU memory, live daemon logs.
- **识别引擎 / Engine**: primary and fallback backend, the batch backend, the local model and device, fast preview, Doubao/cloud credentials (write-only), model installs with progress.
- **词库 / Vocabulary**. Global, mode, and project hotwords, replacements and regex rules. Review duplicates and conflicts before importing JSON, export the selected scope, and choose a scope when adding a history correction.
- **模式与提示词 / Modes**. Custom modes, ordered steps, target rules, sample previews, and the organize prompt.
- **快捷键与上屏 / Hotkey & typing**: record the push-to-talk key, hold threshold, injection method, preedit, media pause and cues, and a test-injection button.
- **历史 / History**: records by day with waveform playback; delete; re-transcribe a recording with the current engine; fix a transcript and turn the fix into a replacement or hotword in one click.
- **诊断 / Diagnostics**: `doctor` checks, GPU, logs, and a replay benchmark of the current engine over your saved recordings (RTF and CER against the original transcripts).

Security: the console listens on loopback, rejects any non-loopback `Host` (DNS rebinding), requires a per-start token embedded in the page on every API call (other websites cannot read it), refuses cross-origin writes, and never returns API keys. Settings are written back into `config.toml` preserving its comments. The API is documented in `docs/console-api.md`.

## Model catalog

| ID | Version and bytes | Pinned source and SRI SHA-256 |
| --- | --- | --- |
| `streaming-paraformer-bilingual-zh-en` | `asr-models-2024-03-10`; `1047319737` | <https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-streaming-paraformer-bilingual-zh-en.tar.bz2><br>`sha256-VGKh/OQmk96uVyrx6MRocSSxKqhf5h/00xaLtSgOIF8=` |
| `qwen3-asr-1.7b-gguf` | `Q8_0`; `2185030624` | <https://huggingface.co/handy-computer/Qwen3-ASR-1.7B-gguf/resolve/main/Qwen3-ASR-1.7B-Q8_0.gguf><br>`sha256-mg2BeS3+otXyeLimPes+puAhOc5CwjAfMuoZxPd1Jrc=` |
| `qwen3-asr-0.6b-gguf` | `Q8_0`; `850423456` | <https://huggingface.co/handy-computer/Qwen3-ASR-0.6B-gguf/resolve/main/Qwen3-ASR-0.6B-Q8_0.gguf><br>`sha256-8IGy1eI71mnZLMMx1yKooGgZQ7jm80tImW/Vwxm1rNg=` |
| `qwen3-asr-0.6b-int8` | `asr-models-2026-03-25`; `878702423` | <https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-qwen3-asr-0.6B-int8-2026-03-25.tar.bz2><br>`sha256-OT+KFOL1+5Z0aqqzQpl6QGQQAfvVv5WSoICoMpF47pY=` |
| `sense-voice-int8` | `asr-models-2025-09-09`; `165783878` | <https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-sense-voice-zh-en-ja-ko-yue-int8-2025-09-09.tar.bz2><br>`sha256-cwX3kFv893+gs5OIoxPz2jXGjZcWYaZUdbVvshYsjmM=` |
| `silero-vad` | `asr-models`; `643854` | <https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/silero_vad.onnx><br>`sha256-niRJ4Qh0ltjUyrqQfyPgvT942R+lUkebucI6wJy7H9Y=` |
| `gtcrn` | `speech-enhancement-models`, 535,638 bytes | [Sherpa-ONNX GTCRN export](https://github.com/k2-fsa/sherpa-onnx/releases/download/speech-enhancement-models/gtcrn_simple.onnx) `sha256-53YDrAwj2sMifdLXE1s6WFy+4meQSK7PqIZlfTrhtTQ=` |

The install process verifies the SRI hash and byte count over HTTPS and checks archive members against the allowlist. It writes a manifest with per-file hashes and activates the model atomically through a `current` symlink to `versions/<id>/<version>-<digest12>`. Managed models are verified when loaded. If the daemon already holds a model, reload the engine or restart the daemon after activating a replacement. `voiceless model list --json` reports `license_status`. Verify the license independently before redistributing.

In a build with the GGUF engine, `voiceless model import ./model.gguf` validates
the file with the CPU decoder and prints its model ID. Select it on the
console's engine page or set `[local] model` to that ID. Running engines
hold a lease on their models until they switch or stop.

For a quiet or distant microphone, run `voiceless model install gtcrn` and set
`[local] denoise = true` with the `local-offline` backend. The console also
exposes this setting on the recognition page. Enhancement runs before speech
detection and decoding. Saved session audio comes from the original microphone
stream. See the measured conditions in the [voice research notes](docs/wechat-voice-research.md).

For faster live text with a Qwen ONNX or GGUF primary model, install SenseVoice
with `voiceless model install sense-voice-int8` and set `[local] fast_preview = true`.
Reload the daemon engine to apply the setting. SenseVoice runs on the CPU and
produces the live preview. The selected Qwen model transcribes closed segments
for final text. Preview text can differ from the final transcript. The standard
`voiceless-cpu` package supports `qwen3-asr-0.6b-int8` with this setting.

On x86-64 Linux, use the Bun package or `nix run .#voiceless-vulkan -- doctor`
from a checkout. Both builds can use the system Vulkan driver. Install
`silero-vad` and a Qwen GGUF model, then set `[asr] streaming_backend =
"local-offline"`. The default `[local] provider` is `auto` in both builds.
It picks an available GPU and falls back to CPU. Set `provider = "vulkan"`
to require a Vulkan device.

On an x86-64-v3 CPU, `nix run .#voiceless-cpu-avx2 -- doctor` checks the
package with an AVX2 GGUF engine. Its default provider is `cpu`.
Choose `model = "qwen3-asr-0.6b-gguf"` for lower finalization latency if its
accuracy meets your needs. In the recorded Mandarin comparison, 0.6B finished
sooner but made more transcription errors. [Model comparison](docs/wechat-voice-research.md#qwen-final-model-size-on-real-recordings)

Home Manager users can select Vulkan with
`programs.voiceless.package = inputs.voiceless.packages.${pkgs.system}.voiceless-vulkan`.
The same setting accepts `voiceless-cpu-avx2` for CPU GGUF or `voiceless-cpu`
for the standard CPU build.

## Migration from type4me-linux

Voiceless uses only XDG directories with the `voiceless` name. It never reads, moves or deletes the old `type4me-linux` directories. To migrate manually:

1. Configuration. Copy the `[cloud]` section from `~/.config/type4me-linux/config.toml` to the new file. Set `streaming_backend` to `cloud-realtime` or `local-streaming`. The old values are removed.
2. Models. Run `voiceless model install streaming-paraformer-bilingual-zh-en`. The catalog is independent; Voiceless does not reuse old files.
3. History. Voiceless does not import the old SQLite history. Export it to CSV with the old tool if you need it.

Rollback: install the old `type4me-linux` release again. The two applications never touch the state of each other.

## Design

One binary with layered boundaries. `coordinator::run_session` is the only orchestration boundary of a realtime session. Each environment (capture, transport, injector, processor, history, sink) is a trait. The CLI and the daemon share one pipeline. Tests replace any side with a fake.

```mermaid
flowchart TB
    main[main.rs CLI / exit codes] --> cmd[command layer: stream, batch, model, mode, history, daemon]
    cmd --> coord[coordinator.rs — single side-effect boundary]
    coord --> cap[capture.rs — pw-record + WavRecorder]
    coord --> rt[realtime.rs — DashScope WebSocket]
    coord --> lasr[local_asr.rs — Sherpa-ONNX online]
    coord --> sess[session.rs — transcript state machine]
    cmd --> hist[history.rs — SQLite schema v2]
    cmd --> web[console/ — loopback axum console inside the daemon]
    cmd --> models[models.rs — pinned supply chain]
    web --> hist
```

Design decisions:

1. **Bounded lossless audio flow.** Chunks enter a queue of 16 slots of 32 ms. If the queue is full, or one send exceeds the 500 ms deadline, the session fails. Voiceless never drops or reorders audio.
2. **Connect before capture.** The ready gate runs before `pw-record` starts. Authentication and connection failures produce no audio.
3. **Fixed stop order, one injection.** Stop new chunks, stop the capture, flush the tail frame, drain the queue in FIFO order, send exactly one `finish`, read the final events, type at most once. Cancel paths type no partial text.
4. **Recording as a decorator.** `WavRecorder` wraps `AudioCapture` and mirrors chunks into a `.partial` file. Only successful sessions finalize the WAV. A mirror failure disables only the saving; it never affects recognition, injection or history. Cancel and drop remove the temporary file. Audio rows and files are created and deleted together.
5. **Parameterized control source.** `stream::run_with_control` receives the command channel. The CLI maps SIGINT and SIGTERM (first signal stops, second cancels). The daemon maps the hotkey Activate and Cancel through a gateway state machine. The gateway allows only one session at a time.
6. **Private XDG persistence.** Configuration keys and the WAL SQLite history use 0600 permissions. Recordings live in `data/audio/`. Managed models activate atomically and are verified when loaded. User data stays outside the Nix store.
7. **Embedded console.** `console/` is an axum server inside the daemon: loopback only, `Host` checked, a token per start, no cross-origin writes, write-only secrets. The frontend is embedded with `include_str!`. Audio URLs contain only the record id; the server reads the file path from the database row.
8. **Strict configuration contract.** Unknown keys are errors. Removed legacy values are rejected; Voiceless never rewrites them silently.

The full runtime, persistence and integration contract is in [`docs/architecture.md`](docs/architecture.md). It includes the session lifecycle diagram and the measured quality gates.

## Development

```bash
just test    # nix develop -c cargo test --all-targets
just lint    # cargo fmt --check + clippy -D warnings
just check   # lint + test + nix flake check -L
just run …   # nix run . -- …
just bridge-test  # Fcitx5 bridge end-to-end test in a private D-Bus session
just ui-test  # GPUI end-to-end tests of voiceless-ui/ (its own crate and dev shell)
just visual-check  # Capture GPUI, web, Tauri and Eww and generate an HTML report
```

The native GPUI client and web console offer five color schemes in light and dark modes. Each client remembers its own choice. See [desktop appearance and visual checks](docs/desktop-client.md).

The real quality gate is `benchmark asr` (CER ≤ 0.02). The real latency gate is `benchmark latency` (stop-to-inject p99 ≤ 1.0 s). Both are documented in `docs/low-latency-rust-plan.md` and the OpenSpec change. Without real credentials or a Wayland injection environment they report skip and never report a pass.

Documentation:

- [`CONTRIBUTING.md`](CONTRIBUTING.md): dev shells, `just` recipes, known build quirks, how to run a session without a microphone, how to add a backend, model, config key or console endpoint.
- [`docs/architecture.md`](docs/architecture.md): process model, session invariants, backends, injection, daemon, console, persistence, packaging.
- [`docs/console-api.md`](docs/console-api.md): every console HTTP endpoint and its security rules.
- [`docs/desktop-client.md`](docs/desktop-client.md): the native GPUI desktop client (`voiceless-ui/`): command line, data sources, and the vendored Blade patch.
- [`CHANGELOG.md`](CHANGELOG.md) and [`SECURITY.md`](SECURITY.md).
- Code: every Rust module starts with a `//!` comment; `cargo doc --no-deps --document-private-items` renders the crate.
- History: `openspec/changes/migrate-voiceless-native-streaming/` (the Rust cutover spec) and `docs/low-latency-rust-plan.md` (the plan that led to it).

## Related

- PipeWire: <https://pipewire.org/>
- Sherpa-ONNX: <https://github.com/k2-fsa/sherpa-onnx>
- XDG Desktop Portal: <https://flatpak.github.io/xdg-desktop-portal/>
