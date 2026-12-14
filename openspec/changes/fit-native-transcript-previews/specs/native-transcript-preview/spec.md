# Spec Delta

## Purpose

Let people identify truncated recent dictations and copy the original transcript from the overview.

## ADDED Requirements

### Requirement: Legible recent text

The native overview SHALL show a single line with an ellipsis for overflow and copy the full text when the user presses the copy control.

#### Scenario: A long transcript in a flexible column
- **WHEN** the final width is narrower than the transcript
- **THEN** the preview shows a nonempty prefix followed by an ellipsis and leaves room for the copy button

#### Scenario: Copying long text
- **WHEN** the user clicks copy next to a truncated recent record
- **THEN** the clipboard receives the complete original text including line breaks
