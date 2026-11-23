# ADR-0239 — The mega key has four gestures, and an occupied channel is rebuilt

**Status:** Accepted (iteration 89).
**Date:** 2026-11-23
**Related:** `ADR-0237` (the third level is a member with a parent channel), `ADR-0169` (a channel
is a port), `crates/neko-domain/src/runtime.rs::{MegaKeyIntent, mega_key_intent, mega_occupant,
aux_key_intent}`, `crates/neko-control/src/app.rs::toggle_aux`.

---

## Context

The maintainer described one gesture — `shift+<n>` while a parent AUX is armed for third-level
management — with three outcomes, and then clarified a fourth:

1. the row is not part of a chain and the channel is free → add it;
2. the row is this parent's exit on that channel → remove it;
3. the channel is occupied by another chain → rebuild that chain with the row under the cursor;
4. the row is an exit **through another AUX**, and the target channel is also occupied → the same
   rebuild, now moving the exit from its old parent to the armed one.

The ordinary AUX key already has the first two shapes (`Add`/`Remove`) plus refusals. The new facts
are that a channel's identity is its **port**, so an occupant can be a different server, and that an
exit may already belong to another parent. The model must answer both without making the key's call
site decide policy.

## Decision

**1. `DesiredRuntime::mega_key_intent(parent_port, target_port, server_id) -> MegaKeyIntent` is the
one answer.** The variants are `Add`, `Remove { index }`, `Move { index }`, `Replace { index }`,
`RefusePrimaryRole`, `RefuseAuxRole`, `RefuseParentMissing`. Each carries the index control needs, so
the caller does not re-derive it.

**2. The order of the questions is the order of authority.**
`RefuseParentMissing` first (there is no hop to enter through), then the Primary role, then the AUX
role, then the server's own existing third-level entry, then the target channel's occupant. A move
onto an occupied channel returns `Move`; `mega_occupant(target_port)` names the chain that the same
gesture displaces, so control can ask one combined confirmation.

**3. A channel is rebuilt, not refused.** `Replace` is the maintainer's `shift+1` on another row: the
port is the identity, and a chain there is replaced. Control warns before acting; the model does not
hide the displacement behind a refusal.

**4. The AUX key refuses a third-level row.** `AuxKeyIntent::RefuseMegaRole` and
`ErrorCode::ServerHoldsMegaRole` say that the gesture which owns a third level is the mega key.
Treating `+` as a removal would let an ordinary key dismantle a chain, the same class of defect
`AuxMatchesPrimary` names.

**5. The mode itself is transient and belongs to the interface.** Arming, the yellow badge, the
flash that exits the mode and `Esc` are iteration 92's surface (`ADR-0241` in the research report);
this decision fixes what the key *means*, not how it is entered.

## Consequences

- Easier: add, remove, move and replace are one total function, testable without a runtime, and the
  TUI and the daemon cannot disagree about what a press does (`R8`, `R12`).
- Easier: a replaced AUX on the same parent port keeps every third level, because the model links by
  port.
- Harder: a single press can change two entries (the exit's old parent and the occupant of the target
  channel). The caller must compose one confirmation from `Move` plus `mega_occupant`, and the UI
  must not silently apply half of it.
- Harder: `ServerHoldsMegaRole` is a new error code and needs a modal sentence in iteration 92. Until
  then the generic error modal shows the message and detail.
- Must be maintained: the four gestures and the composite case are pinned in
  `runtime.rs::tests::{the_mega_key_has_the_four_gestures,
  a_move_onto_an_occupied_port_reports_both_facts}`; a future key must not re-decide them.
- Not decided here: whether one AUX may carry several third levels. The model allows any distribution
  up to fifteen; the UI may still restrict it.

## Alternatives considered

- **Refuse an occupied channel.** It contradicts the maintainer's gesture and would make `shift+1`
  on a fresh row fail for a reason the user cannot see on screen.
- **Key the gesture by server instead of port.** It cannot express "this channel, another server",
  and it breaks when the AUX behind the parent is replaced.
- **Let control decide by inspecting the plan.** It puts the same four cases in two places; the AUX
  key's history is the measured cost of that.
- **Return only a bool ("toggle").** It cannot distinguish remove from move or replace, so the
  confirmation would lie about what is about to happen.
