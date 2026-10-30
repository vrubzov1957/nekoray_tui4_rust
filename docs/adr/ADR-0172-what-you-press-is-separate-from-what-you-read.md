# ADR-0172 — what you press is separate from what you read

**Status:** Accepted (iteration 65, visual pass after the first review).
**Date:** 2026-10-30
**Related:** `ADR-0010` (one binding registry is the source for input, help and the footer), `ADR-0169`
(the three `shift+t` prompts), `D-01` (the Share key lives in the `m` window, not the main footer), and
the snapshot handbook §13.2 (a pinned button rather than a footer row).

---

## Context

Three screens had the same defect in three shapes: **the thing to press was mixed into the thing to read.**

1. **The footer.** It is filled left to right and stops when the terminal runs out of width
   (`render_footer`'s `break`), so the registry's order *is* its priority. `\ reset all` sat sixth, in the
   visible head, while `m` — the window a user opens *while* reading the screen — sat thirty-third, past
   the edge of any ordinary terminal. A destructive action that needs a confirmation was the most
   prominent hint after `Enter`; a window was invisible.
2. **The `?` screen.** It lists every binding this build has, grouped by context — roughly forty rows in a
   window 86 % of the terminal tall. The modal swallows every press, so the arrows did nothing: the list
   scrolled nowhere and the last contexts (Groups, Profiles, Modal) could not be read at all. It also had
   no hint saying so.
3. **The three `shift+t` prompts.** Their keys (`Enter installs TUN… · Esc cancels`) were the last
   sentence of the body, so they read as the final clause of a paragraph rather than as the thing to
   press; and the answer — `Confirmation` / `Not applicable` / `Not available with zapret` — was in the
   box's border title while the first line of the body said `installing tun for server`, i.e. the attempt
   was announced before the verdict.

## Decision

**1. The footer's order is a priority list, and it is stated as one.**

`m` moves into the slot `\ reset all` held, and its label becomes `pipes`: the window's own title
(`Active connections / live flows`) is eleven columns of the most contended row in the interface, and
`pipes` is the one short word that covers what the window shows — the channels and exits traffic leaves
through, not only the flow list at its bottom.

**2. Both reset keys move to the tail, and stay registered.**

`shift+enter` and `\` are appended after every other row. On a narrow terminal they now fall off the
visible strip, which is the demotion that was asked for. They keep `footer = true` rather than being
deleted, because the demotion is one of **position**: `\` is the only form that arrives on a terminal that
never reports `Shift+Enter`, and a user on such a terminal has no other way to learn the key exists.
`input.rs` asserts both halves — that they are still registered, and that they are now last.

**3. The `?` screen carries its own scroll offset.**

`ModalState::Help { scroll }`, moved by `↑↓`/`jk`, `PgUp`/`PgDn`, `Home`, `End` — the keys the `m` window
already taught, so the two scrolling screens do not need two hands. `End` stores `u16::MAX` and the render
clamps it and writes it back, which is the pattern `ModalState::Connections` established: the draw is the
only code that knows how tall the view is. The hint (`↑↓ / jk scroll · PgUp/PgDn page · Home/End · Esc
close`) is a **pinned footer**, not part of the scrolled text, for the reason the other two modals pinned
theirs.

**4. The three `shift+t` prompts get the shape the other modals have: the verdict is the border title.**

`ModalState::{TunAuxConfirm, TunAuxNeedsAux, TunAuxZapret}` keep a `title` that is the **contour's**
title — ` AUX TUN: Confirmation `, ` AUX TUN: Not applicable `, ` AUX TUN: Not available with zapret ` —
rendered with `block.title(...)`, exactly like `Restore the snapshot?` and `Active connections / live
flows`. The body opens with `Attempting TUN for server` (the attempt, the way the restore modal's body
opens with `RESTORING: DB → STATE`), then the row's facts, then the consequence.

One revision put the heading on a line *inside* the box, which was the wrong half of a right idea: every
other window in this file puts its subject in the contour, so an inner heading made this modal look like
a different kind of screen rather than a member of the family. The keys stay a **pinned footer** — that
half was right, and it is what separates the action from the prose. The body no longer contains
`Enter` or `Esc` at all, and `app.rs`'s tests assert that: a body carrying the keys is a regression, not
a wording choice.

## Consequences

* Three shapes of one rule: **a screen states its verdict in the contour, then its facts, then its
  keys** — the keys in a row of their own, at the bottom, where the eye goes after reading.
* The footer's visible head is now the set of things a user does *while looking at the table*; the things
  that need a confirmation are at the far end, where only a wide terminal reaches them, and the help
  screen always lists them.
* The `?` screen is the third modal with a clamped, written-back offset, and the first whose content is
  styled `Line`s rather than a `String`: its height is measured per line through `wrapped_line_count`, so
  a key row whose label pushes it past the width counts as the two rows it occupies.
* `?` over an already-open help screen keeps the offset instead of jumping to the top — the one thing the
  key must not do while the user is reading the bottom.

## Files

| File | Change |
| --- | --- |
| `crates/neko-tui/src/action.rs` | `m`/`pipes` moved to the visible head; the two reset rows appended at the tail |
| `crates/neko-tui/src/input.rs` | 1 test (`the_connections_hint_precedes_the_reset_keys_in_the_footer`) |
| `crates/neko-tui/src/state.rs` | `ModalState::Help { scroll }`; the three `TunAux*` variants gain `hint` |
| `crates/neko-tui/src/reducer.rs` | `Help { scroll: 0 }` at both open sites; `?` over an open help keeps the offset |
| `crates/neko-tui/src/app.rs` | the `Help` scroll keys; the three prompts' border titles and hints; 3 tests |
| `crates/neko-tui/src/modal/mod.rs` | the help screen's pinned footer + clamp; the three prompts' contour title + pinned footer; 3 tests |
