## Why

Cloud backends duplicate WebSocket workers. Queuing a close still allows a subsequent audio call to succeed before the worker consumes it. Doubao can also accept a partial packet without consulting the writer.

## What Changes

Share transport ownership, preserve protocol-specific readiness and framing, close admission when cancelled and reduce packet copies.

## Capabilities

### New Capabilities

- `cloud-stream-lifecycle` defines ordered WebSocket writes and cancellation.

### Modified Capabilities

None.

## Impact

DashScope and Doubao client sessions, protocol tests and benchmarks. Local inference and daemon configuration stay unchanged.
