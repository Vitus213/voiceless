## Context

The window owns language and theme. Retained entities own inputs, drafts and selections. New pages currently trigger a window-wide appearance update.

## Goals / Non-Goals

Keep page state and all existing shortcuts. Avoid touching unrelated entities when a new page is initialized. Preserve page-local translation and input palette handling.

## Decisions

Use the existing page factory and a common page method for language and palette. Initialize only the new entity and dispatch real display changes through the retained slots. Keep page-specific hint updates in the page. Avoid global preferences because independent windows and tests have separate state.

## Risks / Trade-offs

A direct jump from capture to review must receive the same language as sidebar navigation. Exercise notification counts on an idle retained page and theme switching on an isolated window.