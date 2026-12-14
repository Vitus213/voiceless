# Tasks

## 1. Reuse boundaries

- [x] 1.1 Reproduce stale lease or segmentation state, test decoder identity and incompatible options, and measure the warm apply baseline.
- [x] 1.2 Centralize decoder selection for foreground, file and revision loads. Reuse compatible primary and preview weights independently.
- [x] 1.3 Apply current leases and segmentation while preserving forced reload and failure recovery.

## 2. Acceptance

- [x] 2.1 Verify cold and warm recognition, live model state, apply peak memory and timings, tests, lint and documented behavior.

## Evidence

Linux debug CPU, private session bus, separate temporary configuration and model locks for each process. Each timing is one observation from posting the saved revision until the console reported activation. The candidate also ran while build checks were in progress. These samples measure configuration changes only.

| Operation | Before | After |
| --- | ---: | ---: |
| SenseVoice hotwords | 5990.49 ms | 29.89 ms |
| SenseVoice process VmHWM after hotwords | 798256 KiB | 488500 KiB |
| Qwen3 0.6B int8 enable preview | 29979.79 ms | 5858.86 ms |
| Qwen3 disable preview | 24025.65 ms | 1.88 ms |
| Qwen3 process VmHWM through both switches | 2924380 KiB | 1573632 KiB |

On activation, `/api/models` added and removed GTCRN with denoising, and preview device availability tracked SenseVoice. Changing the Sherpa thread count and forcing a reload both reloaded the model. An unavailable GGUF target left the previous engine and revision active. The two original selection tests failed before implementation. All three contracts now pass, as do `just lint`, `just test` (431 passed) and both opt-in real ASR tests.
