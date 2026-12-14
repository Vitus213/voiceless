# Design

## Context

The ZIP writer indexes a growing Vec to patch its local headers. HTTP keeps the whole archive until delivery and native POST requests create a second Vec. GET already downloads to a private file.

## Goals / Non-Goals

Bound application buffers for recording content while preserving selected IDs, filter intersection, archive checksums, Content-Length, filenames, plain formats, library callers, and error status. Keep the browser download UI intact. The archive directory and recording references still scale with entry count.

## Decisions

Give storage a seekable output. Write documents in row order and use streaming CRCs for ZIP entries. Release the database read before copying recordings. The HTTP layer uses a small memory spool that rolls over to an anonymous file. Finish the archive before sending headers so errors can still return JSON. Share the file response path with audio. The native client uses the existing background file transport for POST and GET. Rewind the file before handing it to the destination picker and clean up on drop.

The native window must give the page a usable width on the first layout pass. GPUI can reuse a measurement made at zero width for action labels in scroll columns. Check both compact and sidebar layouts with the history export dialog open.

## Risks / Trade-offs

Large exports require temporary space and extra I/O. On tmpfs the operating system may keep temporary pages in memory. Compare process peaks and report the storage trade-off separately. A direct socket writer would give up pre-response errors and require a different ZIP layout. Keep the 256 MiB payload check before copying and enforce it during copying as well.
