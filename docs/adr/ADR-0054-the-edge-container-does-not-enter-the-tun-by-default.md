# ADR-0054: The edge container's traffic does not enter the TUN by default

Status: Accepted — **Decision 3 superseded by ADR-0055**, the rest stands
Date: 2026-09-29

Superseded by: **ADR-0055**. Decision 3 concluded from a measurement that macOS could not express the
bypass. The measurement was correct; the conclusion was not, because the rule was loaded into a `pf`
anchor that `/etc/pf.conf` never evaluates — `pfctl -a nekotui-test -s rules` prints rules back without
proving anything reads them. The same rule under `com.apple/nekotui-tunbypass` changes the exit's egress,
so macOS is no longer the "cannot express it" case. Decisions 1 and 2 are superseded *in form* by
ADR-0055 (the flag is gone; the compiler's half is unchanged) and Decision 3's intent — a platform that
cannot honour the bypass says so — is kept and generalised into `BypassMechanism`. **Read Decision 3
below as the record of a measurement and a mistaken reading of it, not as a statement about macOS.**

Amends: **ADR-0048**'s Context and one sentence of its Consequences. Its factual premise — *"The host's
TUN route is not on that path"* — is true of the leg ADR-0048 examined and false of the other one; the
decisions built on the coexistence (1, 2 and 4: one key moves one plane, the deleted `tun_plane_held`,
the header's four states) stand unchanged and are not revisited here.

Extends: **ADR-0037** and **ADR-0052** to the datapath itself. Those two keep the interface from
claiming a state it is not in; this one keeps it from claiming a *datapath* that is not there.

## Context

ADR-0048 reasoned from the container placement: a client dials the exit's published loopback port, the
TCP connection terminates inside the container's own network namespace, and `sing-box` opens a *new*
connection there. So the host's TUN route — which is what the raw tier used to contend with — is not on
that path, and a strategy and a tunnel can be used at once.

**The inbound leg is exactly as described.** The outbound leg is not, and it is the one that matters.

The container's own socket leaves through the container runtime's network. On Linux that is a bridge on
the host; on macOS it is a virtual machine whose NAT puts the packet back onto the host's routing
table. Either way the **host** performs a route lookup for it, and a TUN plane with `auto_route` holds a
`/1` split default route that matches everything routable. The traffic enters the tunnel.

Measured on the machine this was written on (macOS, Colima, `utun4` = `172.19.0.1/30`):

| what was measured | egress address |
| --- | --- |
| the host, an ordinary request | `95.164.91.98` — the tunnel's exit |
| the host, bound to the physical `en0` | `178.234.254.192` |
| an HTTPS request through the exit's published SOCKS port (`127.0.0.1:2081`) | `95.164.91.98` |

The third row is the finding: the exit's traffic left through the tunnel. The container's own
`sing-box` is configured with a plain `direct` outbound and the container's `nfqws` is steering normally,
so nothing on the container side explains it. The capture is entirely the host's, through the virtual
machine's NAT hop that ADR-0048 did not count.

**This is worse than one extra hop.** A TUN terminates a TCP connection and opens a new one. `nfqws`
desynchronises the packets of a connection it is *not* the end of — the split `ClientHello` is carried
to the destination by the container's own socket. Once the host's TUN terminates that connection, the
desynchronised packets stop at the tunnel and a clean `ClientHello` leaves from the host's stack
instead. The strategy is running and steering nothing: the DPI never sees the desync, and the request is
carried by the connection. That is the "enabled but nothing happens" state the container track exists to
remove (ADR-0044), and it also makes the connectivity probe's verdicts meaningless while it holds —
`l` measures the exit, and the exit is a tunnel.

## Decision 1 — one flag, in code, default on

`neko_runtime::singbox::bypass::ZAPRET_EDGE_BYPASSES_TUN` is the switch. `true` — the default — means
the edge container's traffic must not enter the TUN capture. `false` allows the loop, which is a
legitimate choice for a machine whose exit is meant to be reached through the tunnel, and is the
behaviour this product had before the question was asked.

It is a **code-level constant rather than a setting**, because it describes an invariant of the
datapath rather than a user preference: a switch in a configuration file invites the reading that the
loop is a supported mode, and a machine in that mode has a running strategy that is steering nothing.

## Decision 2 — the compiler is told what to exclude; it does not go looking

`CompileInput` gains `tun_exclude_interfaces`, resolved by the caller from `bypass` and passed in.
`tun_config` writes `exclude_interface` when the list is non-empty and **omits the key** when it is
empty, which is not a style choice: `sing-box` documents interface rules as Linux-only and rejects a
configuration that uses them elsewhere, so a key written empty would turn a normal value into a
configuration that will not start.

The compiler stays a pure function. It does not enumerate interfaces and does not ask what platform it
is on; the enumeration belongs to `neko_platform::net::container_router_interfaces`, which is also the
module that owns the "which names are a container runtime's" rule, so the two cannot drift apart.

`bypass::edge_bypass_is_expressible()` is `cfg!(target_os = "linux")`, and
`edge_bypass_is_effective()` is the flag **and** that. The two are separate on purpose: one states the
intent, the other states whether the intent is being carried out, and a caller that wants to *report*
the state must not be able to report the intent as the fact.

## Decision 3 — where the platform cannot express it, the product says so

The flag has a real effect on Linux, which is the placement ADR-0041 ships. It has none on macOS or
Windows, and that is a platform fact rather than a gap in the implementation:

* `sing-box`'s interface rules (`include_interface` / `exclude_interface`) are **Linux-only**, and it
  offers **no source-address filter at all**;
* `route_exclude_address` is by **destination**, which cannot name the traffic of a process that dials
  arbitrary addresses;
* a `pf` anchor with `pass out quick route-to (en0 192.168.3.1) from 192.168.64.0/24 to any` was
  installed and verified loaded (`pfctl -a nekotui-test -s rules`), and the exit's egress was measured
  unchanged — consistent with a virtual machine's NAT not being on the host's forwarding path.

So the `m` window labels it instead. When the TUN slot is ready and the bypass is not effective, every
exit row carries `· through TUN` and the block carries one sentence saying what that means. A row that
said nothing would be the interface asserting a strategy's datapath on the strength of a container being
up — the exact claim ADR-0037 and ADR-0052 forbid.

`neko_control` re-exports `edge_bypass_is_effective` for this one purpose: the surface that reports
exits is the `m` window, and it must be able to state the fact without depending on `neko-runtime`.

## Consequences

**Positive.** On Linux, an exit's traffic leaves through the physical interface and the strategy's
desync reaches the network, which is what an exit is for. The rule is stated once, in code, with the
reason; the compiler stays pure and testable; and a platform that cannot honour the flag says so instead
of showing a running strategy over a tunnel path.

**Negative.** On macOS and Windows the default is not achievable, so a user there gets the label rather
than the behaviour. The label is the honest half of the fix, not the whole of it, and it is recorded
here so the asymmetry is not mistaken for an oversight. Two things that would close it are deliberately
not done by this product: `--network host` for the exit container is forbidden by ADR-0041, and a
bridged container runtime is a runtime setting outside this product's control.

**Neutral.** Nothing changes when the TUN plane is off, which is most of the time: the exclusion list is
still computed and still passed, and a TUN that is not running captures nothing either way. ADR-0048's
coexistence is not reversed — the two planes still do not fight, `t` still moves one plane, and the
virtual group still stays in the navigation order. What changed is that the *cost* of running both is
now stated where the user can see it.

## References

* `crates/neko-runtime/src/singbox/bypass.rs` — the flag, `edge_bypass_is_expressible`,
  `edge_bypass_is_effective`, `tun_exclude_interfaces`, and the measurements in its module docs.
* `crates/neko-runtime/src/singbox/compiler.rs` — `CompileInput::tun_exclude_interfaces`, `tun_config`'s
  `exclude_interface` emission, and the test that pins the omitted key.
* `crates/neko-runtime/src/coordinator.rs` — the one place the list is resolved.
* `crates/neko-platform/src/net.rs` — `container_router_interfaces`, `CONTAINER_ROUTER_PREFIXES`.
* `crates/neko-control/src/lib.rs` — the re-export; `crates/neko-tui/src/modal/mod.rs` —
  `zapret_exit_rows`'s `· through TUN` label and the sentence under the block.
* ADR-0041 / ADR-0044 (the container exit is the placement; never `--network host`), ADR-0037 and
  ADR-0052 (do not claim a state or a datapath you are not in), ADR-0048 (the coexistence this amends),
  ADR-0053 (the interface enumeration this reuses).
