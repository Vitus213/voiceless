## 1. Shared WAV input

- [x] 1.1 Measure the old command and demonstrate excessive reads on a sparse file. Cover metadata, data lengths, error reporting, retry payloads and job decoding.
- [x] 1.2 Share RIFF traversal and cue headers. Remove redundant file and request copies and pending-sample moves.
- [x] 1.3 Verify the runtime, original file uploads and local recognition. Record measured results and limitations and update the architecture guide.

The Linux test thread read 8,388,758 bytes for four PCM bytes before the change. The bounded-read test now passes. `just lint` and `just test` passed with 436 tests, plus the two opt-in Paraformer and Qwen3 CPU tests run separately. The loopback CLI preserved metadata, pipe input and byte-identical retries after replacing the source. A stereo job resumed after one second matched all reference samples at 8, 16 and 44.1 kHz. [Measurements and limitations](../../../scripts/asr_benchmark/README.md#wav-批量转写) cover process RSS and loopback time.
