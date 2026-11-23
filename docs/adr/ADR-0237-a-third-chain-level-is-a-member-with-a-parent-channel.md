# ADR-0237 — A third chain level is a member with a parent channel, and it fails closed

**Status:** Accepted (iteration 89).
**Date:** 2026-11-23
**Related:** `ADR-0169` (the TUN names a channel by port), `ADR-0203` (WARP rides the Xray
sidecar), `crates/neko-domain/src/runtime.rs::{RuntimeConnection::parent_port,
DesiredRuntime::normalize, mega_key_intent}`, `crates/neko-domain/src/chain.rs::{ChainMember,
ChainMegaMember, mega_support}`, `tmp/mega-chain-2026-11/research-report.ru.md`.

---

## Context

The chain has had two roles: a Primary and up to fifteen AUX channels. The maintainer asked for a
third: traffic enters at the Primary, transits an AUX, and exits through another node (`AUXM`) on its
own SOCKS port. The laboratory stand measured the path working on real nodes, including mixed engines
and WARP at every level.

The model could not express it. `RuntimeConnection` had one role flag, `aux()` returned every
non-Primary member, and `DesiredRuntime::normalize` counted all of them against one ceiling. The
chain session is `#[serde(skip)]` (`CD-01`), so a plan restored after a restart has no intent while
its rows may still name a third level — and a third-level listener that starts without a hop is a
**direct** channel, the leak the whole chain track exists to prevent (`R2`).

Two engine facts shape the model:

- `sing-box check` accepted a self-referential `detour` in the stand, so a loop is not caught by the
  engine and must be a model invariant.
- The third level may need a different engine from its AUX (Xray, `sing-box-lx`, stock). That is a
  reason for a separate process, not for a different topology, and it does not change this decision.

## Decision

**1. A third-level member is `RuntimeConnection` with `parent_port: Some(public_aux_port)`.** The
field is `#[serde(default, skip_serializing_if = "Option::is_none")]`: an older `desired_json` reads
as "no third level", and an ordinary plan serialises byte-identically. The role is inferred — the
`primary` flag first, `parent_port` second — and the two are mutually exclusive.

**2. The parent is a port, not a server id.** `2082` is the channel; the server behind it may be
replaced by `shift+1` on another row without rewriting the third level. This is the same choice
`ADR-0169` made for the TUN's target, for the same reason: the thing a user points at is the channel.

**3. The role iterators split at the level they describe.** `aux()` returns first-level channels
only; `mega()` returns third-level members; `mega_occupant(port)` answers which chain owns a
third-level port. `tun_aux_target`/`tun_aux_connection` accept either level, because a TUN attaches to
a channel and both levels are channels.

**4. Depth is exactly two, and one server holds one role.** `normalize` refuses a member whose parent
is itself a third-level member, a member that is both Primary and third level, and a plan where one
`ServerId` appears twice. A parent that is a first-level AUX whose port is not assigned yet is
accepted — port assignment runs after `normalize` — and is re-checked by `apply` once the plan is
complete.

**5. No third level without chain intent.** When `chain == None`, `normalize` removes every
`parent_port` entry before anything else. The failure mode is a listener on `308n` with no hop; the
rule is fail-closed rather than "keep it and hope the session comes back".

**6. The snapshot carries channels, not secrets.** `ChainSnapshot.members` names each AUX with its
port, and `ChainSnapshot.mega` names a third level by its parent server, parent port, exit server and
exit port. `mega` is `#[serde(default)]`, so an older daemon's answer reads as "no third level". The
session password and the internal `mega-in` port are not part of the shape (`R11`).

**7. A third level is judged against its immediate parent.** `mega_support(child, parent)` reads the
one protocol table with the AUX as the upstream: a QUIC exit over a QUIC transit AUX is
`QuicOverQuic` even when the Primary is TCP. The table itself is unchanged (`R12`).

## Consequences

- Easier: the domain can describe the measured topology without a second plan type, and a replaced
  AUX keeps its third level because the link is a port.
- Easier: the two ceilings are the two port runs, so the model and the namespace cannot drift.
- Harder: `ChainSnapshot.members` changed element type from `ServerId` to `ChainMember`. The daemon
  and the TUI ship together and no snapshot is persisted, but it is a wire change and the ADR records
  it.
- Harder: a hand-edited `desired_json` with a duplicate server or a third-level Primary is now an
  error rather than a silently compiled plan. That is the intended direction.
- Must be maintained: the fail-closed `retain` and the optional `mega` field are asserted by
  `scripts/verify-static.py`, because their failure mode is invisible until traffic leaves directly.
- Not decided here: the third level's own process, its configs, its start order and its partial
  failure. Those are iteration 90's contract.

## Alternatives considered

- **A separate `ChainMega` plan type.** It duplicates the member, the port rules and the TUN target,
  and every reader would need a second shape.
- **Reference the parent by `ServerId`.** It breaks the maintainer's gesture: replacing the AUX on
  the same port would orphan the third level or force a rewrite of every child.
- **Keep third-level rows when intent is absent and let `compile_plan` filter them.** Two barriers
  are better than one for a leak, and a plan that still names a parent is not a plan the model should
  hold.
- **Trust the engine to reject a `detour` loop.** The stand measured that it does not.
- **Count every non-Primary member as an AUX and raise the ceiling.** It would let a plan bind a
  port outside the run and make the footer's `N` wrong.
