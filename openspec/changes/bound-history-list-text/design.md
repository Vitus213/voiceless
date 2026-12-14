## Context

The desktop list displays 240 Unicode scalar values, or 110 in the export picker. Virtualization limits mounted controls but does not limit the size of loaded transcript strings.

## Goals / Non-Goals

Bound each list row independently of transcript length. Preserve the regular listing and CLI output. Full text, metadata and versions belong to the selected detail. Keep full-text search and selection by ID.

## Decisions

Share SQL filters, order, cursor and page size. Select a 241-character prefix for one extra character of truncation detection. Use a distinct preview field to prevent accidental use as a final transcript. Read the record and its revisions from the same SQLite transaction. Allow older consoles to serve their usual complete rows. Keep pending, failed and stale responses away from full-text controls.

## Risks / Trade-offs

Detail requires a round trip. A failed request must let the reader retry or return. Measure real transfer and process memory on seeded long rows. Check a Unicode boundary, hidden matches, ordinary rows, versions, paging and exports.
