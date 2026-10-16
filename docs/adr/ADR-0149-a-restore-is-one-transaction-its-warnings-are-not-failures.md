# ADR-0149 — a restore is one transaction: its outcome is decided by what it could not restore, and its intermediates are not answers

**Status:** Accepted (iteration 54, follow-up).
**Date:** 2026-10-17
**Related:** `ADR-0037` (the interface may not claim a state it cannot back up), `ADR-0041` (the
container exit), `ADR-0048` (the blue/purple split — one meaning for one colour), `ADR-0142` (the
chain restore gate is open), `ADR-0148` (a rebuild from a bootstrap reads the raw tier back).

---

## Context

Two reports, both about the same restore, and both after `ADR-0148`'s read-back was already in place.

**The first: a red line over a success.** The restore works — three connections come up, the zapret
exit is raised — and the interface still writes, in red:

> `snapshot restored in part: 3 connections and 1 zapret raised; skipped: none`

"In part" and "skipped: none" cannot both be true. The false half is the one the interface coloured,
flashed, and asked the user to act on. The one field that would have explained the red reads `none`.

**The second: the tier looks off for the length of the transaction.** While the restore runs, the
`zapret` control goes white and the virtual group leaves the walk. Then it comes back.

Neither is a new bug. Both are the transaction reported through a source that cannot describe it.

### Why the first happens

`T11` decided the outcome with one condition:

```rust
if skipped.is_empty() && warnings.is_empty() { /* success */ } else { /* LayerPartial */ }
```

A **warning** is a fact about something the restore *did* raise — handbook §8.5, "something the user
should see even though the restore proceeds". A **skip** is something the snapshot asked for and the
machine could not give. They are not two degrees of one thing. Folding them together makes every
caveat a failure, and the failure arm cannot say which caveat: the message formats `skipped` and
nothing else, so a warning-only restore prints `skipped: none` inside a line that claims otherwise.

The machine that reported it has a chain in the snapshot and a zapret exit in it, which is exactly
`CD-13`/`M-6`: the exit is raised and it goes directly. That is `LayerWarning::ZapretDirectWhileChain`
— a true, expected, non-actionable statement about a working restore, turned into
`ErrorCode::LayerPartial` (HTTP 409, red log entry, red flash).

An error the user cannot act on costs more than no error reporting: it costs the signal, and the next
real failure lands in a log they have learned to discount.

### Why the second happens

A restore is **one transaction**, and the raw tier is one of the surfaces it rewrites:

| Step | What it does | Reported? |
| --- | --- | --- |
| `T4` `zapret_prepare` | `ZT-3`/`ZT-4` stop every exit the target does not keep — and, when the chain turns `On`, `disable` stops **all** of them | **yes** — `disable` → `zapret_stop` → coordinator → `Idle` |
| `T8` the raise | `enable_at` → `record_placement_running` — the store row and nothing else | **no** (`ADR-0041`) |
| `T10` arming | `arm()` — the store row and nothing else | **no** |

So the *only* event the window receives during a restore is the transaction's own opening stop, and
it arrives over a tier the transaction is in the middle of raising. `ADR-0148` fixed the **end** of
the restore (read the row back on `OperationFinished`); the **middle** was still answered from an
intermediate.

---

## Decision

**1. `skipped` decides the outcome; `warnings` only ever add a clause.**

```rust
pub(crate) fn restore_outcome(
    raised: usize,
    zapret_raised: usize,
    skipped: &[Skipped],
    warnings: &[LayerWarning],
) -> RestoreOutcome
```

Three shapes, and the split is `skipped` first:

| `skipped` | `warnings` | Outcome | Level |
| --- | --- | --- | --- |
| empty | empty | `snapshot restored: 3 of 3 connections, zapret 1 of 1` | success |
| empty | some | `snapshot restored with a warning: …; zapret X runs directly, not through the chain` | success, logged `warn` |
| some | any | `snapshot restored in part: …; skipped: node; warned: …` | `LayerPartial` |

`LayerPartial` is attached **only** in the third. A warning rides the outcome's own line rather than a
second log entry — one entry per transaction, at a level that says nothing failed — and the partial
line names its warnings too, because a transaction can drop a member and still have something to say
about what it kept.

The rule is a **pure function** and not a branch inside `run_restore`, for the reason `neko-domain`'s
`plan_restore` is pure: a 350-line transaction is unreachable from a test, and a rule no test can hold
is a rule the next edit quietly reverses.

**2. A warning's sentence is written once, and it lives on `LayerWarning`.**

`LayerWarning::text()` in `neko-domain`. The confirmation prints what the restore *will* do and the
outcome prints what it *did*; two copies of the same wording is how the two come to describe
different problems. The one copy in `neko-tui` (`layer_view::warning_text`) is deleted.

**3. A transaction's intermediates are not answers about the parts it is rewriting.**

