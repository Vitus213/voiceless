## Context

Only streaming backend and shortcut are read from the local settings snapshot by display code. HTTP discovery reads the console section from the same file.

## Goals / Non-Goals

Keep configuration decisions consistent within each summary call. Preserve fallback defaults and avoid a second read or a cross-request cache. Do not change editor writes.

## Decisions

Deserialize only relevant sections. Separate optional fields so type errors in a sibling do not hide an explicit disable flag. Let the controller supply its own URL and keep the HTTP client responsible for enforcing loopback discovery.

## Risks / Trade-offs

Parsing still scans TOML and uses temporary parser storage. Verify malformed types, missing sections, configured ports, controller overrides and disabled discovery. Compare real summary JSON with a synthetic dictionary.
