# Design: Voiceless Top-Bar Attached Panel

## Architecture
- **Rust data & chart provider (`voiceless-ui`)**:
  - `--summary-json`: reads SQLite WAL (`history.sqlite3`), `config.toml`, and D-Bus `Status` (350ms timeout) and prints compact JSON to stdout:
    `{ date, state, today_chars, today_recs, today_dur, total_chars, total_recs, streak, backend, spark7, providers: [{id, label, count, pct}], recent: [{text, chars, time, provider}] }`.
  - `--donut <PATH> [--size N]`: renders a 2x supersampled anti-aliased PNG ring chart using the Warm-Slate / Soft-Sage palette (`#5EC6A8`, `#7AB3F0`, `#E8B968`, `#B39CF0`), with rounded slice gaps and transparent background, written atomically to `<PATH>`.
- **Noctalia Attached Panel (`voiceless-panel.luau`)**:
  - Registered in `plugin.toml` with `width = 360`, `height = 440`, `placement = "attached"`, `open_near_click = true`, `dismiss_on_outside_click = true`.
  - Top: header row (`microphone` glyph, `Voiceless · YYYY-MM-DD`, refresh button, `详情` primary button).
  - Middle: rounded hero card (`surface_container`, `radius = 16`) with 132x132 donut `ui.image` on the left and today's key metrics on the right.
  - Status pill (`surface_container_low`, `radius = 12`): daemon online/recording/offline indicator + active backend.
  - Bottom: `ui.scroll({ flexGrow = 1, gap = 5, align = "stretch" }, rows)` containing engine share rows + recent dictation rows so overflow scrolls smoothly without clipping.
- **Hover Tooltip (`voiceless.luau`)**:
  - Short, balanced lines (<= 24 chars each) to guarantee zero mid-word wrapping in Noctalia's tooltip container.
