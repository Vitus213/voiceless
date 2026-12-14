# Design

## Context

The recent list uses a flexible text column and a fixed copy action. The column receives a preliminary zero-width measurement. GPUI's line clamp limits line count but needs explicit ellipsis handling.

## Goals / Non-Goals

Render a legible preview after resize, keep full text for copy and avoid cloning long strings on every frame. Leave the history editor and persisted transcript intact.

## Decisions

Give the preview a single line of space and lay the label out at the final column width. GPUI shortens font runs during truncation. An early zero-width measurement can leave the final line with different font metrics even when the shaped text ends with an ellipsis. Share the original text for copying and show only the first line with a suffix when there are additional lines.

## Risks / Trade-offs

The test font can differ from the native font. Verify a rendered long English dictation in an actual window as well as a narrow layout with mixed scripts.
