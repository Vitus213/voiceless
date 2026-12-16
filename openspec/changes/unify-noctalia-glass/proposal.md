## Why
Users switch between TaiL and Voiceless. Different panel hierarchies and selection colors make it harder to recognize the same interactions.

## What Changes
- Share Noctalia surfaces with TaiL through an independently buildable Rust module.
- Apply the same hierarchy to GPUI, the console, desktop shell and recording overlay.

## Capabilities
### New Capabilities
- `noctalia-surfaces` defines glass layers and interaction states across renderers.

### Modified Capabilities
None.

## Impact
Presentation code only. Keep the daemon headless and preserve input, shortcuts, theme switching and data contracts.
