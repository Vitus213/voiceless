## ADDED Requirements

### Requirement: Stable vocabulary preparation
The runtime MUST merge large dictionaries without a full scan per incoming entry and preserve the configured order.

#### Scenario: Recognition bias
- **WHEN** backend words overlap text hotwords or the incoming list repeats a word
- **THEN** each new word is appended once in order and the original backend entries are unchanged

#### Scenario: Scoped precedence
- **WHEN** mode, project and combined scopes override an existing replacement
- **THEN** the most specific replacement runs at the original position

#### Scenario: Import conflicts
- **WHEN** incoming keys repeat or conflict with existing or newly inserted values
- **THEN** the first value wins, identical entries count as duplicates, and conflicting keys are reported in order
