## Context
The four surfaces use distinct renderers and share parts of the build tree.

## Goals / Non-Goals
Run on isolated virtual displays without personal data or microphone input. Avoid changing application code or requiring exact font rasterization.

## Decisions
Run builds and captures serially. Give each suite a fresh directory, check its exit code, report and real decoded images, then render local HTML, Markdown and JSON. Exercise the native toolbar, geometry and persisted display settings through real pointer and keyboard events.

## Risks / Trade-offs
GPU, font and virtual display availability vary. Fail explicitly if capture is unavailable. Keep evidence for diagnosis and use bounded startup waits.
