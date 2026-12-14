## Why

Mounting a desktop page reapplies language and palette to unrelated retained pages. This needlessly revisits hidden inputs, including long drafts, and schedules unrelated view updates.

## What Changes

- Initialize each new page with the current window appearance.
- Combine language and palette changes into one update per retained page when the user changes display preferences.

## Capabilities

### New Capabilities
- `native-page-appearance`: Scope appearance updates to the pages that need them.

## Impact

Only GPUI page mounting and appearance propagation change. Page data, navigation and background refresh remain independent.
