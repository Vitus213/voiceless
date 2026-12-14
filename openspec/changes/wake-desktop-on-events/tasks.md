# Tasks

## 1. Wakeups and event stream

- [x] 1.1 Establish Linux idle measurements and regression coverage for prompt event delivery and multiline input.
- [x] 1.2 Wake the window and tray after enqueueing, keep discovery and meter deadlines, and release the window task with its owner.
- [x] 1.3 Remove extra line reconstruction and intermediate collections from SSE handling.

## 2. Verification

- [x] 2.1 Run native tests and build, exercise live reconnect and idle behavior, and record the measurement and scope.

## Linux evidence

The initial parser lost an empty `data` field between two lines. Tests now cover one-byte buffers, comments, unterminated input, invalid and valid JSON in succession, notification before waiting, coalesced refreshes and feed shutdown. The native build and 108 tests passed.

Using a private session bus, temporary XDG directories and the same XWayland environment, sample the UI main thread's `voluntary_ctxt_switches` from `/proc/<pid>/status` after two seconds of settling. Each column gives increments in three consecutive one-second intervals. The baseline includes the preview fix.

| Mode | Before | After |
| --- | --- | --- |
| `--tray` without a desktop tray host | 17, 17, 16 | 0, 0, 0 |
| `--tab overview` | 238, 239, 239 | 200, 200, 200 |

These are main-thread events, not process-wide energy measurements. Both builds connected again after a daemon restart on a different port. Closing the last window ended both clients with status 0 and left the daemon idle. Local CPU playback produced 101 characters, a matching snapshot and event, and unchanged metrics after cancellation. Injection was disabled.

Relative to `layer-voiceless-runtime`, the event, preview and desktop changes together removed 65 production Rust lines in `rust/src` and added 43 in `voiceless-ui/src`. The web source stayed at 7,968 lines. These deltas compare trees with the same test exclusions and `tokei` settings.
