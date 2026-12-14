# Design

## Context

The history page can contain 100 recordings. The browser currently downloads all their PCM and constructs editors, scrubbers and revision actions before expansion. The native viewer downloads and scans a whole WAV when a user opens its transcript.

## Goals / Non-Goals

- Share bounded preview work, preserve the recording and all playback and text operations.
- Leave recording formats and the storage schema unchanged.

## Decisions

Use the existing RIFF reader and the blocking pool to produce up to 900 normalized min/max pairs. The native viewer requests 100. Cap concurrent scans and stop work on client disconnect. A header-only sample would miss isolated speech and a precomputed index would need lifecycle management.

Web observes row visibility, builds details on first interaction, and wires seeking independently of the optional preview. Old search results release their subscriptions. Native fetches the summary when opening details and prepares the playback file on the first play gesture. Ignore completions for closed details. Preserve playback if an older daemon lacks preview support.

## Risks / Trade-offs

Previewing and then playing reads the file twice on the host. The first native play includes the download. Avoid unbounded client requests, verify offscreen behavior and test against real retained WAVs, including old history with unknown duration.
