# ADR-0047: An exit publishes from the shared AUX pool, and it can be shared to the network

Status: Accepted
Date: 2026-09-29

Extends: ADR-0042 decision 1 (a zapret exit is AUX-only and plural) — that decision made an exit an
AUX channel; this one makes it *an AUX channel the user can actually reach like the others*.

Extends: ADR-0044 (the container exit is the raw tier's main path) — the main path's ports have to be
the ones the rest of the product and the user's client configuration already use.

Supersedes: **ADR-0045 decision 3**, which said a pinned slot "is **not** the 208x AUX range" and gave
an exit a published-port range of its own (`12081+`). That decision is reversed here. Per the project's
rule that an accepted ADR is a fixed document, ADR-0045 is not edited; its direction on `z`-arming and
on `+`/`shift+<n>` starting an exit stands, and only the range it named changes.

## Context

ADR-0041/0042/0044 put the engine in a container whose SOCKS listener is published on a host port, and
ADR-0045 chose that port from a dedicated range: `HOST_PORT_BASE = 12081`, span 15. The `exit.rs` module
docs stated the reason as a contract — "three disjoint ranges, three owners": the 208x AUX listeners,
the 12081+ published ports, and the image's own 1080. Keeping them apart made a port listing readable
and made the collision search trivial.

The user's report is that the isolation cost more than it bought:

> «нужно выдавать порты для zapret стратегий из aux пула общего (от 2081, а не 12081 …) в выдаче находя
> свободный ближайший с учётом aux vpn серверов, и с возможностью расшарить в сеть как и для обычных
> прокси … Подумай как грамотнее реализовать чтобы не было кончиков ни в каких подсистемах.»

Three things are behind it, and they are the design facts:

1. **An exit *is* an AUX channel.** ADR-0042 gave it that role; the port range contradicted the role.
   A client (`ZeroOmega`, a browser SOCKS setting, a router rule) is configured with *ports the user
   already uses for AUX*, and a strategy reachable only on `12081` is a second class of foot-out.
2. **The AUX model is plural and small.** `DesiredRuntime::normalize` refuses more than sixteen
   connections — a Primary plus fifteen AUX. Choosing a *separate* fifteen-port range for exits means
   the machine can represent thirty auxiliary channels while the model can route sixteen; the extra
   range is a fiction that only hides the ceiling.
3. **Sharing to the LAN was never expressible.** A server AUX can be shared (`shift+-`, which binds
   its sing-box inbound on `0.0.0.0`), and the user asked for the same for an exit. The carrier
   hard-coded `-p 127.0.0.1:<port>:<port>`, so there was no state to toggle and nothing for the `m`
   window to print.

## Decision 1 — the published port is the next free port of the shared AUX pool

An exit publishes on the first free port of the pool that begins one above `cfg.socks_port`'s default —
`HOST_PORT_BASE = 2081`, fifteen slots (one per AUX channel the model allows). The Primary's `2080` is
never taken, because an exit is AUX-only (ADR-0042 decision 1). The container's own SOCKS port stays
fixed at `1080` and internal: it is inside the netns, no client can dial it, and nothing about it
changes.

The `exit.rs` "three disjoint ranges" contract is therefore **replaced**, not amended: there are two
ranges and one shared pool, and the pool has two writers (the runtime's listener allocator and this
one). That is the trade this ADR makes, and decision 2 is how it is made safe.

## Decision 2 — one allocator, an explicit reserved set, and a bind check

The pool is one namespace with two writers, so allocation is
`ports::allocate_reserved(preferred, span, reserved)` and the reserved set is the union of:

* the ports the runtime's **applied** connections hold (`snapshot.applied.connections[].socks_addr`);
* the ports the runtime has **planned** — `snapshot.desired.connections[].socks_port`. This is the
  half a bind probe cannot see: between "the runtime decided on 2083" and "sing-box is listening on
  2083" the port is free to bind and must still be reserved;
* the ports **other exits** publish on, from the carrier's own listing.

The runtime's side needs no change: its `find_available_port` already calls `ports::is_free` (a real
bind test), so a port a running container publishes is skipped there, and a LAN-shared exit binds
`0.0.0.0`, which fails the loopback probe as well. The union closes the one remaining window — a
planned-but-unbound AUX port — from the exit's side.

