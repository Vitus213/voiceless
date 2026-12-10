# Voiceless Agent & Repository Conventions

## 1. Workflow: OpenSpec + Wayfinder + Test-First (TDD)

Every new feature, architectural change, or non-trivial UI/behavior modification in this repository MUST follow this workflow:

1. **Explore & Plan with OpenSpec + Wayfinder**:
   - Project-local skills live in [`.agents/skills/`](.agents/skills/) (`wayfinder` and `openspec-*`).
   - Use **OpenSpec** (`openspec-explore` / `openspec-propose` / `openspec-new-change`) to define the proposal, design, delta specs, and task checklist under `openspec/changes/<change-name>/` before writing implementation code.
   - Use **Wayfinder** (`wayfinder`) to break down exploration, design tradeoffs, and execution steps clearly.
2. **Test-First (Red → Green → Refactor)**:
   - For every bug fix or new capability, write a failing automated test **before** implementing the fix/feature:
     - Core Rust daemon/CLI/API: integration/contract tests in `rust/tests/` (using fakes in `rust/tests/common/mod.rs`).
     - Native GPUI desktop app (`voiceless-ui/`): GPUI E2E tests using `#[gpui::test]` (`TestAppContext` / `VisualTestContext`) simulating real pointer clicks, keyboard shortcuts, and state transitions, run via `just ui-test`.
     - Web console (`frontend/`): the Playwright suite in `frontend/e2e/`, run with `just e2e` after `just test` builds the binary.
   - Verify the test fails (or reproduces the defect) before the change and passes after the change, with zero skipped or relaxed assertions.
3. **Verify Live Surface**:
   - Run `just lint` / `just test` for `rust/` changes, and `just ui-test` + `just ui-build` + a live visual check of the changed surface for `voiceless-ui/` changes.
   - Keep `CHANGELOG.md` and `docs/` updated in the same change.

## 2. Architecture Boundaries

- `rust/` (`voiceless` binary): headless daemon, CLI, ASR backends, D-Bus service, and embedded web console. Must remain zero-GUI-dependency for clean Nix & Bun/glibc 2.35 packaging.
- `voiceless-ui/`: standalone native GPU desktop client (Zed's GPUI) connecting directly to local SQLite (`history.sqlite3`), `config.toml`, and `dev.voiceless.Daemon` over D-Bus.
