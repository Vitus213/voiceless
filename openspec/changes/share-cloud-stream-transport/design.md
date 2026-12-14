## Context

Two backends share bounded command and event queues but differ in readiness, encoding and how many events a response can produce.

## Goals / Non-Goals

Keep the 16/32 and 64/64 capacities, FIFO order, one finish, backend errors, cancellation and fallback. Do not change the recognition state machine, credentials, endpoints or retry policy.

## Decisions

One transport owns the writer queue, the receiver and the workers. Closing admission drops the only sender. The writer drains accepted frames and closes. Protocol state for pending PCM is guarded with the sender so cancellation also discards the unsent tail. Read events from an iterator supplied by each protocol decoder. Encode Base64 into a pre-sized JSON frame and gzip into the final binary frame. Preserve commit-after-send for partial packets.

## Risks / Trade-offs

Keep reader and writer independent under backpressure. Exercise drop, cancellation, remote close, malformed responses, packet boundaries, ordering and existing benchmark replay with loopback peers. Measure encoding separately from network latency.
