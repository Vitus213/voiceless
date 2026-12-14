## Why

A settings save clones the draft on the window thread and constructs a second JSON value tree before transmission. Edits made during that save are tracked twice. Reverting a newly edited field to its old value can override a newer server value on the next save.

## What Changes

- Share a frozen submission with the request and keep later edits separate.
- Rebase later edits after success, and recover unsaved changes on conflict or failure.
- Serialize directly from the shared fields on the background worker.

## Capabilities

### New Capabilities

- `pending-settings` describes edits while a native save is in progress.

### Modified Capabilities

None.

## Impact

Desktop config drafts and HTTP client. No wire or configuration format changes.
