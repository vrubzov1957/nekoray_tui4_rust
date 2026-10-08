# ADR-0107 — the terms are accepted by the action, not by a checkbox

**Status:** Accepted
**Date:** 2026-10-09
**Introduced by:** iteration 37. The maintainer: «Также просьба принять tos тут неуместна и неудобна. Не нужно
галочку тут писать, а если юридически требуют то просто внизу писать что нажимая получить конфиг вы
соглашаетесь с правилами cloudflare».
**Rules invoked:** handbook §11.4 (Cloudflare's terms are accepted explicitly and never by default), §22.11
(secrets live only in `0600` files), `ADR-0104` decision 5 (the add modal carries the terms checkbox).
**Amends:** `ADR-0104` decision 5 (the checkbox is removed) and decision 7 (the gate's location is unchanged;
what changes is who sets the flag).

---

## Context

`ADR-0104` decision 5 put a terms checkbox in the add modal, starting **unticked**, and decision 7 put the gate
in `AppService::warp_profile_add_generated`, which refuses with `WarpTosRequired` before anything leaves the
machine. Both were written to honour §11.4's "the acceptance is the user's, so the modal cannot open with it
already given".

The checkbox is nonetheless the wrong control, for a reason that is about this modal rather than about the
rule. It is a **fourth field in a four-field form**, and it is the only one whose value is not information the
user came to enter — it is a precondition for a button. So it costs a row, a `Tab` stop and a `Space` press,
and it fails in the direction that matters: a user who fills in the transport, presses create, and is refused
because of a box they did not notice has been told "you did not agree" about something they did not read.
The refusal lands *inside* the modal next to the box, which is the best a checkbox can do — and it is still a
refusal for a control that exists only to be got past.

The measured asymmetry is the point: the modal already carried a paragraph of notes at the top (the blocked
registration endpoint, TUN, `--via`). A checkbox is a *question*; the thing §11.4 actually requires is that the
acceptance be **explicit and not by default**, and pressing a button labelled "obtain the profile now", on a
row the cursor is visibly on, is an explicit act by any reading.

## Decision

1. **The checkbox is removed.** `accept_tos` leaves `ModalState::WarpAdd`; the modal has three settings
   (source, transport, path) and one action (create).
2. **One line states what the action means.** Under the rows, on the generate arm: *"Creating a profile
   registers a new device and accepts Cloudflare's terms of service."* On the import arm it says the opposite
   — importing registers nothing, so no terms are accepted. It is a statement, not a control: nothing to tab
   to, nothing to forget, and no state in which a create can be refused for a box the user did not notice.
3. **The generate action passes `accept_tos: true`.** The user's press *is* the acceptance. This is the whole
   of the change in the gate's semantics, and it is worth being explicit about what it is not: the backend's
   gate is unchanged, `WarpService::setup` still refuses a caller that has not accepted, and the CLI keeps its
   own `require_tos` because it calls one layer below. §11.4 is about *defaults* — a client that opened with
   the flag already `true` would be accepting on the user's behalf; a client that sets it because the user
   just pressed create is not.
4. **The refusal stays in the modal, and now it reopens it.** Every ordinary refusal on this path — the
   blocked endpoint (`Timeout`), a file that is not a WARP profile, a path that was not given — is fixed by
   changing something *in* the modal, so the modal has to be there. `WarpTosRequired` can no longer arise from
   this path, and it is the one case the removal makes unreachable; the arm that reports it is kept because the
   error code still exists for the CLI and for a future client.

## Consequences

* `ADR-0104` decision 5's checkbox is superseded. Decision 7's gate and its location stand; what changed is
  that the flag is now set by the action rather than read from a field.
* The `warp` feature's modal is one row shorter and one `Tab` stop shorter, and the create is the only thing in
  it that registers anything.
* §11.4 remains satisfied in the sense the rule is about: the modal cannot open with the acceptance given, and
  nothing leaves the machine until the user acts. What is no longer true is that the acceptance is a *stored
  boolean the user toggled* — it is an event.
* If a future requirement needs a per-user record of when the terms were accepted, the place for it is
  `warp_state.tos_accepted_at`, which the backend already writes on a successful registration. The modal is
  not the place, and a checkbox was never the record.
