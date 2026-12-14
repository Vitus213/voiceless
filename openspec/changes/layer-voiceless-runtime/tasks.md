# Tasks

## 1. Runtime

- [x] 1.1 Separate configuration persistence from HTTP and remove repeated baseline copies.
- [x] 1.2 Share offline recognition setup and reduce redundant model work.
- [x] 1.3 Stream history and meeting playback through one range implementation and coalesce GPU probes. Cover boundary cases with tests.

## 2. Clients

- [x] 2.1 Simplify the web shell, dashboard and refresh lifecycle. Check responsive layouts and keyboard use.
- [x] 2.2 Consolidate desktop presentation and request handling. Keep blocking stats work off the UI thread and check stale updates.

## 3. Acceptance

- [x] 3.1 Run runtime, client and browser checks and record visual evidence, resource measurements and code counts.
- [x] 3.2 Document the boundaries and user-visible changes, compare product workflows, and record reproducible gates for future iterations.

## Evidence

- Rust lint and 427 tests passed. Both opt-in local model tests passed separately. GPUI built and passed 105 tests. Chromium passed 44 Playwright tests against the embedded console.
- At 320, 375 and 1280 px, keyboard navigation reached Live and the last recent copy control remained reachable. Native GPUI displayed synthetic history in light and dark windows and consistent offline indicators on Live. The narrow English overview test covers a 390 px window.
- `tokei` code counts for `rust/src`, `voiceless-ui/src` and `frontend/src` were 34,459 → 33,985, 24,792 → 24,007 and 7,942 → 7,968. Counts exclude `tests.rs`, `tests/` and Rust items guarded by `#[cfg(test)]`. The web total includes CSS and JSON. The three embedded assets together grew from 245,281 to 247,599 bytes.
- [Linux workload measurements](../../../scripts/asr_benchmark/README.md#2026-12-12-linux-本地控制台对照) and [public workflow comparison](../../../docs/architecture.md#product-workflow-comparisons) distinguish measured results from open comparisons.
