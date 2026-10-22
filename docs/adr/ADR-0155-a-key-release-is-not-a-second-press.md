# ADR-0155 — a key release is not a second press

**Status:** Accepted (iteration 57).
**Date:** 2026-10-23.
**Related:** `crossterm` 0.29 (`Cargo.lock`), `crates/neko-tui/src/input.rs`,
`crates/neko-tui/src/app.rs` (`handle_modal_key`).

---

## Context

Every interface key on Windows acted **twice** — letters, arrows, `Tab` — while the same build on
macOS acted once. The reported asymmetry is the whole clue: the interface's event loop is one loop
on every platform, so the difference had to be in what the terminal delivers.

crossterm 0.29 changed exactly that. Its changelog records, under **Version 0.29 / Breaking**:

> Add key release event for windows. (#745)

The Windows backend parses every console `KEY_EVENT` record and builds a `KeyEvent` for both edges
(`src/event/sys/windows/parse.rs`): `key_down == true` becomes `KeyEventKind::Press`, otherwise
`KeyEventKind::Release`. The Unix backend emits `Release` only when the Kitty keyboard protocol is
negotiated, and this program never pushes `PushKeyboardEnhancementFlags`; a normal macOS terminal
therefore delivers only the press.

The interface's two key entry points — `map_key` for global hotkeys and `handle_modal_key` for modal
commands and text fields — matched on `KeyCode` and ignored `KeyEventKind`. On Windows the release
carried the same `KeyCode` as its press, so every binding ran once per edge; on macOS it ran once.

## Decision

**A `Release` carries no intent and must not reach an action.** The rule is one predicate in
`crates/neko-tui/src/input.rs`:

```rust
pub fn is_actionable(key: &KeyEvent) -> bool {
    matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat)
}
```

It is applied at both entry points:

* `map_key` returns `None` for a release, so no global binding can fire on key-up;
* `handle_modal_key` returns `Ok(false)` **before** `state.modal.take()`, so a release can neither
  edit a field nor submit, toggle, close or reopen a modal.

`Repeat` is accepted deliberately. The Kitty protocol reports a held key as `Repeat`, and the
Windows console's auto-repeat arrives as further `Press` events; refusing `Repeat` would stop a held
arrow or `j`/`k` from repeating.

The event stream is not wrong, so the dependency is not pinned back and the terminal is not
reconfigured. Filtering at the consumers also keeps the decision testable without a terminal.

## Consequences

**Positive.** One physical press is one action on Windows and macOS alike, and a held key still
repeats. The accepted set is explicit, so a future event path has one predicate to call rather than
a platform check to rediscover.

**Cost.** Two call sites must keep calling the predicate. They are the only two consumers of a key
event today, and both are covered by regression tests.

**Accepted limit.** crossterm reports an Alt+numpad **Alt-code** character on the release of `Alt`.
Such a character did reach a text field before this decision and no longer does. This is a real,
narrow loss, accepted because the alternative — treating an Alt-modified release as text — would
reintroduce a release path that can double ordinary Alt+key input, and the interface has no
Alt-code affordance. No binding in this program depends on a key whose only event is a release.
