# ADR-0053: The machine's LAN address is an interface question, and the route lookup answers a different one

Status: Accepted
Date: 2026-09-29

Supersedes: the implementation note in **ADR-0047** that names `neko_platform::net::local_ipv4` and
"the UDP-connect trick, no new dependency" as the way the address is found. The *use* ADR-0047 makes of
it — printing `<lan_ip>:<port>` for a LAN-shared exit instead of the `0.0.0.0` wildcard — is unchanged,
and the helper's signature is unchanged. Only the way it answers changed.

## Context

The `m` window prints one line at the top, `This machine on the LAN: <address>`, and substitutes that
address into every row whose listener is LAN-shared, because a listener bound on `0.0.0.0` has no
dialable address of its own. The implementation was the UDP-connect trick: bind a datagram socket,
`connect` it to `8.8.8.8:80` — which sends nothing — and read back the local address the kernel chose.
One syscall, no dependency, and the kernel does the work.

The user reported it naming the wrong address:

> «неверно определено сеть физическая (LAN: 172.19.0.1) — он вычислил доккер/колима сеть а не реальный
> физический к какому обратиться нужно»

`172.19.0.1` was not the container runtime's network. It was the **tunnel's own address**: `utun4`, the
interface the TUN plane's `sing-box` had created with `auto_route`, holding a `/1` split default route
(`1.0.0.0/8`, `2.0.0.0/7`, `4.0.0.0/6`, …) that matches every routable destination. The trick asks
*which interface holds the route to this destination*, and on that machine the answer was the tunnel for
essentially everything.

Measured on the machine in question:

| what was measured | address |
| --- | --- |
| the host, an ordinary request | `95.164.91.98` (the tunnel's exit) |
| the host, bound to the physical `en0` | `178.234.254.192` |
| the UDP-connect trick | `172.19.0.1` (`utun4`) |
| the answer the `m` window needs | `192.168.3.202` (`en0`) |

The address the trick returned is *real* and it is dialable from this machine. It is simply not
reachable from anywhere else on the LAN, which is the only property the window is asking about.

The lesson is not "the trick is broken". It is that the trick answers a different question: it reports
the interface a packet to a *given destination* would leave through, and this product is exactly the
kind of product that makes that interface a tunnel. A machine running the TUN plane is not an edge
case for this helper — it is the machine the helper was written for.

## Decision 1 — the address is chosen from the machine's interfaces

`neko_platform::net::lan_interface()` enumerates the machine's IPv4 addresses and returns the one that
qualifies, with the name of the interface it was found on. `local_ipv4()` is kept as the address half,
so the call sites that only print it are unchanged.

A candidate is **usable** when its address is not unspecified, loopback, link-local, multicast,
broadcast or documentation, and when its interface name is not one of the virtual kinds
([`Decision 2`](#decision-2--the-virtual-kind-of-an-interface-is-decided-by-its-name)). Usable
candidates are ranked by, in order:

1. **the interface the default route leaves through**, when that interface survived the filter;
2. a private address, because a LAN usually is one;
3. the wider prefix, because a `/24` LAN outranks a `/30` point-to-point link;
4. the name, so the answer is stable across calls and machines.

`None` when nothing qualifies, and that is a real answer rather than a failure: a machine whose only
routable address is a tunnel has no LAN address, and the caller prints the loopback endpoint — which is
dialable from this machine — instead of a tunnel address that is dialable from nowhere else.

The route lookup survives in two roles, and neither is "the answer". It is the **hint** in rule 1, and
it is the **fallback** when enumeration itself fails. Rule 1 is what keeps the trick's genuinely useful
property — it names the interface the machine actually leaves through — while removing its ability to
name an interface that cannot answer: when the tunnel holds the default route, its address matches no
usable candidate, the hint is discarded, and the ranking decides.

## Decision 2 — the virtual kind of an interface is decided by its name

A tunnel, a bridge, a container bridge and a virtual machine's network are all *up* and all carry a
routable private address, so no interface flag distinguishes them from `en0`. The operating systems'
naming conventions do, and that is what the filter uses: `utun*`, `tun*`, `tap*`, `wg*`, `ipsec*`,
`ppp*`, `nordlynx*`, `tailscale*`, `zerotier*`; `bridge*`, `vmnet*`, `vnic*`, `vEthernet*`, `vmware*`,
`virtualbox*`, `hyper-v*`, `wsl*`; `docker*`, `podman*`, `cni*`, `br-*`, `virbr*`, `veth*`; and
loopback plus the macOS wireless-side interfaces that hold no dialable address.

The list deliberately holds **no bare `en`, `eth`, `wlan` or `Wi-Fi`**: those are the names the answer
usually has, and a filter that could exclude them would be worse than the bug it fixes. The
consequence is recorded rather than hidden: a machine whose *physical* interface is named from the list
gets `None`, and a test asserts that every name the filter exists for is still filtered.

## Decision 3 — `if-addrs` is a dependency this module is worth

Enumeration is the one thing the standard library does not offer, and the alternatives were worse:

* **three hand-written implementations**, one per platform, two of which would have to shell out
  (`ifconfig` / `ip`) — on a path the `m` window renders every frame, and with `ipconfig`'s output
  localized on Windows;
* **`libc` directly**, which needs `unsafe`, and this workspace sets `unsafe_code = "forbid"`.

`if-addrs` is a safe wrapper over `getifaddrs` and `GetAdaptersAddresses` on exactly the three
platforms this product runs on, dual-licensed MIT / BSD-3-Clause, both of which `deny.toml` allows. It
is the first dependency added for a *question* rather than a capability, which is why the reason is
written down here.

The policy it is used for is a pure function over a list (`choose_lan`), so it is tested without a
machine: the regression that produced this record — a tunnel and a container runtime's bridge beside
`en0` — is a test case, and so is a tunnel on its own.

## Decision 4 — the window prints the interface, not only the address

`This machine on the LAN: 192.168.3.202 (en0)`. An address alone is not auditable: the same address on
a bridge would be a virtual machine's network, and a user who suspects the answer has no way to check
it. The name is what makes the answer checkable against `ifconfig`, which is the only thing that turns
"trust the window" into "verify the window".

## Consequences

**Positive.** The `m` window names an address another device can actually reach, on a machine running
the TUN plane, which is the state this product puts machines in. The choice is a documented ranking
rather than a side effect of the kernel's route table, so it can be argued with and tested. The
interface name makes the answer falsifiable by the user.

**Negative.** One dependency, on the render path of one window. A machine whose physical interface is
named from the virtual list now gets `None` where it previously got an address — a worse answer for a
rarer machine, and the reason the list is conservative and the fallback exists.

**Neutral.** The address is still discovered per render, so a machine that changes networks while the
window is open shows the new address on the next frame. `route_hint` still performs the UDP-connect
syscall each time, which is what makes rule 1 current rather than cached.

## References

* `crates/neko-platform/src/net.rs` — `lan_interface`, `local_ipv4`, `LanInterface`, `choose_lan`,
  `preference_key`, `is_usable`, `is_virtual`, `VIRTUAL_PREFIXES`, `route_hint`.
* `crates/neko-tui/src/modal/mod.rs` — the `This machine on the LAN` line and `dialable`.
* `Cargo.toml` / `crates/neko-platform/Cargo.toml` — the `if-addrs` dependency and its comment.
* ADR-0047 (an exit publishes from the shared AUX pool — the use this keeps), ADR-0048 (the TUN plane's
  `/1` split default route, which is why the route lookup stopped being the answer).
