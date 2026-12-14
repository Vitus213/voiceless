## Context

Even one long unbroken paragraph can stall GPUI layout. Limiting the list payload cannot fix a selected record's layout.

## Goals / Non-Goals

Keep a readable amount of text on screen and every part accessible. Do not change export, correction content or storage.

## Decisions

Render short texts directly. For longer passages, keep an independent position per field and cut at Unicode grapheme boundaries. Reset positions on record or comparison replacement. Put the toolbar before the transcripts. Keep full text outside the display slice for copy and write operations.

## Risks / Trade-offs

Reading longer texts requires navigation. Verify both page directions and the final partial page. Avoid scanning earlier pages during redraw. Check both server generations in isolation.
