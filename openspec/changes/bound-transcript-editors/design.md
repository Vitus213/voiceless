## Context

The desktop holds a full revision for saving, replay and summaries. The outer view scrolls the whole page. Nesting a second scrolling list inside it complicates keyboard focus and editor lifetimes.

## Goals / Non-Goals

Bound simultaneous editing controls and layout work while retaining every segment, original, draft and action. Keep existing server contracts and undo the change by reverting the desktop alone.

## Decisions

Share first, previous, next and last controls with the vocabulary editor. Keep the visible range local to the selected result. Preserve position when results grow and clamp after shrink. Use a separate meeting draft for manual speaker labels and corrected text across ranges. Keep title, highlights and selections scoped to a meeting revision. Recreate only visible paragraph controls, with global speaker renames also covering unopened ranges. Keep modified fields on a rejected save and preserve server order in mutations.

## Risks / Trade-offs

The client still reads the full JSON. Navigating pages adds clicks. Check actual positions on narrow windows and cover the short last page, edits across boundaries, selections, refresh and switching results.
