# ADR-0059: The AUX pool is one pool, and the occupants displace each other

Status: Accepted
Date: 2026-09-30

Amends: **ADR-0047** (an exit publishes from the shared AUX pool). That ADR established that the 208x
range is one namespace with two occupants and that the **exit** allocator must avoid the runtime's
ports. It stopped there. This ADR finishes the job: it gives the pool a single owner, makes the
**runtime** allocator respect the same range, and makes "put this on slot *n*" mean the same thing
whichever kind of occupant is on the slot.

Relates to: **ADR-0042** (exits are AUX-only, plural, protocol-free), **ADR-0040** (a strategy test is a
sweep).

## Context

Two reports from one session, which turned out to be one defect seen from two sides.

**Report A.** When Xray is being latency-tested, or sing-box runs more than about three groups, starting
sing-box does not fully work and it "writes a lot of open ports".

**Report B.** `shift+<n>` on a server row correctly replaces *another server* already on port 208N, but
when a **zapret strategy's exit** publishes on 208N it refuses with "busy by a foreign process" and does
nothing. The user's own statement of the invariant is the fix: *the AUX pool is one pool; the action
should take the slot whichever kind of occupant is on it.*

The pool is `2081..=2095` — fifteen ports, one per AUX slot the runtime model can hold.
`exit::HOST_PORT_BASE = 2081`, `exit::HOST_PORT_SPAN = 14`, and `exit_slot_port(slot) = 2081 + slot - 1`
for slot `1..=15`. The runtime's own SOCKS base is 2080, so its AUX connections are at 2081, 2082, … —
**the same ports**, by design.

The reservation was one-directional, and the direction that was missing is the whole of both reports:

* `exit_port_reservations` unions the runtime's *applied* and *desired* ports into the set the **exit**
  allocator avoids. ✔
* The **runtime** allocator did not return the favour. `find_available_port` checked only the ports the
  runtime already owned plus `ports::is_free`, and it searched **128 ports upward** from the primary —
  straight out of the pool and into the 2200s. A *running* exit is caught by the bind probe, but a
  *planned* one is not (the gap between "the exit decided" and "the container is listening"), and neither
  is a port a removed container has not released yet.

So the two writers could each plan into the other's space:

* **Report B**: the runtime planned an AUX on 208N while an exit was (or was about to be) published
  there. `validate_requested_ports` then ran its bind probe, found the port held, and reported
  `PortBusy: port 208N is busy by a foreign process` — a true statement about the *bind* and a false one
  about the *owner*, because the holder was this product's own exit.
* **Report A**: the exit published first, then the runtime's AUX sing-box slot tried to bind 2081…2095,
  one inbound per connection. Every colliding inbound logged `bind: address already in use`, the slot
  never became ready, and the more connections there were the likelier the overlap — which is the
  reported ">3 groups" and the "lots of open ports". The Xray latency test's sidecar adds transient
  holders on the same machine at the same time, which is why the test made it worse.

Two further facts made the pool oversubscribed in principle: `toggle_aux` refuses a seventeenth
connection (`conns.len() >= 16`) while the pool holds fifteen ports, so the ceilings did not agree.

## Decision 1 — the pool has one owner, in the layer that can see both occupants

The allocation is owned by `neko-control`, not by the runtime and not by the exit service. `neko-control`
is the only layer that reaches **both** the runtime handle and the container carrier, so it is the only
place where "is this slot free?" can be answered about both kinds of occupant at once.

The runtime keeps its allocator as a **fallback** — a plan built without an explicit port still needs
one — but the fallback is now **bounded to the pool** (`AUX_POOL_SPAN`, taken from
`exit::HOST_PORT_SPAN` rather than written as a literal so the two cannot drift) and reports a full pool
as `PortBusy` instead of escaping it. The primary keeps its wide search (`PRIMARY_PORT_SPAN = 128`),
because the primary is not an AUX channel: it has no slot number, nothing publishes over it, and its port
is the one the user configured.

