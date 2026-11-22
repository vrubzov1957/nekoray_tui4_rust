# ADR-0228 — The group list keeps the cursor and scrolls only when it reaches an edge

**Status:** Accepted (iteration 87).
**Date:** 2026-11-22
**Related:** `ADR-0114` (the numbered group walk), `ADR-0221` (a group row carries its tester),
`crates/neko-tui/src/modal/mod.rs::group_list_offset`,
`crates/neko-tui/src/state.rs::ModalState::GroupManager`.

---

## Context

The `G` window is the only list in the interface whose selection is a position in the same numbered
walk `[`/`]` uses, and a long group list does not fit the window. The report: with the cursor on a
row near the bottom and the window already scrolled, pressing `↑` scrolled the **whole list** and the
highlight stayed on the last visible line. `↓` behaved the same way, and the list felt as if the
cursor were glued to the bottom edge.

The cause was the offset rule, not the key handling:

```rust
let offset = cursor_end.saturating_sub(list.height).min(max_offset);
```

That is a *bottom anchor*: whenever the content is taller than the window, the window's last line is
exactly the cursor's last line. Moving the cursor up by one line moves the window up by one line as
well, so the highlight stays at the bottom of the screen and the rows slide under it. Every other
list in the interface — the server table, the `m` flow list, the help screen — moves the cursor
inside the visible window and scrolls only when the cursor reaches an edge. The group manager was
the outlier, and the reason was that it derived its offset from the cursor instead of remembering a
scroll position.

## Decision

**1. The modal carries its own scroll offset.** `ModalState::GroupManager` gains `scroll: u16`, the
first visible **line** (not row: a wrapped group name covers several lines). The draw clamps it and
writes it back, the same mechanism the help screen and the `m` window already use. The render is the
only code that knows the view height, and a stored offset left beyond the end would make the first
presses look dead after a list shortened.

**2. The window follows the cursor only at its edges.** `group_list_offset` takes the stored offset,
the cursor's first and last line, the view height and the total line count:

- if the cursor's last line is below the window, the window moves just enough to show it;
- if the cursor's first line is above the window, the cursor becomes the first visible line;
- otherwise the window does not move;
- the result is clamped to the last page, so the list cannot scroll past its end.

A cursor row taller than the window is top-aligned rather than pushed off the bottom.

**3. Wrapping is part of the same rule.** `↑` on the first row jumps to the last, and `↓` on the last
jumps to the first. Because the visibility correction runs against the wrapped position, the jump
lands on the first/last **page** and the presses after it move the cursor through that page normally.
Nothing special-cases the wrap.

**4. Opening the window is not a scroll event.** Every constructor of the modal starts at `scroll: 0`;
the first draw's visibility correction brings the current group into view. A returned-to window
therefore shows the row it was asked to show, even if that row is far down the list.

The offset is per-window UI state and is never persisted: closing the modal discards it. Persisting
it would outlive the list it measured (groups are created, deleted, sorted and hidden while the
application runs), and the first draw corrects a stale value anyway.

## Consequences

- `↑` and `↓` inside a scrolled `G` list move the highlight by one row; the list scrolls only when
  the highlight reaches the top or bottom edge, as in every other list in the interface.
- The wrap still works, and it lands on a full page instead of an empty-looking window.
- The offset is clamped by the draw, so a sort, a deletion or a rename that changes line counts
  cannot leave the list scrolled past its end.
- The rule is one pure function with unit tests for both edges and the clamp, plus a
  rendered-buffer test that pins the exact complaint: one `↑` from the bottom leaves the top row
  where it was, the next `↑` at the top edge scrolls by exactly one line, and a wrap to the last row
  shows the last page.
- The other two scrolling windows keep their existing offsets; only the group manager gained the
  write-back (the comment in `modal::render` and the single write-back pattern name all three).

## Alternatives considered

- **Keep the derived offset and start the window at `cursor_end - height`.** That *is* the defect:
  it is the formula that glues the cursor to the bottom edge.
- **Centre the cursor in the window** (`cursor_start - height / 2`). It scrolls on every press and
  the highlight never moves relative to the screen either; it trades one surprising behaviour for
  another.
- **Store the offset in `UiState` rather than in the modal.** The value is meaningful only while this
  modal is open, and the enum already carries per-window state (`Help`, `Connections`); a second
  global field would be the same value with a wider lifetime and no owner.
- **Reset the offset to the cursor's page on every draw** (a stateless page index). It looks like a
  scrollbar that jumps in whole pages, and it still cannot tell "one row up" from "scroll the list".
