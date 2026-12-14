## Context

The durable queue holds committed segments. A listing contains each job's progress and total segment count. The browser currently reacts to changes anywhere in that listing.

## Goals / Non-Goals

Avoid large transfers and layouts during ordinary reading, without losing full text selection, search, timeline numbering or exports. Native clients remain compatible.

## Decisions

Slice the transcript while taking the existing queue snapshot. Support zero-based offset and limit, with full reads when omitted. Retain the committed total in progress. Offer a keyboard-accessible range picker with the full result as an explicit option. On older consoles slice the full reply locally. Bind results to one active selection, ignore older page requests, and refresh only on relevant changes. Keep export tied to the job.

## Risks / Trade-offs

A full transcript requested explicitly still costs proportional memory. Validate legacy responses, final partial pages, closing in flight, polling and narrow-screen text wrapping.
