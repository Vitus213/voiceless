# Tasks: fcitx5-manual-typing-stats

## 1. Fcitx5 Bridge (TDD)

- [x] 1.1 Add failing live E2E tests in `rust/tests/fcitx5_bridge_live.rs` verifying `GetTypingStats`, an input-method commit counting as `ime_chars` (the keyboard engine composes a dead key and a letter), Voiceless self-commit exclusion, direct printable key counting, Ctrl shortcut exclusion, password-field exclusion for keys and commits, and the reload of a seeded `typing_stats.json` followed by its `0600` rewrite.
- [x] 1.2 Implement `TypingStatsStore`, event watchers (`InputContextCommitString`, `InputContextCommitStringWithCursor`, `InputContextKeyEvent`), Voiceless self-commit RAII guard, `GetTypingStats` D-Bus method, and atomic `0600` JSON persistence in `fcitx5-bridge/voiceless-bridge.cpp`.
- [x] 1.3 Run `just bridge-test` and verify all existing + new live bridge tests pass.

## 2. Voiceless UI & CLI Integration (TDD)

- [x] 2.1 Add failing tests in `voiceless-ui/src/main.rs` for `typing_stats.json` parsing, missing-file fallback, merged `--summary-json` fields (`manual_today_chars`, `voice_share_pct`, `spark7[].manual_chars`), and voice-vs-manual donut rendering.
- [x] 2.2 Implement `TypingStats` loader (D-Bus `GetTypingStats` + `typing_stats.json` fallback), `StatsSnapshot` / `DailyBucket` extensions, `--summary-json` and `--donut` updates, and GPUI Overview Voice vs Manual metrics/chart in `voiceless-ui/src/data.rs` and `voiceless-ui/src/main.rs`.
- [x] 2.3 Run `just ui-test`, `cargo clippy --manifest-path voiceless-ui/Cargo.toml --all-targets -- -D warnings`, and `cargo build --release --manifest-path voiceless-ui/Cargo.toml`.

## 3. Noctalia Panel, Docs & Verification

- [x] 3.1 Update `~/nix-config/home/linux/gui/base/noctalia/plugins/desktop/voiceless-panel.luau` and `voiceless.luau` to display today's voice vs manual counts, voice share %, and IME/direct breakdown; reload `noctalia.service`.
- [x] 3.2 Update `CHANGELOG.md` and `docs/` with the new Fcitx5 manual typing stats behavior and D-Bus method.
- [x] 3.3 Run live smoke verification (`voiceless-ui --summary-json`, `--donut`, visual check of generated PNG) and report how to deploy the rebuilt `voiceless-fcitx5-bridge` to the live desktop Fcitx5.
