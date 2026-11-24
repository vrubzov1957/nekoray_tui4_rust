# ADR-0240 — A third-level chain is its own process with an allocated internal entry

**Status:** Accepted (iteration 90).
**Date:** 2026-11-23
**Related:** `ADR-0237` (the third level is a member with a parent channel), `ADR-0238` (its public
port run), `ADR-0239` (the four gestures), `ADR-0169` (the TUN names a channel by port),
`crates/neko-runtime/src/plan.rs`, `crates/neko-runtime/src/chain.rs`,
`crates/neko-runtime/src/singbox/compiler.rs::compile_mega`,
`crates/neko-runtime/src/coordinator.rs::{apply_mega, assign_mega_in_ports}`,
`crates/neko-store/migrations/0031_runtime_journal_mega_slot.sql`,
`tmp/mega-chain-2026-11/research-report.ru.md` §6.3–6.4.

---

## Context

Iteration 89 gave the model a third level but no process: `RuntimeConnection.parent_port` named the
AUX channel a child enters through, and nothing compiled or started it. The measured topology is
`Primary → AUX → AUXM`, and the last hop works by the child dialling the parent's **internal**
SOCKS entry; the parent routes that entry into its own server outbound, which already hops into the
Primary's `chain-in`.

Two facts force the shape:

- The third-level node may need a different engine from its AUX, so it cannot be an outbound inside
  the AUX process.
- Its failure must not take the AUX down: a user with a working two-level chain should lose only the
  optional third level.

The internal entry is the hard part. The model names the child's **public** `308n`; the parent's
entry is a loopback port that appears in no model field, and it must be the *same* number across
applies. If it changed, the AUX's compiled config would change, the semantic hash would differ, and
the AUX — with every child — would restart on every apply for no visible reason. A port chosen by a
pure function cannot be probed for liveness; a port chosen fresh on each apply is unstable.

## Decision

**1. One `SlotPlan` per chain.** `RuntimePlan.mega: Vec<SlotPlan>`, one process on
`RuntimeSlot::Mega` per child, with its own controller port (`MEGA_CONTROLLER_OFFSET + index`). The
plan is identified by the child's public port — the same identity `parent_port` uses one level up.

**2. The parent AUX gains one `mega-in` per child.** A loopback-only SOCKS inbound with the session
credentials, plus a rule to the AUX's **own** outbound. Routing into `chain-hop` instead would send
the child round the AUX twice. The inbound's port is in the AUX's `expected_listeners`, so a child is
not considered ready before the entry it dials exists.

**3. The internal port is allocated by the coordinator, in the `chain-in` window, and remembered.**
`choose_mega_in_ports` takes the previous answer and reuses it; a new child probes for a free
admissible port and never takes a plan port, the TUN bridge or the session's `chain-in`. The actor
keeps the map for its lifetime and prunes it to the chains that still exist. This is the one place
the port lives; it is not in the model, the snapshot or the API.

**4. The child's config is `compile_aux`'s shape, one level down.** A public SOCKS listener on `308n`,
the node's outbound with `detour: chain-hop`, and a hop aimed at the parent's internal port. Its
outbound loses `domain_resolver` for the same reason an AUX's does (`CD-08`).

**5. A sidecar-backed child is bridged, and its sidecar carries the hop.** An Xray/`sing-box-lx`/WARP
exit is bridged by the control layer to a loopback SOCKS sidecar, and that sidecar is handed the hop
into the parent's internal port — the control layer reserves the port before it renders the sidecar
(`ADR-0248`). `compile_mega` therefore emits the bridged slot: a SOCKS dial to the sidecar, with no
`detour` of its own. *(Amended by `ADR-0248`, iteration 96: this decision used to refuse the child
because the port was not handed over yet.)*

**6. The journal holds one row per chain.** The store's `runtime_journal` key becomes
`(slot, plan_hash)`; `plan_hash` is already unique per compiled process. Without it the second chain
would overwrite the first and an orphan could not be reaped after a crash.

## Consequences

- Easier: a third-level failure is local, and the two-level chain is unaffected (`ADR-0241`).
- Easier: a mixed-engine third level is possible without a second topology.
- Harder: the coordinator owns one more piece of state (`mega_ins`) that must survive applies and be
  pruned when a chain is removed.
- Harder: the previous AUX's internal listener is still bound while a new one is probed, so a moved
  child may land on a different internal port than before. That is invisible to the user and does not
  leak.
- Must be maintained: the journal key change is a schema migration (`0031`); a database from before
  it is rebuilt with the same rows.
- Decided by `ADR-0248` (iteration 96): the control layer reserves the internal port through a
  coordinator command before it starts the child's sidecar, so the port stays out of the model, the
  snapshot and the API — the reserve is an in-process answer, not stored state.

## Alternatives considered

- **Render the third level as an outbound inside the AUX process.** It cannot use a different engine,
  and a failure of the child would restart the AUX.
- **Derive the internal port from the child's public port.** Deterministic, but a base inside the
  `chain-in` window would put it on top of the AUX block or `chain-in` itself, and there is no probe
  to step over a busy port.
- **Choose a fresh free port on every apply.** It changes the AUX's config hash and restarts the
  parent and every child on every apply.
- **Keep the journal `slot`-only key and journal only one chain.** An installation with two chains
  would leave one process unreachable after a crash, holding a public port.
- **Bridge a sidecar-backed child without the hop.** It would dial the node directly — the exact leak
  the chain track exists to prevent.
