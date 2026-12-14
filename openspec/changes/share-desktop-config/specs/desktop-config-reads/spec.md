## ADDED Requirements

### Requirement: Editable settings follow the selected console

The native client MUST read the current console's effective settings and keep unsaved inputs, pending saves and conflict resolution independent between editors.

#### Scenario: Multiple editors
- **WHEN** two editors request the same effective settings and one changes a field
- **THEN** both use one immutable base and only the editing page displays the change until it is saved and refreshed

#### Scenario: Updated values
- **WHEN** refreshed effective values or the revision differ from the previous response
- **THEN** the new draft uses the returned settings and existing drafts keep their original base

#### Scenario: General settings
- **WHEN** the window already has a console and the user opens Settings, edits and saves a field
- **THEN** the page loads and saves against that console using the revision supplied by it
