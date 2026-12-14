## ADDED Requirements

### Requirement: Cloud streams stop accepting audio upon cancellation

Both cloud sessions MUST order accepted frames, reject new audio after cancellation and preserve the backend's readiness and terminal event semantics.

#### Scenario: Cancel with buffered audio
- **WHEN** the caller cancels then submits another chunk
- **THEN** the new chunk fails with BrokenPipe, queued frames precede close and any partial Doubao packet is discarded

#### Scenario: Terminal event
- **WHEN** the peer closes or sends an invalid payload
- **THEN** prior events remain in order and the next read reports a transport error with the cause
