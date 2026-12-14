## Context

The API publishes installed and devices separately. A GGUF file may be installed on a build without GGUF. File and history selectors currently check only kind and installation.

## Goals / Non-Goals

Move the transport contract into the client. Keep catalog management, provider policy, first use, history selection and cloud opt-in behavior local to their consumers. Do not cache installation progress.

## Decisions

Move model metadata, list and install calls into the native API. Share a background query for installed offline choices. Exclude explicit empty device arrays, preserve compatibility with older file/history responses omitting devices. Fall back to the id when the name is empty. Read the cloud model using a small typed response instead of parsing unrelated settings into dynamic values.

## Risks / Trade-offs

Older clients may omit metadata. Test the missing and empty device cases separately. The cloud model query still transfers the configuration when no editor can revalidate it. The complete catalog remains available for management.
