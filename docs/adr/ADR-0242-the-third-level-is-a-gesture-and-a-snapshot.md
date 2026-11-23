# ADR-0242 — The third level is a gesture, and a snapshot carries it by slot

**Status:** Accepted (iteration 91).
**Date:** 2026-11-23
**Related:** `ADR-0237` (the third level is a member with a parent channel), `ADR-0238` (its port
run), `ADR-0239` (the four gestures), `ADR-0240` (one process per chain), `ADR-0241` (order and
partial failure), `crates/neko-control/src/app.rs::toggle_mega`,
`crates/neko-control/src/chain.rs::check_mega_members`, `crates/neko-domain/src/layer.rs`,
`crates/neko-api/src/wire.rs::MEGA_PATH`.

---

## Context

Iteration 89 gave the model a third level and iteration 90 gave it a process, but nothing outside a
hand-built plan could create one, and a saved snapshot could not describe one. The maintainer's
gesture is explicit:

- `shift+m` on a connected AUX channel arms that channel for third-level management;
- `shift+<n>` on a row adds/removes/moves/rebuilds a chain on channel `base + 1000 + n`, entering
  through the armed AUX;
- the numeric gesture leaves the mode, and `Esc` leaves it too.

Two facts have to be decided somewhere other than the key handler: what the gesture **means** for the
plan, and what a **snapshot** must store so a restore can rebuild the same chain. `neko-domain`
already answers the first (`mega_key_intent`, `ADR-0239`) and the port run (`ADR-0238`); this ADR
records how control reaches that answer and how a layer stores the result.

## Decision

### 1. One service gesture, three explicit facts

`AppService::toggle_mega(server_id, parent_port, target_port)` takes the row, the AUX channel the mode
was armed on, and the third-level port the number names. The meaning is
`DesiredRuntime::mega_key_intent`, unchanged from `ADR-0239`: remove, move, rebuild, add, or one of
three refusals. The handler reads the parent's **spec from the plan**, never from the caller: a port
names a channel, and which node is on it is the plan's fact.

The gesture refuses when the chain is **not applied** (`ChainRequiresPrimary`, detail naming
`shift+c`), because a child started now would dial nothing and listen on its public port — the direct
listener `R2` forbids. A row that holds the Primary is `AuxMatchesPrimary`; a row that holds an AUX
channel is the new `MegaMatchesAux`. Both say what the model is rather than performing a different
action than the key asked for.

### 2. The child is judged against its immediate parent

`check_mega_members` calls `mega_support`, and `mega_warning` answers the one-row question the
interface asks before the act. The table is the same one `chain_support` uses; the only change is
which node is the upstream. The snapshot layer gets the protocol-level entry point
(`mega_support_for`) because it holds protocols, not specifications.

### 3. Replacing an AUX keeps its chains

A child names its parent by **port** (`ADR-0237`), and `shift+<n>` on another row keeps that port's
number. So replacing the AUX node leaves every child in the plan pointing at the same channel, and the
next apply rebuilds each child against the new node — which is what the maintainer asked for. Control
exposes `DesiredRuntime::mega_children(port)` so the interface can warn *before* the act; nothing
dismantles a chain to free a row.

### 4. A layer stores two slots, never a port

`LAYER_SCHEMA_VERSION` becomes 3 and `RuntimeLayer.mega: Vec<LayerMegaMember>` carries
`parent_slot` (the AUX slot) and `slot` (the third-level slot). Slots rather than ports for the same
reason every other pinned thing in a layer is a slot: the base can move between the save and the
restore (`NEKOTUI_BASE_PORT`). `integrity` gains three rules:

- **I-9** — a third-level slot is inside `1..=MEGA_SLOTS`, is unique, and its `parent_slot` names an
  AUX member of the same layer;
- **I-10** — a layer with a third level must have `chain` on; without it the child would restore as a
  direct listener;
- **I-8 (extended)** — a TUN target names exactly one channel, in the AUX run (`tun_slot`) or the
  third-level run (`tun_mega_slot`), and that channel must be in the layer.

The two TUN fields are separate because the runs overlap numerically: `2` is `2082` one level up and
`3082` one level down, and one number that means both is a layer that cannot say which channel the
capture dialled. A version 1 or 2 row reads with `mega: []` and `tun_mega_slot: None`, which is the
only thing it could have meant.

### 5. Restore is ordered and partial by policy

The restore plans the third level **after** the AUX set, because a child's entry is one of those
channels. A child is skipped (not refused) when its server is gone, its parent was skipped
(`MegaParentGone`), its port is busy, the chain gate is closed (`ChainNotRestored`), or the child
cannot sit behind that parent (`Unsupported`). A child the coordinator could not start after the
apply is a `Skipped::Mega { StartFailed }`, not a rollback: the two-level chain is working and
`ADR-0241` says an optional level must not take it down. `verify_applied` therefore checks the
Primary, AUX and TUN aggregates and deliberately **not** the third-level aggregate.

### 6. One route, both transports

`POST /v1/runtime/mega` carries `{server_id, parent_port, target_port}`. A separate route from
`/v1/runtime/chain` because it names three things the chain flag does not, and a query string would
make them optional. The client's embedded and remote arms take the same three arguments, and a parity
test asserts it.

## Consequences

- Easier: the gesture and the key cannot disagree — one pure function decides, and the service only
  validates what it needs to load.
- Easier: a snapshot of a three-node chain restores in the right order, and a child lost to a dead
  parent is named rather than silently dropped.
- Harder: the layer now has two TUN fields and three more invariants; a writer that forgets
  `tun_mega_slot` records a third-level TUN as a Primary TUN, which `I-8` then refuses at capture.
- Harder: `Skipped` and `LayerWarning` grow one variant each, and every surface that prints a skip
  must know it.
- Not decided here: a **sidecar-backed** third level (Xray, `sing-box-lx`, WARP) is still refused by
  the compiler. Its sidecar needs the hop into the parent's internal `mega-in` port, which the
  coordinator allocates during `apply`; handing that port to a sidecar that must start **before** the
  apply needs a pre-apply allocation or a new coordinator command. The refusal is the safe state and
  is recorded in the iteration 91 report as a known limitation.
- Not decided here: whether the interface should offer a second child on the same AUX channel. The
  model and the compiler allow it (one `mega-in` per child); iteration 92 decides what the mode
  presents.

## Alternatives considered

- **Let the TUI decide add/remove/move/rebuild.** Two implementations of one rule, and the API would
  need a third. The model already answers it (`ADR-0239`).
- **Key the layer's third level by port.** A base change would move every channel, and the layer would
  restore a chain on ports nobody is using.
- **Reuse `tun_slot` for a third-level TUN.** Two meanings for one number; `I-8` could not tell an AUX
  channel from a third-level one.
- **Fail the whole restore when a child does not start.** The user loses a working AUX for an optional
  level, and the failure reads as a full disconnect (`ADR-0241`'s argument, applied to restore).
- **Dismantle the children when their AUX is replaced.** The maintainer asked for the opposite: the
  chain is rebuilt against the new AUX, and the warning is the place the user agrees to it.
