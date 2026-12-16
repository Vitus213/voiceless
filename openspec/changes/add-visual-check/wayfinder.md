# Local decision map

- Isolation boundary — each renderer owns its temporary home and display. Disable GPUI console discovery and use a private D-Bus session. Eww uses simulated events.
- Build order — run native, web, Tauri and Eww serially to avoid concurrent frontend builds.
- Evidence boundary — separate fresh directory per run, relative paths for reports and nonzero exit on any failure.
