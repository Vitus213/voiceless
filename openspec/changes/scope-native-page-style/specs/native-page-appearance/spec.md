## ADDED Requirements

### Requirement: Scope desktop appearance updates
The window SHALL initialize new pages using the current language and theme without notifying unrelated retained pages.

#### Scenario: First visit to another page
- **WHEN** a user opens another page for the first time with a stable appearance
- **THEN** hidden idle editors receive no extra appearance notifications

#### Scenario: User changes appearance
- **WHEN** the user toggles the theme or switches language
- **THEN** retained pages update their inputs and translated labels while preserving drafts
