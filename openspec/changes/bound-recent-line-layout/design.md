## Context

A record owns shared text used by copy, summary and display. GPUI also shortens text to the available width. History already cuts its reading pages on grapheme boundaries.

## Goals / Non-Goals

Reduce text submitted to the shaper per redraw without changing the complete transcript or the existing 600-grapheme reader.

## Decisions

Share a borrowed grapheme prefix function in the UI layer. Skip leading CR and LF characters in a recent preview, fit up to 240 graphemes from the first remaining line and mark omitted trailing content. Retain width-sensitive clipping and the full shared string for copy. Reuse short input directly.

## Risks / Trade-offs

A single grapheme can span many code points. This limits normal layout work, not the retained record or the length of a single grapheme. Check combining sequences, CRLF, resizing and clipboard behavior.
