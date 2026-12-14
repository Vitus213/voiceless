## Context

Opening the file page with a large vocabulary can transfer megabytes unrelated to recognition. Model installation does not guarantee the daemon build supports the model.

## Goals / Non-Goals

Avoid unnecessary settings data and align model selection without changing upload, consent, editing, or engine management.

## Decisions

Use GET /api/config?cloud_model_only=true so old consoles still send a compatible full response. Reuse checked configuration loading in a blocking worker. Build a response containing only cloud.model with private no-store caching, without a revision or an editor baseline. Leave regular reads and validation unchanged. Share the web catalog model type and eligibility logic. For older consoles, omitted device metadata remains eligible for jobs and history only.

## Risks / Trade-offs

A cold read still validates all TOML. Exercise invalid configuration, secret-bearing files, missing devices and empty device arrays. Compare transfer on the same settings.
