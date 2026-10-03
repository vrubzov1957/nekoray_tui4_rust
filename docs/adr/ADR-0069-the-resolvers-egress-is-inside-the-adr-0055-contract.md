# ADR-0069: The resolver's egress is inside the ADR-0055 contract

Status: Accepted
Date: 2026-10-03

Relates to: **ADR-0055** (the container router bypasses the TUN by one contract and three mechanisms),
**ADR-0054** (the edge container does not enter the TUN by default), **ADR-0066** (the resolver is an
encrypted intermediary), **ADR-0067** (the resolver's container is independent of an exit). This ADR adds
the **second** container to a contract written for one, and answers the question the decision document left
open rather than assuming the answer.

## Context

Pointing the machine's resolver at the resolver container creates a cycle that is worth writing out,
because it is not obvious and every part of it is load-bearing:

> A name is needed to reach the proxy server → the resolver container is what answers it → the resolver's
> own upstream queries leave the container and arrive on the host's routing table → the TUN holds a `/1`
> split default route that matches them → the TUN terminates them → and the TUN is the thing that needed
> the proxy server.

ADR-0054 established the same loop for a **container exit** and measured it: the exit's egress left through
the tunnel rather than through the physical interface, which meant its `nfqws` desynchronisation stopped at
the tunnel and the strategy was steering nothing. ADR-0055 answered that with one contract and three
mechanisms — a declarative `exclude_interface` in the TUN's own configuration on Linux, an imperative
`pf` rule under an anchor inside `com.apple` on macOS, and nothing this product installs on Windows, where
the interface says so rather than showing a running exit that steers nothing.

The decision document recorded the resolver's case as an open question:

> *Not verified by me:* how exactly ADR-0055 expresses the bypass on Linux/Windows for the second
> container — the implementer should first read `tun_bypass.rs` and `BypassMechanism`.

So the answer was not to be assumed in either direction: it had to be read out of the code.

## Decision

**1. The resolver's egress is inside the contract.** It must not be captured by the TUN, for the same
reason an exit's must not be — and for one more: a captured query is a query the tunnel answers from the
host's stack, so the "encrypted intermediary" of ADR-0066 would be resolving nothing while reading as on.

**2. No new mechanism was added, and none is needed, because the rule is per bridge and not per
container.** `neko_platform::net::container_router_networks` enumerates the host's **interfaces** by name
prefix (`docker`, `br-`, `podman`, `cni`, `virbr`, `veth`, `lxcbr`, `bridge`, `vmnet`) and reports the ones
that hold an address; `tun_bypass::rule_set` turns each of those into one `route-to` rule. Nothing in that
path names a container, a label or an image, so both containers — which arrive on the host through the same
bridge or the same virtual machine's NAT — are covered by the same rule the exit already needed.

**3. A per-container mechanism is therefore refused, not merely unnecessary.** Filtering the enumeration by
container name or by the `nekotui.dns`/`nekotui.zapret.exit` labels would be a second answer to "which
interfaces are a container runtime's", and it would be a worse one: a resolver started by a future release
under a different name, or an exit started by hand, would silently lose its bypass and read as working. The
existing enumeration answers a question about the machine, and a question about the machine is the one that
stays true as the containers change.

**4. The cost is recorded, because it is real.** With the TUN up and the machine's resolver pointing at the
resolver container, the resolver's upstream queries leave by the **physical** interface and not through the
tunnel. The provider therefore sees encrypted flows to the resolver's addresses — it knows that name
resolution is happening and to whom — while the names themselves are inside TLS or HTTPS and are not the
provider's to read. This is the price of the resolver working in any VPN/TUN state, which is the property
the subsystem was asked for; the tunnel tier that would carry the queries is Phase 2 in the decision
document and is explicitly not part of this iteration.

## Consequences

**Positive.** The resolver works whether the TUN is up or down, and whether Zapret is steering or not. That
is what makes it a third independent lever rather than a fourth mode of the other two.

**Positive.** The contract gained a second occupant without gaining a mechanism: the same rule file, the
same anchor, the same lifetime, the same "is it in force" answer. There is no second thing to install, to
clear, or to get out of step with the TUN's lifetime.

**Negative, and accepted.** The queries are visible to the provider as flows, and the machine's physical
interface is the one they leave by. A user who wants name resolution inside the tunnel is asking for the
Phase 2 tier, which the decision document defers until measurements justify it.

**Not verified on this machine.** The acceptance test the decision document specifies — TUN up, caches
flushed, the proxy server's name and `www.youtube.com` resolving, and ten TUN toggles without losing
resolution — needs a container runtime and a TUN plane, and neither is available where this was written.
What is verified is the **shape** of the rule set (the enumeration is per interface, and both containers
reach the host on one), which is what decision 2 and 3 turn on; the end-to-end measurement is listed as
outstanding in the iteration report rather than claimed here.

## References

* `crates/neko-platform/src/tun_bypass.rs` — `BypassMechanism`, `RouteToRule`, `rule_set`,
  `rule_document`, and the mechanism table.
* `crates/neko-platform/src/net.rs` — `CONTAINER_ROUTER_PREFIXES`, `is_container_router`,
  `container_router_interfaces`, `container_router_networks`.
* `crates/neko-runtime/src/singbox/bypass.rs` — the runtime half: `tun_exclude_interfaces`,
  `packet_filter_document`, `is_in_force`, and the measurement that produced ADR-0055.
* `crates/neko-runtime/src/coordinator.rs` — `sync_container_bypass`, reconciled from the TUN apply and the
  health tick.
* `docs/architecture/dns-subsystem-decision-v1.md` — §D6, including the open question this ADR answers and
  the acceptance criteria it leaves outstanding.
* ADR-0054, ADR-0055, ADR-0066, ADR-0067.
