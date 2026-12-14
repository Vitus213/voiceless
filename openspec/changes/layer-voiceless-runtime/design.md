# Design

## Context

Configuration revisions live inside Axum handlers, multiple recognizers build the same models and the two recording endpoints have different memory behavior. The web shell holds page logic in a single script. Native pages repeat request handling and UI trees.

## Goals / Non-Goals

Keep local and cloud dictation, offline history, accessible controls, bilingual navigation and existing file formats. Reduce production code and repeated work. Keep the headless binary independent of GPUI and avoid adding a second UI framework.

## Decisions

- **Where do edits belong?** CLI, daemon and HTTP call the same configuration service. The service owns validation, locking, revisions, conflicts and persistence. HTTP translates transport errors. Keep keyed fingerprints, use sharing for immutable data, and retain the bounded revision window.
- **Who owns recognition?** The engine and decoder layers implement model loading and device policy. Callers retain their own session lifetimes, language selection and priority. Avoid a global cache that would pin model weights.
- **How does data reach clients?** A shared recording adapter delivers file chunks on demand. Cache only short-lived GPU readings per server. Keep session data current. Move expensive desktop reads off the render thread and coalesce redundant work.
- **What is visible first?** Preserve navigation and editing contracts. Emphasize status, primary actions, usage and latest results. Extract repeated UI and separate page lifecycle from transport. Keep responsive layouts and reduced motion.
- **How do we compare?** Compare workflows against public product information and use identical inputs and builds for local before/after measurements. Record provenance and unresolved gaps separately from test results.

## Risks / Trade-offs

File errors after headers surface as incomplete streams. Partial content must retain correct lengths. A GPU reading can be briefly stale. Background responses must never overwrite newer selections. Verify these boundaries with behavior tests, existing application suites and visual checks.

## Verification

The [Linux comparison](../../../scripts/asr_benchmark/README.md#2026-12-12-linux-本地控制台对照) uses `a470404` and a candidate built with the same debug profile. It covers console requests in a standalone process and a separate CPU speech replay. The largest measured gains were in seeking within a recording and correcting the end of a long transcript. The replay produced identical text and similar time to final text. It did not measure delivery into another application.

The [client and runtime checks](tasks.md#evidence) cover both local model tests and the embedded browser build. The three production source trees shrank by 1,233 lines overall (1.84%). The embedded assets grew by 2,318 bytes (0.95%). Moving configuration code out of HTTP handlers accounts for part of the reduction within the console module. Use the combined source count when comparing iterations.

The [workflow comparison](../../../docs/architecture.md#product-workflow-comparisons) identifies open questions for each product. Establish comparable hardware, audio, languages and target applications before drawing conclusions about cross-product performance. The Linux checks do not establish macOS or Windows behavior, idle memory with a resident model, or cloud recognition latency.
