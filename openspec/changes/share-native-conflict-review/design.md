## Context

ConfigDraft owns the masked base, pending edits and conflicting revision. The five views already use one conflict component, which currently formats entire JSON values every frame.

## Goals / Non-Goals

Bound the amount of text laid out for large collections. Preserve the meaning of use current and overwrite, field-level saves, and page-specific validation. Do not change the daemon or introduce another configuration mirror.

## Decisions

Compare arrays by position and nested collections by key. Present changed values in a small shared page with field paths. Keep scalar values and secret presence indicators readable. Compute the comparison on demand and reuse the visible rows until navigation or edits. Preserve the full draft for resolution. Use the existing page controls and background request helper. Keep revision and response handling together across pages.

## Risks / Trade-offs

An insertion can change many positions. Reviewing a different page may scan the collection again. Long individual scalar fields still require their own layout. Validate nested edits, page boundaries, masked values, and both resolution decisions.
