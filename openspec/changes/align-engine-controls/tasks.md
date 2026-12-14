# Tasks

## 1. Model selection

- [x] 1.1 Capture current failures in Playwright and GPUI for supported segment limits.
- [x] 1.2 Share model constraints across settings and setup. Preserve implicit defaults and refresh usage after activation.
- [x] 1.3 Check browser and native flows, live layout, saving and documentation.
- [x] 1.4 Keep model action help within the window, including the long message on builds without GGUF.
- [x] 1.5 Keep native filter labels readable and verify selection in a crowded catalog.

## Evidence

The isolated daemon saved 25 seconds when switching from 45 seconds on GGUF to SenseVoice CPU. Enabling and disabling denoising updated GTCRN usage and removal availability. The 1280 px layout went from 126 px of extra scroll width to zero. The 375 and 320 px views also fit. In the 540 px GPUI scroll column, the initial `zh` and `CPU` targets were each 24 px wide and wrapped to two and three lines. The corrected targets passed layout and click tests. A 1264 px live window showed two rows of language filters and single-line device codes. All 46 browser tests and 109 native tests passed.
