# ADR-0001: Rust + Ratatui replacement and performance invariants
Status: accepted
Date: 2026-09-03

## Context
Large NekoTUI groups must stay responsive at 10k–100k summaries.

## Decision
Use Rust 1.98.1, Ratatui 0.30.2 and Crossterm 0.29. Cursor/runtime/telemetry patches are O(1); render work is O(visible rows). Full-spec decoding is excluded from list/status/render paths.

## Consequences
The UI is a behavioral replacement, not a Bubble Tea architecture port. Performance regressions are correctness failures.

## Rollback/revisit trigger
Only measured evidence plus an approved ADR may change these invariants.
