# Proposal

## Why

The CLI and daemon depend on HTTP settings code. Recording playback buffers entire files. The desktop and browser duplicate presentation and refresh work. These costs grow with recording size and dashboard activity.

## What Changes

- Give configuration storage and recognition setup one owner per concern. Keep transport and display logic in adapters.
- Stream recordings, reduce redundant probes and repeated computation, and measure memory and latency on fixed inputs.
- Simplify desktop and web views, prioritize dictation and recent results, and eliminate duplicate code and unnecessary background work.
- Track comparable dictation workflows and reproducible regression checks across iterations.

## Capabilities

### New Capabilities

- `responsive-dictation`: Consistent, efficient access to recording, history and runtime state across clients.

### Modified Capabilities

None.

## Impact

Rust runtime, embedded browser console, GPUI client and their tests. Preserve persisted data, CLI and HTTP contracts, local operation and independent packaging.
