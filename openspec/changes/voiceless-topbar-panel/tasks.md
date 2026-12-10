# Tasks: voiceless-topbar-panel

- [x] Add `png` dependency to `voiceless-ui/Cargo.toml`
- [x] TDD Red: add unit tests for `render_donut_png` (PNG signature, 2x dimensions, non-empty pixels, empty-slice fallback) and `build_summary_json` (schema fields, spark7 length, provider percentages)
- [x] Implement `chart::render_donut_png` and `data::build_summary_json`, wire `--donut` and `--summary-json` CLI flags in `voiceless-ui/src/main.rs`
- [x] TDD Green: verify `just ui-test`, `cargo clippy --all-targets -- -D warnings`, `cargo build --release`
- [x] Create `voiceless-panel.luau` (attached panel with `ui.scroll`), register in `plugin.toml`, polish `voiceless.luau` tooltip
- [x] Restart `noctalia.service` and verify live `--summary-json`, `--donut` PNG visual quality, and zero Noctalia plugin errors
