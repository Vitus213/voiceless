## Why

Even if several editors share the same immutable settings, full responses require another allocation and decode for every visit. Large vocabularies make these copies expensive.

## What Changes

- Let the console validate previously returned settings with an ETag and answer an unchanged request without transferring the configuration again.
- Have the native editor request validation only while its client still holds a live snapshot. Keep support for older consoles.

## Capabilities

### New Capabilities

- `conditional-config` covers HTTP revalidation of the masked configuration.

### Modified Capabilities

None.

## Impact

Rust configuration store, console, GPUI settings, API documentation and tests.
