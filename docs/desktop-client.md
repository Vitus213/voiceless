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

In the companion Noctalia configuration, hover over the microphone for half a
second to see the ring, seven days of voice and manual activity, and dictation controls.
Move into the panel to scroll recent records. Left click the microphone to open
the native overview or focus its existing window. The hover panel leaves the
keyboard with your current application.

Page IDs are `overview`, `live`, `history`, `setup`, `engine`, `vocabulary`,
`modes`, `hotkeys`, `jobs`, `meetings`, `review`, `annotation`, and `diagnostics`.
`--summary-json` reports `source` as `runtime` or `history`. `--ctl` exits with
code `0` for success, `1` for a runtime failure, or `2` for invalid arguments.

## What the window shows

- **Overview and Live** show dictation statistics, activity, recent records,
  transcript, level, active engine, output steps, and expandable logs. The
  persistent dictation bar starts, stops, cancels, pauses, resumes, and repastes.
  Recent dictations skip leading line breaks and show up to 240 characters
  from one line. An ellipsis marks text beyond that line or the available width.
  The copy button preserves the full transcript and its line breaks.
- **First phrase and Recognition engine** cover microphone setup, practice,
  backend selection, and model management. Opening First phrase during a
  practice session shows the most recent microphone level immediately.
  When you switch to Sherpa, a segment limit above 25 seconds changes to 25
  in the draft. Shorter limits
  and unset defaults stay as they are. The model list updates on activation.
  Filter by language and CPU or GPU together. In narrow windows, the filters
  move to another row so each language code remains readable.
- **Vocabulary, Modes and prompts, and Shortcuts and typing** edit dictionaries,
  processing rules, shortcuts, and delivery settings. Save sends changed fields
  with the current revision. Apply activates the saved revision. A conflict
  keeps the draft and shows the daemon's current values. Credential replacement
  fields open blank. Settings uses the same console connection as the window.
  Each editor checks for changes with the daemon. Unchanged settings, including
  large vocabularies, can be reused across pages. Unsaved edits stay on their page.
  If you edit a submitted field again during a save, the new edit stays in the
  draft. If you change and undo an unrelated field while waiting, the editor
  uses the value returned by the daemon.
  In **Vocabulary**, choose a scope and then **Hotwords**, **Replacements** or
  **Regular expressions**. Each page holds up to six entries. Use **First** or
  **Last** to jump to either end. Adding an entry moves focus to the new row.
  **Save vocabulary** above the editor saves changes across pages and scopes.
- **History, File transcription, Meeting capture, and Meeting review** cover
  searchable dictations and versions, file jobs, and meeting recordings and
  transcripts. Switching tabs pauses periodic updates for the page you leave.
  Transcription jobs and recordings continue. Returning refreshes the list and
  preserves unsaved review edits.
  File results show 24 segments at a time. Meeting review shows six paragraphs.
  Use **First**, **Previous**, **Next** and **Last** to navigate. Edits and
  highlights selections follow you across pages. Renaming a speaker updates
  matching labels on all pages. **Save review** saves changes across the meeting.
  Exports include the full result.
  File transcription and history re-recognition list installed offline models
  that this build can run. A model with no supported devices stays visible in
  Recognition engine. Older consoles that omit device information still offer
  installed offline models in both pickers.
  In **First phrase** and **Recognition engine**, clicking an already selected
  choice leaves the save confirmation or error message in place.
  Opening a history record fetches a small waveform. Play downloads
  the recording to a temporary file and starts playback. Leaving History releases
  the file. Playback also works with older servers that lack waveform previews.
  History loads short previews and searches the full original and final text.
  Open a result to load the complete record and its versions. If that fails,
  retry or return to the list. Loading older records and returning from details
  keep your place in History.
  **Previous** and **Next** let you read long transcripts and compare versions
  a page at a time. **Copy final text** and **Correct** use the whole transcript
  from any page.
  Choose **Selected records** to pick entries from the pages you've loaded.
  Selections persist as you scroll, and **Export to file** stays in view.
  Saving a history export copies the completed download to your chosen path.
  Cancelling the picker releases the temporary download.
- **Screen annotation and Diagnostics** capture through the desktop portal,
  annotate screenshots, and inspect the runtime, logs, and benchmark results.

Use `Ctrl+K` to search pages and settings. `Tab` and `Shift+Tab` move focus.
When the window itself has focus, `1`–`4` switch tabs, `r` refreshes, and `t`
switches theme. Display settings remember English or Simplified Chinese and
reduced motion in `$XDG_CONFIG_HOME/voiceless-ui/display.json`.
New pages use the current theme and language. Changing either updates open
editors in place, including drafts on other tabs.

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

On Linux, `ConsoleUrl` waits for the daemon to finish opening the console.
A disabled console or a failed bind yields an empty address. Other D-Bus
controls remain available. The desktop host bounds discovery by its startup
deadline. When D-Bus is unavailable, an explicit `enabled = false` under
`[console]` disables fallback discovery even if the port is invalid.
`--summary-json` reads the console address, backend and shortcut together once
per invocation.

Overview and the tray load statistics in the background. Changing the date
range while a request is in flight keeps the latest selection. The streak card
shows consecutive days as the main value and all active days in its badge.
Manual typing totals include all valid dates, even those before the selected
range. The desktop ignores invalid dates and treats negative counters as zero
when reading either the runtime or a local snapshot.

When a successful console response has an unexpected format, the desktop
reports the location of the decoding error and omits the rejected value.
When settings change elsewhere, the desktop compares the current values with
your edits. Lists show up to four differences per page, numbered from one.
An insertion can shift every following position. Credentials show only whether
they are set. **Use current values** drops the conflicting edits and preserves
other changes. **Confirm overwrite** retries all edits against the new revision.
Both actions apply across all pages.

The desktop reconnects to the event stream after a daemon restart, refreshes
the loopback token, and discovers a new console address if the port changes.
After a console snapshot arrives, the window receives live text and warnings
through that stream alone. If the stream closes, D-Bus supplies fallback
updates until the next snapshot. Tray-only mode also uses D-Bus.
The tray and connected window wait for messages when idle. Disconnected
windows still retry discovery, and the microphone meter fades after recording.
Closing the last GPUI window on Linux exits the native client, including its
tray. The daemon stays available for hotkey dictation.

## Modules

| File | Responsibility |
| --- | --- |
| `main.rs`, `app/` | Entry point, window, navigation, session state, and tray actions |
| `api/` | Loopback HTTP, events, statistics, and D-Bus controls |
| `inbox.rs` | Wake the window or tray when a background producer queues work |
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
