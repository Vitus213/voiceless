# Voiceless desktop client

`voiceless-ui/` is a native desktop client for the `voiceless` daemon, built
with [GPUI](https://www.gpui.dev) (Zed's GPU renderer). It renders with
Vulkan through Blade, reads the daemon's files directly, and talks to the
daemon over D-Bus. It has no browser, no WebView, and no dependency on the
web console.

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
| `--tab overview\|live\|history\|settings` | Tab to open on (default `overview`) |
| `--light` | Start in the light theme instead of the dark one |
| `--tray` | Start in the tray without opening the window |
| `--summary-json` | Print the compact statistics summary as JSON and exit |
| `--donut <PATH> [--size N]` | Write the HiDPI donut chart as a transparent PNG and exit |

`--summary-json` and `--donut` need no window. Shell integrations call them:
a top-bar widget reads the JSON, and its popup shows the PNG. `--size` is the
logical size in pixels, clamped to 64–512; the PNG is rendered at twice that
size and written to `<PATH>.tmp` first, then renamed.

## What the window shows

- **Overview.** Today's dictated and manually typed characters, streak,
  activity heatmap, 14-day chart, engine breakdown, and the most recent
  dictations.
- **Live.** Transcript, level meter, and the start, stop, and cancel controls.
  The stage fills the window height.
- **History.** Filterable list of saved dictations with copy and delete.
- **Settings.** Engine, injection method, and the history, audio, and text
  switches. Changes are written to `config.toml`.

Keys: `1`–`4` switch tabs, `r` refreshes, `t` switches theme.

With `--tray` the window starts closed. Clicking the tray icon toggles it, and
its menu opens a tab, starts or stops dictation, or quits.

## Data sources

| Source | Use |
| --- | --- |
| `$XDG_DATA_HOME/voiceless/history.sqlite3` (WAL) | Statistics and history, read directly |
| `$XDG_DATA_HOME/voiceless/typing_stats.json` | Manual typing statistics when Fcitx5 does not answer |
| `~/.config/voiceless/config.toml` | Settings, read and patched |
| D-Bus `dev.voiceless.Daemon` | Session state and control |
| D-Bus `org.fcitx.Fcitx5`, `/voiceless` | `GetTypingStats` on `dev.voiceless.Fcitx5Bridge1` |

`config.toml` is patched with `toml_edit`, so comments survive, and is kept at
mode `0600`.

Before the window opens, `query_initial_daemon_state` calls the daemon's
`Status` method with a 350 ms bound and reports `down` when nothing answers,
so a missing daemon does not delay the window. The daemon bridge is then one
worker thread with a two-thread Tokio runtime. It subscribes to the daemon's
`Event` signal and sends `Toggle`, `Stop`, and `Cancel`. Each event is parsed
into a `DaemonEvent` and handed to the UI through a channel that the UI polls
every 60 ms. A failed call becomes a note on the Live tab.

## Modules

| File | Responsibility |
| --- | --- |
| `main.rs` | Window, tabs, key handling, tray loop, command line |
| `data.rs` | SQLite reader, `config.toml` patcher, D-Bus bridge, summary JSON |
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

- Only Linux is exercised. The tray needs a StatusNotifierItem host.
- The client reads `history.sqlite3` and `config.toml` in the daemon's
  on-disk format. A change to either needs a matching change here.
- Settings changed elsewhere appear on the next refresh (`r`), not
  immediately.
