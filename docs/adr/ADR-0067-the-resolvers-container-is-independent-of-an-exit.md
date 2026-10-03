# ADR-0067: The resolver's container is independent of an exit

Status: Accepted
Date: 2026-10-03

Relates to: **ADR-0041** (a zapret subsystem is a container whose netns is the scope), **ADR-0059** (the
AUX pool is one pool, one owner, and the occupants displace each other), **ADR-0066** (the resolver is an
encrypted intermediary and a bonus subsystem). This ADR is the mechanical half of ADR-0066: it says where
the resolver runs, and why sharing a container with an exit was rejected.

## Context

The obvious way to run a resolver inside this product is to put it in a container exit. The exit already
exists, the container carrier already starts it, the TUN bypass already keeps its egress out of the
capture, and the mounts and labels are already built. A resolver is a process with a config file; an exit
is a container with a config file. On a drawing, they are the same box.

They are not the same thing, and the difference is a lifecycle.

An exit's life is bound to two things that have nothing to do with resolving names. It is bound to a
**strategy** — it is started for one, re-pointed at another, and stopped when the user stops steering —
and it is bound to the **AUX pool** (ADR-0059), where its published port is one slot among fifteen that
other subsystems also want. Both of those are user actions about the raw tier.

A resolver's life is bound to neither. It must be up when a name is looked up, which is before any
strategy is chosen and after every strategy is stopped, and its port is not a channel among channels but
a protocol port that the machine's whole resolver configuration points at.

The concrete failures of the shared container are all of one shape — the resolver dies for a reason that
has nothing to do with it:

* The user stops steering, the exit is torn down, and every name on the machine stops resolving because
  the thing on `127.0.0.1:53` went away with the strategy.
* The user switches strategy, the exit is re-pointed, and the resolver is restarted inside a container
  whose mount set and command line are being rewritten around it.
* The AUX pool allocates the resolver a slot, and the eviction rule of ADR-0059 — a pinned slot displaces
  either occupant — becomes a rule about DNS. A user pinning an exit to "the resolver's" port would be
  removing name resolution.
* And the reverse: the resolver's fixed, protocol-defined port would become a pool slot, so a subsystem
  that is infrastructure would be competing for a resource with the subsystems that carry traffic.

There is a fifth, quieter one. An exit's egress must bypass the TUN *and* must be desynchronised by
`nfqws`; a resolver's egress must bypass the TUN and must **not** be desynchronised, because a
desynchronised DNS query is a broken query. A container that is the scope for both would need a rule that
distinguishes them inside its own netns, which is a second firewall in a place that already has one.

## Decision

**The resolver runs in its own container, with its own lifecycle, its own fixed name, and its own port.**
`nekotui-dns` is a fixed name rather than one derived from a port, because unlike an exit there is exactly
one resolver — it is not a channel among channels, and a second one would be a second system resolver.

**It owns no AUX slot and no SOCKS channel.** The port it publishes is a fixed protocol port, so it can
never evict an exit and can never be evicted by one. The AUX pool's arithmetic does not change: this
subsystem adds no occupant.

**It reaches for nothing in `zapret` except the generic container primitives, and those were added rather
than changed.** `zapret::carrier`'s `ContainerRun`, `PortPublish`, `Mount` and `RestartPolicy` were built
for the resolver and are now shared; `ExitRun::run` — the exit's own spec — is untouched. The point is not
tidiness: it is that a resolver change cannot alter an exit's behaviour, because there is no path from one
to the other.

**Two of the resolver's container choices are deliberately the opposite of an exit's**, and both follow
from the difference in lifecycle:

* **`--restart unless-stopped`, where an exit gets `--restart no`.** A dead exit means one channel stopped
  steering, and hiding that is the failure ADR-0037 exists to prevent. A dead resolver means every name on
  the machine stops resolving, and the user's next action is not a decision but a complaint. Visibility,
  which is what `--restart no` buys an exit, comes to the resolver from the guard and the event stream
  instead.
* **No capability at all** — no `NET_ADMIN`, no `NET_RAW`. A resolver binds a socket and speaks DNS; it
  filters no packets. `ContainerRun` grants only what a spec names, so naming nothing is how that stays
  true, and a test pins it.

**The image's own `CMD` is relied on rather than re-spelled.** The container runs
`adguard/adguardhome@sha256:…`'s declared command line, which is already
`--no-check-update -c <config> -w <work>`. Re-spelling it in the spec would add a second copy of a fact
the digest pin already fixes, and the copy is the one that goes stale.

## Consequences

**Positive.** The resolver is up whenever the machine is, independent of which strategy is running, and
the AUX pool's rules stay rules about exits. The failure mode "stopping a strategy broke DNS" cannot occur
by construction rather than by a check.

**Positive.** The exit's resolver independence is preserved and now pinned in the other direction too: an
exit's own `sing-box` resolver is an **address**, not a name, so it never asks the system resolver — and
therefore never asks this one. `an_exits_resolver_is_an_address_so_it_never_needs_the_system_resolver`
holds that, and it is the property that keeps the DNS subsystem switchable while an exit is running.

**Neutral, and it is a cost.** Two containers where a drawing suggested one, so a machine that wants both
runs both. The resolver is small — it binds a socket and answers — and the alternative costs a subsystem
its independence, so the trade is not close.

**Neutral.** The exit's TUN bypass and the resolver's are now two applications of one rule rather than one
application of two rules. See ADR-0069.

## References

* `crates/neko-runtime/src/dns/mod.rs` — the three properties of the decision, stated where the code is.
* `crates/neko-runtime/src/dns/spec.rs` — `CONTAINER_NAME`, `LABEL_MARK`, the loopback-only publication,
  the restart policy, the absent capabilities and the untouched command line; and the tests
  `the_resolver_publishes_every_port_on_loopback`,
  `the_container_grants_no_capability_and_inherits_no_resolver`.
* `crates/neko-runtime/src/zapret/carrier.rs` — the generic primitives, added for this and shared.
* `crates/neko-runtime/src/zapret/exit.rs` —
  `an_exits_resolver_is_an_address_so_it_never_needs_the_system_resolver`.
* `crates/neko-runtime/src/dns/engine.rs` — the lifecycle, and the only part that touches a runtime.
* ADR-0041, ADR-0059, ADR-0066.
