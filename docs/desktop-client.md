# Voiceless desktop client

`voiceless-ui/` is a native desktop client for the `voiceless` daemon, built
with [GPUI](https://www.gpui.dev) (Zed's GPU renderer). It renders with
Vulkan through Blade. D-Bus provides runtime discovery and basic controls,
and the authenticated loopback console API provides the richer runtime
state, settings, and workflows. The client draws its own interface without
embedding a browser.

It is a separate crate on purpose. `rust/` stays a headless binary with no
GUI dependencies, so its Nix, Bun, and glibc 2.35 packages are unchanged.

It is not the packaged desktop host. `voiceless-desktop` (`desktop/`,
Tauri 2) shows the web console from `frontend/` in a window; `voiceless-ui`
draws its own interface and runs from a checkout. No package installs it.

## Build and run

```sh
just ui-build   # nix develop .#ui -c cargo build
just ui         # run the window
just ui-tray    # start without the window; a StatusNotifierItem tray icon opens it
just ui-test    # GPUI end-to-end tests
```

All four run inside the `ui` development shell from `flake.nix`, which
provides the Wayland, Vulkan, and fontconfig libraries. The shell sets no
`CARGO_TARGET_DIR`; artifacts land in `voiceless-ui/target/`.

## Command line

| Argument | Effect |
| --- | --- |
| `--tab <page>` | Open a page (default `overview`). The legacy `settings` argument opens Recognition engine. |
| `--light` | Start in the light theme instead of the dark one |
| `--tray` | Start in the tray without opening the window |
| `--summary-json` | Print the compact statistics summary as JSON and exit |
| `--donut <PATH> [--size N]` | Write the HiDPI donut chart as a transparent PNG and exit |
| `--ctl <action>` | Run `toggle [--mode ID]`, `start [--mode ID]`, `stop`, `cancel`, `pause`, `resume`, `repaste`, or `status` and print one JSON result |

`--summary-json` and `--donut` need no window. Shell integrations call them:
a top-bar widget reads the JSON, and its popup shows the PNG. `--size` is the
logical size in pixels, clamped to 64–512; the PNG is rendered at twice that
size and written to `<PATH>.tmp` first, then renamed.

Page IDs are `overview`, `live`, `history`, `setup`, `engine`, `vocabulary`,
`modes`, `hotkeys`, `jobs`, `meetings`, `review`, `annotation`, and `diagnostics`.
`--summary-json` reports `source` as `runtime` or `history`. `--ctl` exits with
code `0` for success, `1` for a runtime failure, or `2` for invalid arguments.

## What the window shows

- **Overview and Live** show dictation statistics, activity, recent records,
  transcript, level, active engine, output steps, and expandable logs. The
  persistent dictation bar starts, stops, cancels, pauses, resumes, and repastes.
- **First phrase and Recognition engine** cover microphone setup, practice,
  backend selection, and model management.
- **Vocabulary, Modes and prompts, and Shortcuts and typing** edit dictionaries,
  processing rules, shortcuts, and delivery settings. Save sends changed fields
  with the current revision. Apply activates the saved revision. A conflict
  keeps the draft and shows the daemon's current values. Credential replacement
  fields open blank.
- **History, File transcription, Meeting capture, and Meeting review** cover
  searchable dictations and versions, file jobs, and meeting recordings and
  transcripts. Audio playback uses local temporary files.
- **Screen annotation and Diagnostics** capture through the desktop portal,
  annotate screenshots, and inspect the runtime, logs, and benchmark results.

Use `Ctrl+K` to search pages and settings. `Tab` and `Shift+Tab` move focus.
When the window itself has focus, `1`–`4` switch tabs, `r` refreshes, and `t`
switches theme. Display settings remember English or Simplified Chinese and
reduced motion in `$XDG_CONFIG_HOME/voiceless-ui/display.json`.

With `--tray` the window starts closed. The tray can open pages or control
dictation. When dictation is active, quitting offers the choice to wait or
cancel before closing.

## Data sources

| Source | Use |
| --- | --- |
| D-Bus `dev.voiceless.Daemon` | Discover `ConsoleUrl` and support basic dictation controls when the console is disabled |
| Loopback console HTTP and SSE | Revisioned settings, runtime state, statistics, history, and task operations |
| `$XDG_DATA_HOME/voiceless/history.sqlite3` | Read-only statistics fallback |
| D-Bus `org.fcitx.Fcitx5`, `/voiceless` | Manual typing fallback through `GetTypingStats` on `dev.voiceless.Fcitx5Bridge1` |
| `$XDG_DATA_HOME/voiceless/typing_stats.json` | Manual typing fallback when the bridge is unavailable |
| `$XDG_CONFIG_HOME/voiceless/config.toml` | Console address and read-only fallback metadata |

The desktop reconnects to the event stream after a daemon restart, refreshes
the loopback token, and discovers a new console address if the port changes.

## Modules

| File | Responsibility |
| --- | --- |
| `main.rs`, `app/` | Entry point, window, navigation, session state, and tray actions |
| `api/` | Loopback HTTP, events, statistics, and D-Bus controls |
| `pages/`, `ui/` | Desktop pages, controls, text input, and translations |
| `platform/` | File pickers, screenshot portal, clipboard, and audio |
| `data.rs` | Read-only local statistics, summary JSON, and D-Bus event fallback |
| `chart.rs` | Donut chart for GPUI and for the PNG export |
| `theme.rs` | Dark and light palettes |
| `assets.rs` | Embedded SVG icons |
| `tray.rs` | StatusNotifierItem tray icon (`ksni`) |

## Vendored Blade patch

`voiceless-ui/vendor/blade-graphics/` is `blade-graphics 0.7.1` with one
change, wired in through `[patch.crates-io]`. On Wayland with NVIDIA 595, the
first `zwp_linux_dmabuf_feedback_v1.done` makes `acquire_next_image` return
`VK_ERROR_OUT_OF_DATE_KHR`. Upstream then returns `image_index: None` and
skips every later `present()`, so the window freezes on its first frame. The
patch keeps the swapchain creation parameters and recreates the swapchain in
place when that error arrives.

Remove the patch when an upstream release includes the same fix.

## Tests

`just ui-test` runs `#[gpui::test]` tests against a real `TestAppContext`:
tabs are switched with keystrokes, and layout is asserted through
`debug_selector` names and `debug_bounds`. `VoicelessApp` is built by the
test-only `test_app` helper with hand-written statistics and no daemon.
A new test needs a `debug_selector` on the element it measures.

Layout rules the tests pin:

- Single-line text that truncates uses `line_clamp(1)`, not
  `whitespace_nowrap()` with `text_ellipsis()`. GPUI caches a text layout by
  its wrap width, and the non-wrapping form has none, so a label first
  measured at zero width keeps that measurement.
- An element that should fill the window height is sized by flex layout
  (`flex_1` in a column flex container). Taffy lays out block children with
  an indefinite parent height, so a percentage `min_h_full` or `h_full`
  resolves to nothing there.

## Limits

- Linux is the verified desktop target. The tray requires a StatusNotifierItem
  host. Screen capture and file pickers require a desktop portal.
