# Tasks

## 1. Session lifecycle

- [x] 1.1 Exercise a lagging observer, cancellation and silence with real session state and measure baseline idle activity.
- [x] 1.2 Wait for task completion, keep pending settings safe and collect final metrics before idle without replaying JSON.

## 2. Desktop client

- [x] 2.1 Reproduce disclosure of malformed response values and protect typed response failures.
- [x] 2.2 Remove intermediate response trees where the native client knows the reply schema.

## 3. Verification

- [x] 3.1 Check daemon and client contracts, live session status, idle activity and code size. Update public documentation and validate the change.

## Linux verification

- The lag test failed before the fix because the final metrics were unavailable. The desktop test exposed the rejected private text before typed error redaction. Both passed after the changes.
- The debug daemon ran on a private session bus. The main thread's `voluntary_ctxt_switches` in `/proc/<pid>/status` increased by 47, 48 and 47 over three consecutive one-second idle intervals after `layer-voiceless-runtime`. The same measurement now yields 0, 0 and 0. This measures one thread only. It does not measure power consumption.
- SenseVoice CPU with fixture playback and injection disabled produced 101 characters. The ready-to-stop interval was 12.50 s and finalization took 128 ms after stop. `finalized` was followed by `session`, `/api/status` matched, cancellation preserved the result and the desktop read it from the runtime. RSS was 483,424 KiB after loading and 507,732 KiB after completion. The model remains warm.
- Formatting and Clippy passed. The default Rust run passed 428 tests. Both opt-in model tests passed separately. The native build, 106 native tests and 44 browser tests passed. The Rust daemon source under `rust/src` lost 65 production lines relative to the preceding change, excluding test files and `#[cfg(test)]` items.