The mapping from a hotkey to a port lives in one place, `neko_control::exit_slot_port`, and `exit_up`
**refuses** a caller-supplied port outside the pool: the three doors that take a number from outside
(a keystroke, the wire, the CLI) all end at that check, which is what keeps a caller from re-deriving
the range and drifting into the Primary's port.

## Decision 3 — LAN sharing is a publish mapping, and the fact is a container label

`shift+-` on a strategy row opens its exit to the network, exactly as it does on a server row. The
mechanism is the container's publish host: `127.0.0.1:<port>` becomes `0.0.0.0:<port>`. A container's
publish mapping is fixed when it is created, so the operation is a re-point — the container is removed
and started again **on the same port**, which keeps every client already pointing at it working.

The state is the container label `nekotui.zapret.lan` (`1`/`0`), not a host-side field. The container
*is* the state: `exit status` reads the mapping back from the runtime, so a restart preserves it and
the reported fact cannot drift from the mapping. `shift+-` refuses a strategy that is not connected —
a share key does not connect, and starting one would be a second, hidden way to bring a datapath up.

## Decision 4 — the display address is the machine's LAN address, never the wildcard

A LAN-shared listener carries `0.0.0.0:<port>` in its own record, and `0.0.0.0` is a bind address, not
something a user can paste into a client on another machine. So the `m` window shows the machine's real
LAN address at the top, and every LAN-shared row prints `<lan_ip>:<port>` in place of the wildcard; the
address is discovered with the UDP-connect trick (`neko_platform::net::local_ipv4`), and when it cannot
be discovered the loopback endpoint is printed rather than a fabricated one. The `C` column in the
virtual group uses the same flag: `-` connected, `=` shared, blank otherwise.

## Consequences

**Positive.** A zapret strategy's address is uniform with everything else a user configures:
`127.0.0.1:208x`. The separate `12081` range and its "which of the three ranges is this" documentation
go away, and the model's sixteen-channel ceiling is now the *whole* truth rather than half of it. LAN
sharing becomes one flag read by three surfaces (the carrier, the `m` window and the `C` column) with
one source. The `the_three_port_ranges_do_not_overlap` test becomes a statement about two ranges and a
pool, which is what is actually true.

**Negative.** Exits and VPN AUX servers now **compete for the same fifteen slots**. A machine running
twelve VPN AUX channels can start three exits, not fifteen — and the reverse. That is the honest
consequence of one pool, and the failure when the pool is full is `PortBusy` rather than a silently
chosen port; the `m` window's count of live exits is the signal. The allocator's reserved set is also
now something a reader must know about: publishing an exit without it would let a container take a port
the runtime had already promised itself.

**Neutral.** A pinned slot (`shift+<n>`) still names a port, and it is now the same number `shift+<n>`
names for a server row. Moving an exit from one slot to another is still a stop and a start, in that
order, so a strategy never answers on two ports. The deprecated host engine still ignores the pinned
port, because it owns no published port — named as open in ADR-0045 and unchanged here.

## References

* `docs/architecture/zapret-container-router-handbook.md` §5.3 — the LAN-sharing sketch this implements.
* `crates/neko-runtime/src/zapret/exit.rs` — the port table, `LABEL_LAN`, `ExitRecord::share_lan`.
* `crates/neko-runtime/src/zapret/carrier.rs` — `ExitRun::publish_host`, the listing format.
* `crates/neko-runtime/src/ports.rs` — `allocate_reserved`.
* `crates/neko-control/src/zapret.rs` — `exit_slot_port`, `exit_port_reservations`, `exit_share`.
* ADR-0042 (AUX-only, plural), ADR-0045 (superseded decision 3), ADR-0044 (the main path).
