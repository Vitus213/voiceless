## ADDED Requirements

### Requirement: Bounded native vocabulary editing

The editor MUST keep only one page of controls active and save the complete edited lists, including entries outside that page.

#### Scenario: Cross-page edits
- **WHEN** a user edits terms on several pages and changes category or scope
- **THEN** edits are retained at their original indices and saving includes untouched rows in each changed list

#### Scenario: Boundary insertion and deletion
- **WHEN** a user adds the first row of a new page then removes it
- **THEN** focus first moves to the new row and the remaining entries are reachable on the preceding page

#### Scenario: Scoped terms
- **WHEN** a user changes a scoped rule and returns to global hotwords
- **THEN** the rule belongs only to its selected scope and the global hotwords are unchanged
