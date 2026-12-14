## 1. Noctalia widget

- [x] 1.1 Reproduce the old tooltip in an isolated shell and check pointer behavior.
- [x] 1.2 Replace the tooltip with a colored panel and direct dashboard activation.
- [x] 1.3 Verify hover, control traversal, exit, click timing, native activation and plugin loading. Document the controls.

The old widget displayed a text-only tooltip under Sway. The final Niri 26.04 and Noctalia 5.5.0 run used a private bus, a nested display, a right-aligned widget and synthetic records. A short pass showed no chart. Hovering, crossing into controls and scrolling kept both chart colors visible. Leaving closed the preview. Immediate and delayed clicks each opened the real GPUI overview. Hover left the focused window active. Clicking from another workspace returned to the same window ID.

The hover and keyboard panel entries use the same renderer. A separate entry is needed because Noctalia disallows key capture on a non-focusing surface. Luau compilation, plugin lint and documentation formatting passed. The live user session reloaded the seven-entry plugin.
