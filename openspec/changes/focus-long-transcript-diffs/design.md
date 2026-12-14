## Context

The web console allocates two Unicode arrays for each compared revision before checking its four-million-cell limit. A large shared introduction or ending can make a small edit look like a full rewrite.

## Goals / Non-Goals

Bound detailed alignment, avoid expanding common context, preserve both texts and the existing tie break for comparisons within the original budget. Keep the existing plain-text comparison UI and Unicode scalar semantics.

## Decisions

Skip equal prefixes. Only for inputs beyond the original comparison budget, also split off equal suffixes without crossing a surrogate pair or consuming the prefix twice. Use the existing bit matrix on the remaining middle when it fits. Emit a deletion and insertion for only the middle otherwise. Handle equality and one-sided changes without a matrix.

## Risks / Trade-offs

Repeated characters can admit different valid alignments. Exercise short ties, non-BMP boundaries, unrelated middles and a long local edit. Full text remains in the DOM for selection.
