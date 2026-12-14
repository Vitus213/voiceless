## Why

File transcription downloads all settings, including every vocabulary entry, for a single cloud model name. The web file and history pickers still offer installed models with no supported devices.

## What Changes

- Add a limited response to the authenticated configuration read, preserving the nested model field for older server compatibility.
- Use it for web and desktop file selection. Apply the device checks to web job and replay choices.

## Capabilities

### New Capabilities

- `file-model-discovery` covers model selection and a limited read of the configured cloud model.

### Modified Capabilities

None.

## Impact

Console settings, desktop model client, web model catalog and file/history pickers. Existing edits and credential masking are unchanged.
