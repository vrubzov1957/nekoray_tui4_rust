# ADR-0164 — a SOCKS5 client of a WARP-bridged node resolves the destination name **through the tunnel**

**Status:** Accepted (iteration 62).
**Date:** 2026-10-24
**Related:** `ADR-0117` (a WARP node is a SOCKS dial to its own sidecar), `ADR-0131` (a chained AUX
resolves no name of its own), `ADR-0126` (the WGx hop lives inside the sidecar config),
`ADR-0132` (the TUN bridge port is a function of the base), `ADR-0143` (an engine child does not
inherit the ambient proxy).

---

## Context

**The report.** On Windows, YouTube did not open through the product's SOCKS5 ports — neither
through the WARP group (WireGuard with the Xray backend, `127.0.0.1:2080`) nor through a zapret exit.
TUN mode worked, `2ip.ru` worked, macOS was unaffected.

**What the machine said** (measurements in `docs/working/nekotui-rs-iteration-62-working.md` §3):

| Probe | Result |
| --- | --- |
| `curl -x socks5://…:2080 --resolve www.youtube.com:443:<real ip>` | **200** — the tunnel reaches YouTube |
| `curl -x socks5h://…:2080 https://www.youtube.com/` | TLS failure in ~15 ms |
| `nslookup www.youtube.com` (and `Resolve-DnsName`) | **NXDOMAIN**; `i.ytimg.com`, `2ip.ru` resolve |
| the sidecar's log | `accepted tcp:www.youtube.com:443 [warp-in -> warp]` |
| the same request for `nonexistent-xyz123.example` | identical reset |

One sentence explains all of it. The browser hands sing-box the **name**; sing-box hands the name to
its SOCKS outbound, which is the WARP sidecar; the sidecar's `wireguard` outbound calls
`h.dns.LookupIP(...)` (`proxy/wireguard/client.go` on the pinned `26.3.27`) — the **core DNS client**,
which is `localdns.New()`'s system resolver whenever the config declares no `dns` block
(`core/xray.go`). So the name is resolved **outside** the tunnel, by the resolver the network poisons,
and a poisoned name fails exactly as \"this site does not exist\".

TUN never showed it: `hijack-dns` plus the `remote` DoH server resolve the name *for* the application,
so the TUN path hands the sidecar an address and the sidecar never resolves anything.

## Decision

**1. The bridge's name is resolved by sing-box, before the bridge is dialled.**

When a node's plan entry is a **bridge to a sidecar this process owns** (`sidecar_nodes`,
`ADR-0117`), the generated config carries, first among the route rules:

```json
{"inbound":["socks-in"],"action":"resolve","server":"remote","strategy":"prefer_ipv4"}
```

`remote` is the DoH server `compile_dns` already emits (`https://1.1.1.1/dns-query`, `detour:
proxy`), so the query rides the tunnel it is resolving for. Its address is a literal `1.1.1.1`, so the
lookup cannot recurse into the dial that needs it.

**2. An AUX that is a bridge does the same, with its own resolver.**

`compile_aux` emits one DoH server per sidecar AUX (`aux-remote-N`, `detour: aux-proxy-N`) and one
`resolve` rule scoped to that AUX's inbound. An ordinary AUX keeps the two-server, one-rule document it
has always had — `final` stays `local` and no name is resolved (`ADR-0131`).

**3. Nothing else resolves.**

A VLESS/Vmess/Trojan/… node still receives the **domain**, so the far end resolves it. Resolving it
here would leak the name, break geo-routing on the node and put a DNS answer between the user and the
exit: the same class of defect in the other direction.

## Why not a `dns` block in the sidecar

Xray can resolve a name for its `wireguard` outbound (`dns.servers`), and that was the obvious
one-line fix. It is refused because **the query would leave the tunnel**: Xray's DNS transports dial
through `internet.DialSystem` (`app/dns/nameserver_doh.go`), and the pinned build has no per-server
dialer hook. A WARP user would get their names resolved by the very network the tunnel exists to
escape — a DNS leak, and a hard failure on a network that blocks the resolver. Measured: 1.1.1.1:853
is reachable here, which is why the leak would *look* fine on this machine and be wrong everywhere
else.

## Why `resolve` may stand first

`resolve` is a **non-terminating** action: it rewrites the dialled address and leaves the domain in the
metadata, so a user's `domain` rule after it still matches by name. Measured on the pinned sing-box
1.14.3 — `router: resolved […]` followed by `match[1] domain=2ip.ru => reject`. Standing first is what
makes it apply to a request a user rule would otherwise route without a resolution.

## Consequences

* A name that the network poisons now resolves over the tunnel: measured `www.youtube.com` → 200
  through the product's own plan config, `i.ytimg.com` → 204, `2ip.ru` → 404 (unchanged).
* A bridge now depends on the DoH server it names. That is the resolver TUN already used, so it is not
  a new dependency — but a tunnel that cannot reach `1.1.1.1:443` cannot resolve a name either. A
  failure to resolve is a failed connection, not a fallback to the local resolver: a silent fallback
  would restore the poisoning this decision removes.
* A user `domain` rule keeps working (non-terminating action); an `ip_cidr` rule now sees the resolved
  address for a bridge, which is the only address that connection will dial.
* The measurement harness (`compile_test_config`) is unchanged: its probe hosts resolve locally, so a
  node's measurement never showed this defect and still does not depend on it.
