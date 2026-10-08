# ADR-0109 — the add modal is a cursor list, and its last row is the action

**Status:** Accepted
**Date:** 2026-10-09
**Introduced by:** iteration 37. The maintainer: «Очень неудобно выбирать в модальном окне получения туннеля с
warp навигацию между пунктами делать — надо более удобное с курсором списка сделать как в списке серверов —
подумай как что позволяет ratatui сделать и что по современному ux хорошая практика».
**Rules invoked:** `ADR-0037` (the interface draws what is there and nothing more), `ADR-0104` decision 5 (the
modal and its fields), handbook §14.1 (the key table), §14.4 (the modal's shape).
**Amends:** `ADR-0104` decision 5's navigation ("`Ctrl+Enter`/`F2` creates; plain `Enter` moves between the
four fields").

---

## Context

The add modal was a four-field form navigated with `Tab`/`Shift+Tab`, with `Left`/`Right`/`Space` changing the
value on the field the tab stop was on, and `Enter` advancing to the next field. Creating was `Ctrl+Enter`/`F2`
and nothing else, because plain `Enter` had to mean "move on" in a four-field form, and a stray `Enter` that
registered a device would be the most expensive mis-key in the interface.

Three problems, and only the first is the one that was reported:

* **It is a second navigation idiom.** Every other list in this interface — the server table, the strategy
  list, the profile table, the group bar — is walked with the arrows and a visible cursor. Inside a modal four
  rows tall, the user has to switch to `Tab`, and the cursor they were just using stops working.
* **The shape of the form is invisible.** A tab stop is a mode; the user cannot see how many settings there are
  or that one of them is not a setting at all but the thing they came to do. `ADR-0104` decision 5's own
  ordering (source, transport, path, terms) is a sequence, not a list, and a sequence is what a form looks
  like when it has no visible cursor.
* **The expensive mis-key was bought at a real price.** Refusing plain `Enter` is why creating needed a
  modifier, and a modifier for the primary action of a modal is a tax on every correct use, paid to prevent
  one incorrect one.

ratatui offers two shapes and they are not equivalent. A `Table`/`List` with a `TableState`/`ListState` gives a
cursor and a selected row for free, but it renders cells — it cannot hold the text field the path row is. A
`Paragraph` can hold anything and gives no cursor, so the cursor has to be drawn by hand. The modal needs both,
so the shape is the second: rows built as text with an explicit `>` marker, exactly as the tables build their
cursor cell. That is not a workaround — it is what a form needs, and it is the reason the marker is a
per-row prefix rather than a style.

## Decision

1. **The modal is a cursor list of four rows**: `Source`, `Transport`, `Path`, `Create`. The `>` marker is
   drawn on the row the cursor is on, at every breakpoint, so the row does not shift when the cursor arrives.
2. **Two axes, and they are separate.** `Up`/`Down` (and `Tab`/`Shift+Tab`, kept as the second way because they
   are what a user of the old modal has in their fingers) move the **cursor between rows**.
   `Left`/`Right`/`Space` change the **value on the row the cursor is on**. This is what every other list in
   the interface does, and it is what makes the cursor mean something: it names the subject of the next key.
3. **`Enter` activates the row it is on.** On a setting that is the setting; on the path row there is nothing to
   activate, because the text is edited live; on the action row it creates.
4. **The last row is the action, and that is what makes plain `Enter` safe.** `ADR-0104` decision 5 refused
   plain `Enter` because the modal had no way to say *which* thing `Enter` would do. A cursor list whose bottom
   row is "Create — obtain the profile now" does: the subject is visible, the row is a row like the others, and
   `Enter` on a setting cannot reach the backend. `Ctrl+Enter`/`F2` still creates from any row, which is the
   escape hatch for a user who learned the old binding.
5. **The row logic is a pure function.** `warp_add_row_key` takes the modal's four fields and one keystroke and
   touches no backend, no state and no terminal. It is extracted for testability and it is the reason the new
   navigation is covered at all: the modal's own arm needs a `Client` and a runtime to reach the create, and a
   test that had to build both in order to press `Down` is a test nobody writes.
6. **The terms are not a row.** They are one line under the rows that states what the action means — see
   `ADR-0107`, which removes the checkbox and is decided together with this.

## Consequences

* `ADR-0104` decision 5's navigation is superseded; its ordering of the questions (where the profile comes from,
  then the transport, then the path) is kept and is now visible as the first three rows.
* The modal gains a shape it can be extended in: a fifth row is a fifth row, not a fifth tab stop.
* `field` keeps its `u8` type and changes meaning from "the field the keys act on" to "the row the cursor is
  on". That is the same number and a different question, which is why the variant's doc says so rather than
  leaving it to be inferred.
* `Enter` on the action row and `Ctrl+Enter` are two bindings for one act. That is deliberate: the first is
  what the cursor list is for, the second is what the previous modal taught, and removing either would break
  one of the two audiences.
* The navigation is pinned by `app::warp_add_row_tests`, which asserts every action the old modal had
  (`Tab`/`Shift+Tab`, `Left`/`Right`/`Space`, live path editing, refusal clearing) beside the new ones. That
  module exists because the question the report raises is *"does the new navigation lose anything"*, and the
  answer has to be a test rather than a claim.
