# Tasks

## 1. History transfer

- [x] 1.1 Record the pre-change memory failure and add coverage for multi-chunk downloads, expiry and the payload limit.
- [x] 1.2 Stream storage output to a seekable sink, share HTTP file responses and reuse native file downloads for export.
- [x] 1.3 Validate archive contents and peak memory, run runtime and desktop checks, and document trade-offs.

## Evidence

The [64 MiB export check](../../../scripts/asr_benchmark/README.md#大录音导出) failed on the previous build with 65,488 KiB of additional server high-water memory. The new build passed with 1,552 KiB. Download time increased in this single sample. HTTP tests cover expired audio, an oversized payload, full length and the actual WAV contents.

In the original desktop shell, the English export action measured 24 × 306.5 px. The shared page column now passes the 1180 → 390 → 1180 px history test and the 540 px catalog test. On an isolated Linux display, Chrome and the native GTK save dialog both produced valid archives with all 4,194,331 recording bytes. Cancelling the first native save released the temporary file descriptor. Retrying succeeded.

Rust lint and 432 default tests passed. The native build and 111 tests passed. All 46 browser tests passed. With the same production exclusions as the previous measurements, the last three changes together add 43 Rust daemon lines, 29 native lines and 22 web lines. The cumulative estimate is 66,032 production lines, down from 67,193. The three embedded assets total 248,230 bytes.
