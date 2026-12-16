## Context
Native and browser windows have independent layout engines.

## Goals / Non-Goals
Use TaiL as the reference while retaining all routes, recording controls and narrow view support.

## Decisions
Read logical dimensions from the shared Rust module. Mirror them in browser CSS, host settings and recording widget layout where appropriate. Anchor menu surfaces near toolbar triggers and constrain scrollable content to the viewport.

## Risks / Trade-offs
Fourteen tabs exceed the height of the rail. Keep vertical scrolling and keyboard search. Short labels require accessible full names.
