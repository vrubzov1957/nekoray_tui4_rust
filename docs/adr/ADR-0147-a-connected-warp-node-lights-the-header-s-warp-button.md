# ADR-0147 — a connected WARP node lights the header's Warp button

**Status:** Accepted (iteration 53, follow-up).
**Date:** 2026-10-13
**Related:** `ADR-0104` (the control exists), `ADR-0112`/`ADR-0117` (the WARP group is an ordinary
labelled group; **amends** `ADR-0117`'s "no lit state" decision), `ADR-0135` (the consolidation those
two were folded into), `ADR-0037` (the interface may not claim a state it cannot back up), `ADR-0048`
(the blue/purple split for the zapret tier), `CD-20` (chain has no Cargo feature).

---

## Context

The header's controls use colour to distinguish two different facts, and the distinction is the point:

- **zapret** (`z`) — blue while the tier is armed and steering nothing, purple once a strategy's exit
  is actually steering, red when the container router it needs is gone (`ADR-0048`).
- **chain** (`C`) — blue for a plan, purple for a chain that is carrying traffic.

`Warp` (`w`) did not. `ADR-0117` reduced it to two states — `Hidden` and `Shown` — on the ground that
the third one had reported a WARP *phase*, and there is no phase any more: a WARP tunnel used to be a
subsystem with a state of its own, and since `ADR-0135` a WARP node is an ordinary `servers` row whose
liveness the table paints. That argument is right about the phase.

What it does not cover is the question the maintainer then asked of the header:

> если warp группа включена — синяя кнопка как сейчас, но если хотя бы одна нода из warp группы
> подключена, хотя бы в chain или не chain режиме — то делать её сиреневой

"Is anything of WARP carrying traffic right now" is answerable, and the table does **not** answer it
in general: the catalogue holds one group's rows, so a WARP node connected from its own group stops
being visible the moment the user switches to another group. The header is the one surface that sees
the whole session.

---

## Decision

**1. `WarpControl` gains a third state, `Active`, painted purple.**

| State | Meaning | Colour |
| --- | --- | --- |
| `Hidden` | the group is out of the walk **and** no node of it is connected | muted |
| `Shown` | the group is in the walk, no node of it is connected | blue |
| `Active` | at least one node of the group is connected | purple |

Purple is `theme::PURPLE` — the same constant an active zapret tier and an active chain take. The
colour has to mean one thing across the header, and a fourth shade for WARP would turn the header into
a puzzle.

**2. `Active` is decided first, so it outranks `Hidden`.**

```rust
if self.warp_node_connected() { WarpControl::Active }
else if self.warp_hidden       { WarpControl::Hidden }
else                           { WarpControl::Shown }
```

`w` takes the group out of the walk; it disconnects nothing. Muting the control over a live channel
would claim "WARP is not in use", which is the claim `ADR-0037` forbids — and the same ordering the
zapret tier already uses, where the traffic fact is the one that wins. `is_shown()` therefore stays
`!matches!(self, Hidden)`, now documented as "the control is lit", not "the group is on screen".

**3. "Connected" means an applied connection whose slot is observed ready.**

`UiState::warp_node_connected` walks `runtime.applied.connections`, filters by `effective_connection`
(the slot applied `Running` *and* observed ready, the same predicate `shareable_connections` uses), and
asks whether the server's group is the labelled one. `desired` is not consulted: it holds intent, and
after a refused apply the two disagree.

Because the AUX channels are applied connections too, a WARP node going through a Primary in a chain
counts exactly as one connected on its own does — which is what was asked for. Chain or not chain, the
colour means the same thing.

**4. Group membership comes from the catalogue, falling back to the session's memory.**

`UiState::server_group` reads `catalog.row(id).group_id` first and `seen_labels[id].group_id` second.
The second source is the one that makes the control work at all: the catalogue holds one group's rows,
so the fallback is what keeps the colour correct after the user switches away from WARP. A server this
session has never loaded resolves to `None`, and the control then says "not connected" — the answer it
gave before this existed, and never a fabricated purple.

The alternative predicate — "the node is `Wgx` or `Mu`" — was not used. It is a property of the
protocol, not of the group, so a WARP node moved out of the group would light the button and a
non-WARP node inside it would not. The request was about nodes **of the WARP group**.

---

## Consequences

- **The header now answers the same question for all three subsystems**: armed vs. carrying traffic.
  `z`, `C` and `w` read the same way.
- **A restore can leave the button blue for a moment.** A restored snapshot names servers whose groups
  this session has never opened; the runtime resolver's one read closes the gap, and until it lands the
  control says "not connected". That is a delay in a colour, not a wrong colour.
- **`ADR-0117` is amended, not superseded.** Its identity rule — the group is found by its *label*, its
  nodes are self-contained rows — is untouched and is what this decision builds on. Only the "no lit
  state" decision changes, and it changes because the state is now derived from connections instead of
  from a subsystem phase.

---

## Rejected

- **A live WARP subsystem snapshot** — the thing `ADR-0117` deleted for cause. There is no phase to
  publish, and reintroducing one to colour a button would be a second opinion about whether a tunnel
  works, which is exactly what that record removed.
- **Lighting on `desired`** — after a refused apply the plan says connected while nothing is running
  (`F-3`); the button would be purple over a connection that never came up.
- **Protocol instead of group** — see decision 4.
- **A fourth colour** — see decision 1.

---

## Evidence

| ID | Observation |
| --- | --- |
| E-1 | With the two-state `warp_control` restored, three tests fail: `only_a_node_of_the_warp_group_lights_the_control`, `an_aux_node_of_the_group_lights_the_control`, `a_connected_node_outranks_hiding_the_group`. |
| E-2 | With `WarpControl::Active` painted `BLUE`, `a_connected_node_paints_the_button_purple` fails. |
| E-3 | `a_channel_that_is_not_ready_does_not_light_the_control` holds with the applied slot `Running` and no observation, and flips when the observation lands. |
| E-4 | `a_node_the_session_cannot_name_does_not_light_the_control` holds before `remember_endpoint` and flips after it, which is the group-switch case end to end. |