`UiState::restore_tier_hold` — whether the tier was on when the running restore began. Taken in
`upsert_operation`, from the tier's answer **as it stands when the transaction is first seen**, which
is the answer the transaction has not touched yet; dropped when the transaction leaves
`Pending`/`Running`. Taken there and not where the key is handled, so a restore this TUI did not
start — another client's, or a daemon's that this session reconnected to — is held too.

While it is held, `zapret_enabled()` is true, so the virtual group stays in the walk and the control
reads `Armed` — **blue**, *on and waiting*. The end of the transaction settles it: the read-back on
`OperationFinished` that `ADR-0148` added.

**4. The confirmation asks `Continue?` when nothing is skipped.**

"Restore the rest?" is the question a *loss* asks. With nothing gone there is nothing to restore the
rest of, and putting it under a plan that will raise everything tells the user a part was dropped.
A warning is not a loss.

---

## Consequences

- **A whole restore is reported as one.** No red line, no red flash, no `LayerPartial`, and no field
  that contradicts the verdict. The warning still reaches the user, in the outcome's own clause.
- **An auxiliary non-critical part can still be skipped** — but only when it really could not be
  raised. That is what `skipped` means, and it is untouched: nothing in this decision moves an element
  between the lists.
- **The raw tier no longer flickers off for the length of a restore.** It reads *on and waiting* for
  the duration and settles on the truth at the end.
- **The hold is bounded by the transaction**, and cannot outlive it: it is only ever read together
  with `layer_restore_running()` (`scripts/verify-static.py` asserts the conjunction). A hold that
  survived its transaction would be the same falsehood in the other direction — "on" over a snapshot
  that leaves the tier off. It is **not** taken for a tier that was already off, for the same reason.
- **A resync landing mid-restore re-introduces the flicker**, because a rebuild resets the hold while
  `status.operations` (and so `layer_restore_running()`) comes back true from the bootstrap. The
  end-of-transaction read-back still settles it. Named, not fixed: it needs the hold to survive a
  rebuild, which is a different question from the one this decision answers.
- **`z` is unaffected**: `Action::Zapret` already goes through `refuse_while_switching`, which refuses
  every mutating key while a restore runs (`UI-1`), so a held tier cannot be toggled out from under
  the transaction.

---

## Rejected

- **Keep warnings in the failure arm but print them.** The message would stop contradicting itself and
  the operation would still finish with `LayerPartial` — red, and 409 on the wire — over a transaction
  that succeeded. The severity is the complaint, not only the wording.
- **Drop warnings from the outcome entirely.** Loses a fact the user is owed ("this exit goes
  directly"), and the confirmation already promised to tell them. A success that mentions its caveat is
  the honest shape.
- **Ignore `ZapretEngineChanged` while a restore runs, instead of holding.** State-free, and it keeps
  whatever the tier was — but what it keeps is `Active` (**purple**, *carrying traffic*) over exits
  that are demonstrably down, which breaks `ADR-0048`'s one-meaning-for-one-colour rule in the
  direction that matters most: purple is the colour the user acts on. Blue is what a transaction in
  flight *is*.
- **Show `Active` during the restore.** Same objection: nothing is steering while the exits are down.
- **Suppress the transaction's `Idle` event at the source.** It is a true statement about the
  coordinator's plane at that instant, and suppressing it would hide a real stop from every other
  reader. The wrong half is the reader's inference, so it is the reader that is fixed.

---

## Evidence

| ID | Observation |
| --- | --- |
| E-1 | The reported line, reproduced by the mutation probe rather than by hand: with `warnings` put back into `T11`'s condition, `restore_outcome` yields `complete: false` and `message: "snapshot restored in part: 3 connections and 1 zapret raised; skipped: none; warned: zapret multidisorder runs directly, not through the chain"` — the report, including the `skipped: none` inside a failure line. |
| E-2 | `layer::tests::a_whole_restore_is_a_success_even_when_it_carries_a_warning` asserts the three shapes and that a warned-but-whole restore contains neither `in part` nor `skipped: none`. Fails on E-1's mutation. |
| E-3 | `layer::tests::only_a_skip_makes_a_restore_partial` asserts the failure arm is reached by a skip and only by a skip, that the skipped element is named, and that a warning in the same restore rides along instead of being dropped. |
| E-4 | `app::layer_key_tests::a_running_restore_holds_the_tier_it_is_rewriting`: the tier is steering when the transaction opens; the transaction's `Idle` arrives; the group stays present and the control reads `Armed`, not `Off`. With the hold's disjunct removed it fails on *"the report: the control is white and the group is gone mid-restore"*. |
| E-5 | `app::layer_key_tests::the_hold_is_not_taken_for_a_tier_that_was_off` pins the boundary: no hold, no claim, `Off`. |
| E-6 | `scripts/verify-static.py`'s `check_layer_transaction_invariants` adds five assertions. Mutation probe: mentioning `ErrorCode::LayerPartial` before `if outcome.complete {` fails the "`LayerPartial` belongs to the failure arm" assertion. |
| E-7 | The code trace that makes the transaction's event shape certain — see the table in Context: `disable` → `zapret_stop` → coordinator (reported); `enable_at` → `record_placement_running` → store row only (not reported). |
