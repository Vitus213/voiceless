## ADDED Requirements

### Requirement: Share local summary settings

The desktop MUST read summary labels and fallback discovery settings from the same local snapshot for each summary invocation.

#### Scenario: Disabled console with malformed port
- **WHEN** no controller address is available and the file explicitly disables the console but contains an invalid port
- **THEN** the client does not attempt an HTTP connection

#### Scenario: Local labels with unrelated sections
- **WHEN** a valid file contains a large vocabulary and configured backend and hotkey
- **THEN** the summary shows the configured backend and hotkey without the KEY_ prefix and omits vocabulary data