This is the decision that makes the two allocators agree without either becoming a second source of
truth: one of them is bounded by the other's span, and the other is told which ports are taken.

## Decision 2 — a pinned slot is an eviction, and it runs in both directions

`shift+<n>` on a server row and `shift+<n>` on a strategy row both mean "slot *n* is this". Both now
displace whatever holds the slot before installing the new occupant:

* **server → slot** (`AppService::toggle_aux`): the pinned path already removed a *connection* that held
  the port. It now also calls `release_aux_exit(target)`, which stops the exit publishing there. The exit
  is stopped **before** the plan is applied, so the port is released rather than raced for.
* **strategy → slot** (`AppService::zapret_enable_at`): if a connection holds the port, it is taken off
  the slot first (`toggle_aux(holder, Some(port))`), and the slot is re-checked afterwards. A
  post-condition that is *checked* rather than assumed: if the slot is still held, the call fails naming
  the holder instead of proceeding into `exit_up`'s refusal and reporting a collision one layer away from
  its cause.

The two directions are the same rule, which is what makes the pool one pool *from the user's side* and
not only in the allocation code.

## Decision 3 — the one occupant that is not displaced, and why it is refused by name

A **probe** exit is not displaced. A probe is a measurement's instrument rather than a channel
(ADR-0052), and stopping it would silently end a test the user is running. So `release_aux_exit` refuses
with `Conflict` and a message that says the truthful thing: the slot is measuring a strategy, and it
frees itself when the test finishes.

Everything else follows from "whose port is it?":

* the port is held by a connection → release the connection;
* the port is held by a running transport exit → stop the exit;
* the port is held by a running probe exit → refuse, by name;
* the port is free → nothing to do;
* the port is held by a **foreign** process → not an error here at all. Nothing of ours is on it, and the
  plan's own port validation is the layer that names that case.

## Decision 4 — the container layer is asked only when it has to be

`release_aux_exit` probes the port first and only enumerates containers when the port is genuinely held.
An empty slot is the common case and these are keystrokes: a bind probe answers "free" without spawning a
`docker ps`, and a container listing on every `shift+<n>` would be a latency the user would feel.

## Consequences

**Positive.** `shift+<n>` means one thing on both kinds of row, and the two refusals that used to be
possible in the middle of a normal action are gone: no `busy by a foreign process` for a port this
product owns, and no `bind: address already in use` inside sing-box for a slot the exit had taken.

**Positive.** The runtime can no longer invent a port outside the pool, so "the AUX pool is 2081…2095" is
true of every AUX channel the product creates, which is what makes the slot number meaningful in the
first place.

**Negative.** A full pool is now a refusal rather than an escape hatch. An installation with fifteen AUX
channels already up cannot add a sixteenth by having it land on 2208. This is the honest answer — the
runtime model holds fifteen AUX connections — and it is reported as `PortBusy` with the range named.

**Neutral.** The runtime's fallback allocator is not deleted. A caller that builds a plan without naming
ports still gets one; it just gets one *inside* the pool.

**Neutral.** No schema change: nothing about the pool is persisted. The reservation set is derived from
the live runtime snapshot and the container listing on each call.

## References

* `crates/neko-runtime/src/zapret/exit.rs` — `HOST_PORT_BASE`, `HOST_PORT_SPAN`, and the test that pins
  the pool against the runtime's SOCKS base.
* `crates/neko-runtime/src/coordinator.rs` — `AUX_POOL_SPAN`, `PRIMARY_PORT_SPAN`, `assign_missing_ports`,
  `find_available_port`, `validate_requested_ports`.
* `crates/neko-control/src/zapret.rs` — `exit_slot_port`, `exit_port_reservations`,
  `runtime_port_holder`, `snapshot_port_holder`, and the pinned-port guard in `exit_up_with`.
* `crates/neko-control/src/app.rs` — `toggle_aux`, `release_aux_exit`, `zapret_enable_at`.
* ADR-0047 (the pool and the first direction of the reservation), ADR-0052 (a measurement is not a
  connection), ADR-0042 (exits are AUX-only and plural).
