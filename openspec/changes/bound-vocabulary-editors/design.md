## Context

1,024 hotwords and 128 entries of each paired type create 1,536 input entities. A real debug window reached 202,804 KiB anonymous residency on this fixture.

## Goals / Non-Goals

Bound input count and avoid serializing unchanged lists on each keystroke. Keep the console schema, imports and conflict resolution intact.

## Decisions

Use one editor and six rows per page. A shared row schema selects fields, labels, empty rows and settings paths. Page-relative controls retain absolute indices. A category or scope change resets position. Adding focuses the appended item and deleting clamps to a valid page. Keep saved values immutable. Reuse the local changed array across edits. Preserve pending-save behavior and removal of reverted fields. Read scope labels without decoding every dictionary. Keep save reachable before the paged editor.

## Risks / Trade-offs

Paging adds clicks but avoids mounting every input and losing keyboard focus during scrolling. Include first and last navigation. Changing the first entry still requires a local field copy. Save and export still serialize complete changed collections. Compare the same isolated console, theme and fixture before and after.
