## Context

Both pages bind their own callbacks, sometimes repeating the enabled predicate. An inactive option can still call a handler even when it cannot be reached with Tab.

## Goals / Non-Goals

Keep state changes behind enabled actions without relaxing request-side checks or changing available models.

## Decisions

Use page_action for both pages with a shared context for named controls. Preserve existing selectors. Centralize model policy, messages and progress meters outside page implementations. Keep callbacks rechecking operation-specific preconditions because feed events can arrive between renders.

## Risks / Trade-offs

Verify inactive and active clicks, model installation, settings save and apply, shortcut practice and narrow windows. Rollback is limited to desktop source.
