# Tasks

## 1. History previews

- [x] 1.1 Reproduce eager loading and cover service and client boundaries.
- [x] 1.2 Reuse WAV parsing for bounded previews, defer web detail creation and use playback-only downloads on desktop.
- [x] 1.3 Verify both clients and service, measure transfer and DOM costs and document behavior and limitations.

## Evidence

Chrome, 1280 × 720, Linux debug builds. Each of 100 synthetic rows references the same 11-second speech fixture. Before interaction, recording and preview response bodies totaled 35,204,400 bytes across 100 WAV requests before this change and 91,232 bytes across four preview requests after it. Row descendants fell from 6,000 to 2,800. These counts measure transfer and DOM work, not RSS. Previews still scan the original PCM on the host. The expanded waveform had painted pixels and no viewport overflow at 1280, 375 and 320 px.

The X11 desktop opened an old record with null duration. There was no WAV handle until Play. Playback reached 0:11 on an isolated ALSA null device and returning to history released the file. Clippy, formatting, 433 default Rust tests, 111 desktop tests, the native build and 48 browser tests passed. The padded WAV test moved to the service. Production code across the affected files fell by one line and the embedded assets by 393 bytes.
