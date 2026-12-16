## Context
GPUI owns 14 tabs and navigation. The web console, Tauri shell and Eww streaming pill use separate renderers.

## Goals / Non-Goals
Keep each build independent and preserve daemon interfaces, routes and hit areas. Avoid a compositor blur requirement.

## Decisions
Use a repository-local copy of the shared Rust material module with GPUI adapters. Mirror colors in CSS and the Eww pump. Layer a luminous edge over tinted surfaces for predictable contrast on opaque windows.

## Risks / Trade-offs
Generated copies can diverge. Compare the module with TaiL and test both themes. Keep overlay text legible over busy backgrounds.
