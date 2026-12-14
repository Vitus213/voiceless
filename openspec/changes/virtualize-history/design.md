## Context

The desktop history page accumulates 50-record cursor pages. Each record has a variable-height summary and metadata. The app shell shares one scrolling column across pages.

## Goals / Non-Goals

Limit per-frame work and preserve the reading position without breaking filters, narrow windows, paging or selection. Keep loaded data available for the existing detail and export operations. This change does not bound the entire result data set.

## Decisions

Use GPUI's variable-height list with header controls and a paging footer, so filters, records and paging remain reachable in a single scroll gesture. Fixed heights could clip metadata at narrow widths. Give the picker and browser separate scroll states. Keep selection in the existing set of record IDs. Invalidate rows for a new search, append new rows at the previous footer and let GPUI remeasure on width changes.

## Risks / Trade-offs

Virtual rows have a shorter lifetime. Exercise actual wheel and pointer events, crossing page boundaries and opening details before returning. Validate the whole window in both wide and narrow layouts. Compare rendered row counts rather than inferring RSS changes from UI work.
