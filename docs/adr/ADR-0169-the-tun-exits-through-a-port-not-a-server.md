# ADR-0169 — the TUN exits through a port, not a server

**Status:** Accepted (iteration 65).
**Date:** 2026-10-30
**Related:** `ADR-0030` (the two planes were exclusive), `ADR-0048` (the exit is a container, so they are
not), `ADR-0062` (the zapret group is storage, not a group), `ADR-0063` (the distribution block has one
base port), `ADR-0124` (a layer holds no secret), `ADR-0132` (the bridge port moves above the block),
`ADR-0138` (one server, one role), `ADR-0166` (a start restores what the daemon last saw), and the
snapshot handbook §5.4, §8.2, §9.1.

---

## Context

**What TUN is, in this product.** It is not a tunnel and it owns no upstream. It is sing-box on the host
capturing every packet and forwarding it to a **local SOCKS port** whose owner already holds the
upstream connection. `tun_config` emits one outbound — `{"type":"socks","server":"127.0.0.1",
"server_port":<port>}` — and a `final` that follows the profile (`profile_final`: `proxy` in Global mode,
otherwise the profile's `final_outbound`). Everything else about the plane follows from that one
sentence: the TUN's *reachability* is the port's reachability, and the TUN's *choice of exit* is a choice
of port.

**What the port was.** Until this iteration it was always the same port: `TUN_BRIDGE_DEFAULT_PORT`
(2208), a SOCKS inbound the Primary's own sing-box config carries (`single_config` adds `tun-bridge-in`
with the rule `{"inbound":["tun-bridge-in"],"outbound":"proxy"}`, placed **before** the user's split
rules, `CD-06`). The bridge exists for that rule and not for the port number: without it the TUN's
traffic would enter the Primary's config and be subject to the user's split rules, which could send it
somewhere the user did not ask the TUN to go.

**What an AUX channel already is.** `compile_aux` emits a config with **no split rules at all**. Its only
rule is `{"inbound":["aux-socks-in-N"],"outbound":["aux-proxy-N"]}` and its `final` is `direct`. That is
exactly the semantics `tun-bridge-in` provides on the Primary — *this inbound, this outbound, nothing
else* — because the AUX channel is a single-purpose listener by construction.

