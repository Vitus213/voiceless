# Tasks

## 1. Preview and copy

- [x] 1.1 Verify shaped overflow text and click copy in GPUI.
- [x] 1.2 Share the original transcript and make overflow visible on narrow and wide layouts.

## 2. Verification

- [x] 2.1 Check the native tests, build and real window with local recognition. Update the desktop guide and changelog.

## Verification

The initial shaped text contained no ellipsis. A short CRLF transcript took 43.5 px instead of one 22 px row. The corrected preview passed both layout checks, including resize from 600 to 310 px, and the pointer action copied the complete multilingual record. All 107 native tests and the build passed. The 1264 px native window showed a visible ellipsis and separate copy control after local recognition of 101 characters.
