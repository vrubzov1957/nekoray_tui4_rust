# ADR-0252: closing a live group asks, and hiding is not disconnecting

**Status:** accepted
**Date:** 2026-11-25
**Iteration:** 98

## Context

**The report.** `w` on the `WARP` group put the group away on one keystroke while WARP kept its
connection. The group then could not be found, and the natural reading — "the group is closed, so
nothing of it is running" — was wrong. The same ambiguity applies to `z`: a second `z` stopped the
zapret tier immediately, with no way to put the entry away while keeping the tier armed.

**Why the two operations cannot share a key press.** Closing a group is a runtime move: its nodes
are removed from the plan, and so is anything that depends on them. Hiding is a session fact: one
flag, no process, no port, no accounting. The interface knows both and must not pick one for the
user, because the consequences differ and only the user knows which one they meant.

**Why the TUI cannot perform the close itself.** A third-level child names its parent by **port**
(`parent_port`), not by server id (`ADR-0237`); a chain's Primary is the root of the whole plan. The
set of plan entries that depend on a group's nodes is therefore knowledge of the plan, not of the
row list the interface holds.

## Decision

**1. `w`/`z` on a live target opens a three-answer question.**

The modal is `ModalState::GroupClose`:

1. **Close** — disconnect the group's nodes and every plan entry that depends on them;
2. **Hide only** — leave every connection, port and byte of accounting untouched, and take the row
   out of the walk for this session;
3. **Cancel**.

`↑`/`↓` move the cursor, `1`/`2`/`3` choose an answer directly, `Enter` confirms the highlighted
one, `Esc` cancels. A destructive answer is refused while a snapshot restore or a plane switch is in
flight, and the modal stays open with the same cursor so the user can answer again.

**2. The question is asked only when there is something to disconnect.**

For `w`, the test is a plan connection whose `group_id` is the `WARP` group. A group with two stored
rows that were never connected has nothing to tear down, and a confirmation over it is modal fatigue.
For `z`, the test is the tier's own "on" predicate (`zapret_enabled`/`zapret_plane_held`); a failed
start keeps its existing meaning, which is "`z` retries".

**3. Closing is a backend operation: `close_group(group_id)`.**

`POST /v1/runtime/group/close` names the group; the daemon resolves the rest. It

- removes every plan connection whose server belongs to the group;
- removes, repeatedly, every child whose `parent_port` belonged to a removed connection — the walk
  repeats because a child can itself be a parent one level further down;
- stops the runtime when the removed set held the **Primary**, because a plan without its carrier is
  not a plan (`ADR-0249`);
- clears a TUN target whose channel was removed, and turns the TUN off if that target was the whole
  reason it was enabled;
- applies the reduced plan through the ordinary `apply_runtime` funnel.

The virtual `Zapret` entry has no stored group: its close answer stops the tier through the existing
`PlaneIntent::ZapretOff`.

**4. Hiding is session-local and always reversible.**

`warp_hidden` already existed; `zapret_hidden` is its counterpart. Hiding the WARP group steps the
selection off it if it was current (the walk no longer holds it). Hiding the zapret entry leaves the
`zapret_view` if that is where the user was. Neither touches the engine.

The way back is the same key: `w` on a hidden group reveals it (the existing path), and `z` on a
hidden live tier reveals the entry **without toggling**. Revealing is not an arm, so a user who hid
the tier by accident does not also stop it. When the tier leaves the order on its own — stopped by a
reset or by another client — the hide is released, so the next arm does not start invisible.

## Alternatives

- **Make `w`/`z` always close.** That is what the report asked to stop: the destructive operation
  happened on the key that looks like a view toggle.
- **Make `w`/`z` always hide.** Then there is no way to close a live group from the interface at all;
  the user would have to disconnect node by node and then delete the group.
- **Two separate keys.** It would add a binding for an operation that is already rare, and the modal
  is exactly the place where the two meanings can be named once.
- **A TUI loop over existing per-node operations.** It cannot see port-based dependencies, so a
  third-level child would be left dialling a listener the same gesture removed.
- **Persist the hide.** A restart would then open on a hidden group for a reason the user answered in
  a different session; the existing `warp_hidden` rule already says a live group is shown after a
  restart because it has nodes.

## Consequences

- `w` and `z` can no longer end a live connection without an explicit answer.
- The interface has one modal shape it did not have: a numbered list with a moving cursor. It is
  reusable for any later three-answer question.
- The backend owns group-level plan surgery, which is where the port dependency lives. The interface
  still owns the cheap, session-only half.
- A hidden live group is findable again with the key that hid it, and the notice says so.