**What a chain does.** The hop lives on the AUX **outbound** (`set_detour` → `chain-hop`, a SOCKS client of
the Primary's `chain-in`, `CD-03`/`CD-04`/`CD-08`). The AUX's inbound is untouched by chain mode.

**The request.** Let the TUN exit through an AUX channel — including one that is in chain mode — so that a
machine can capture its traffic into a server that is *not* the Primary.

## Decision

**1. An AUX TUN needs no new inbound, no new port and no new engine.**

The AUX process's own SOCKS listener already has the "this inbound → this outbound, and nothing else"
property the bridge was built to provide, and it carries no user split rules that could re-route the
captured traffic. So `tun_config` is handed `upstream_port = <the AUX's own socks port>` and the TUN
dials the listener that is already there. Nothing is bound twice; `tun_bridge_port(base)`'s collision
arithmetic is untouched, because an AUX TUN binds nothing. The TUN slot's own readiness listener is its
clash controller port and never the bridge, so an AUX TUN does not wait on a port that will not be bound.

Chain mode is untouched for the same reason: the hop is on the AUX outbound, and the TUN's config gains
no chain key. A TUN that rides a chained AUX rides the chain **because the AUX does**, not because the
TUN learned about it.

**2. The target is a port, and the port is a member of the plan.**

`DesiredRuntime` gains `tun_aux_port: Option<u16>`, where `None` means "a Primary TUN" — the only other
possibility, and the meaning every layer written before this iteration already had.

A `ServerId` was the obvious field and is the wrong one. The maintainer's rule is about the **channel**:
`shift+<n>` onto another server replaces the occupant of the same port, and the TUN must stay up; removing
the last member on that port takes the channel down, and the TUN must come down with it. A port expresses
both rules directly and a server expresses neither. The rule is enforced in one place,
`DesiredRuntime::normalize`: a target survives only while a non-Primary member holds the port, so a
switch keeps it, a removal clears it, and switching SOCKS off clears it — no caller has to remember.

`tun_aux_target()` and `tun_aux_connection()` are the two readers, and both answer `None` when the TUN is
off, so "there is a target" can never be true of a plane that is down.

**3. `t` and `shift+t` are one gesture once the plane is up.**

`t` sets `tun_aux_port = None` and flips `tun_enabled`; `shift+t` (`Action::TunAux`, `POST
/v1/runtime/tun/aux`, `AppService::toggle_tun_aux`) turns an **already-on** TUN off, whichever target it
had, and otherwise attaches it to the channel of the row under the cursor. So in the state where the plane
is up, the two keys do the same thing, which is what the maintainer asked for and what keeps a second
keystroke from being a way to move a live capture without saying so.

The port is resolved by the **service**, from the applied snapshot, and not by the client: the port is the
coordinator's, a client that named one would be describing state it does not own, and the "this server has
no AUX channel" refusal is then the same sentence for a local and a remote caller (`CD-19`).

**4. A Primary TUN still requires a Primary; an AUX TUN requires its own channel.**

`P13` used to ask one question — "is there a Primary?" — because there was one possible target. It now
asks the question its target makes meaningful: a Primary TUN is skipped with `NeedsPrimary`, and an AUX
TUN is skipped with `TunChannelGone` when its channel is not in the plan. The chain gate
(`ChainTunDisabled`) and the authorization check (`NotAuthorized`) are about the **composition** and the
**machine**, not about the role, so both apply unchanged to either target. When the chain gate is what
dropped the AUX set (`F-01`), the TUN names `ChainNotRestored` instead, because that is the reason the
user can act on.

**5. The layer stores a slot, and a version 1 layer means a Primary TUN.**

`RuntimeLayer` gains `tun_slot: Option<u16>` and `LAYER_SCHEMA_VERSION` goes 1 → 2. A slot and not a port,
for the reason every slot in that module is a slot: the port is `base + slot`, and the base can move
between the save and the restore. `build_target` is the one place that knows which base is in force, so it
is the one place that turns the slot back into a port.

**A version 1 payload deserialises into a valid version 2 layer with no migration step**: the new field is
`#[serde(default)]`, and the old layer's only possibility — a Primary TUN — is exactly what `None` means.
`integrity` accepts `1..=LAYER_SCHEMA_VERSION`; `plan_restore` refuses only a **newer** schema. The
interpretation is stated rather than silent: `LayerWarning::LegacyPrimaryTun` travels in the plan (so the
confirmation and the outcome both print it) and `layer.legacy_tun` is logged once in `begin_restore`,
which is the one place both restore sources pass through. No data is lost, and nothing is guessed at.

**6. `I-8` keeps the layer's target honest.**

A target requires the TUN, must be a real slot, and must be held by an AUX member of the same layer. The
capture filters on the last clause before writing (`tun_target_slot`), because a snapshot this build
refuses to read back is a worse outcome than one that names the Primary.

**7. zapret is refused, with the exit's own SOCKS port named.**

A zapret exit's egress is a container, and that container's traffic already leaves through the TUN —
separation was attempted and never worked, and the maintainer's instruction was explicit: if a correct
exclusion cannot be found, refuse and say so. `shift+t` on a strategy row raises
`ModalState::TunAuxZapret`, which names the loop and points at the exit's published `127.0.0.1:<port>` —
the same reachability, without capturing the machine. The TUI refuses before calling the service, so
there is no wire request to answer.

## Consequences

* A machine can capture into any AUX channel, chained or not, without a second inbound, a second bridge
  port or a change to `tun_bridge_port`'s arithmetic. The Primary's TUN is byte-for-byte what it was.
* `m` marks the row whose channel carries the TUN — for the Primary too, which is the half the maintainer
  asked for by name. The mark names the **channel**, not the bridge: for a Primary TUN the port the kernel
  dials is an internal number the user never types.
* `tun_active()` no longer requires `primary_active()`: it asks "is the slot up **and** is the thing it
  dials up", which for an AUX TUN is the channel. An AUX-only runtime with a TUN is now a state the
  interface can name instead of one it painted as "runtime off".
* The snapshot round-trips an active AUX TUN. An old layer restores as a Primary TUN, says so in the plan
  and in the log, and loses nothing.
* Three refusals instead of one: `TunAuxNeedsAux` (no channel), `TunAuxZapret` (the raw tier) and the
  service's `InvalidArgument` for the same "no channel" answer on a remote client. The first two are
  `Enter`/`Esc`-dismissable; the confirmation is `Enter`-only.
* `SkipReason::TunChannelGone` is a new reason the report can print, and `LayerWarning::LegacyPrimaryTun`
  a new warning, so neither the partial-restore list nor the confirmation has to borrow a sentence that
  means something else.
* A TUN on a **zapret exit** remains impossible. That is a refusal, not a gap: the exit is a container
  whose egress is the TUN, so the two cannot be composed without a loop, and the modal says which key
  reaches the same server instead.
