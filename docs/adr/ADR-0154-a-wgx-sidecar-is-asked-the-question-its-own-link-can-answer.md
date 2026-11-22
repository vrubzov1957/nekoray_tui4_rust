# ADR-0154 — a `WGx` sidecar is asked the question **its own link** can answer, and that question is decided once

**Status:** Accepted (iteration 56). **Amended by `ADR-0224`:** a registered device pinned to one
endpoint is observed for its colo without changing this ADR's generic liveness question.
**Date:** 2026-10-21
**Related:** `ADR-0151` (the applied plan's own upstream), `ADR-0144` (a live sidecar is asked whether
it is still a tunnel), `ADR-0134`, `ADR-0117`/`ADR-0113` (a WARP node is an ordinary row; only
acquiring a profile is subsystem-specific), `ADR-0118` (a sidecar port is chosen by the OS per node).

---

## Context

WARP was originally modelled as a subsystem with state of its own; it is now an ordinary, hideable
group whose `a` row acquires a Cloudflare profile (`ADR-0117`, `ADR-0113`). The runtime still
distinguishes two node kinds, and the distinction is real:

* `Mu` — Cloudflare WARP over MASQUE, through the `usque` sidecar;
* `WGx` — WireGuard through the `xray` sidecar.

`ADR-0144` gave both the same liveness question: an HTTPS request through the sidecar's own SOCKS
port whose answer must say `warp=on|plus`. That question is correct for MASQUE and **wrong for a
plain WireGuard link**, which is a WireGuard *server* rather than a Cloudflare WARP *device*: it has
no `cdn-cgi/trace` claim to make, and it will never answer `warp=on`.

The consequence is not a missed recovery — it is a permanent one:

> asking a working `WGx` tunnel for `warp=on` condemns it, restarts it, and asks again. Forever.

This is the node kind the iteration's report names («в тесте на wgx — wireguard через xray»), so the
`ADR-0151` supervisor would have inherited the defect the moment it began probing sidecars.

## Decision

**The liveness question is a property of the sidecar, decided once from the secrets and stored on the
`Live` record; the supervisor asks the stored question.**

```rust
// WarpSecrets::requires_warp_probe
Self::Masque(_) => true,
Self::WireGuard(material) => material.account.endpoint_ports.len() != 1,
```

* **MASQUE** always gets the WARP question.
* **WireGuard** gets the WARP question only when its port list is *not* exactly one — that is, when
  it is a WARP registration whose pool is swept (empty for an imported `.conf`, or the registered
  multi-port list).
* **A plain `wireguard://` link** carries exactly one endpoint port, and gets the generic question
  ([`neko_runtime::upstream`], the same one `ADR-0151` asks an ordinary Primary): *does an HTTPS
  request through this port reach a real endpoint?*

### Why decided once, and stored

The verdict that **admits** a variant at start (`up_inner`) and the question that **judges** that
same sidecar later (`probe_live_sidecars`) have to be the same question. Asking `secrets` twice is
how they could come to disagree — a sidecar admitted by the generic question and then condemned by
the WARP one, which is the loop above. `Live.requires_warp_probe` is written at the moment the
sidecar is admitted and read by the supervisor, so there is one answer per sidecar by construction.

Storing it also keeps the question off the supervisor's hot path: the actor answers it from the
record it already holds, with no re-derivation.

### The same shape in the interface

A `WGx` node's `l` (latency) is **not** a WARP sweep. It goes `ensure_sidecar_for` → `warp_socks_port`
→ `synthetic_socks_spec` → the ordinary sing-box latency measurement, the same `test_server` a VLESS
row uses. The variant sweep that used to walk a profile's transports was a second, WARP-only notion of
"is it reachable"; it was removed with `ADR-0113`, and nothing reintroduces it here. The maintainer's
instruction is explicit — «не нужны сложные warp-тестеры» — and this ADR keeps the number of
"reachable" notions at one.

### The endpoint port is a pin, not a pool

A plain `wireguard://` link carries exactly its one endpoint port (`endpoint_ports: vec![port]`),
which the runtime's attempt table reads as a **pin** rather than as a pool to sweep. Sweeping a
one-entry pool would produce attempts that differ only in a number the link already fixed, and the
port list's emptiness is what means "sweep the registered pool" — so the two cases must stay
distinguishable in the stored field.

## Consequences

**Positive.** A `WGx` sidecar is no longer restarted forever by a question it cannot answer, and the
`ADR-0151` supervisor can now probe WARP rows without inheriting that loop. The generic question still
detects a dead `WGx` tunnel: when the WireGuard server is unreachable, an HTTPS request through the
sidecar's SOCKS port fails at the transport layer exactly as it does for any other node.

**Cost, and it is a real one.** A `WGx` sidecar no longer proves it is *WARP* — it proves only that
traffic passes. That is the honest ceiling: a WireGuard server cannot answer for Cloudflare, and a
stricter question is not available. What is lost is the ability to notice "the tunnel works but is no
longer a WARP egress"; no such node is reachable through this product's `WGx` kind, which is a
WireGuard link to a server the user named.

**Known and deliberately not fixed.** The WARP code's structure still carries traces of the older
model in which the WARP group was a subsystem — this ADR records the behaviour, not a restructure.
The restructure is out of scope for this iteration and is not required for the reported fault.

**Accepted limit.** The discriminator is the **length** of the port list. A hypothetical WARP
registration that advertised exactly one port would be read as a plain WireGuard link and asked the
generic question. The registered pool is empty or multi-port in every profile in the corpus; the
field's own semantics ("empty means sweep") is what makes a length test the only available one
without adding a flag that would then have to be kept in step with the renderer.

**Amended by `ADR-0224` (iteration 84).** The hypothetical case is real: a registered device pinned
to one endpoint was found in the live database. It is answered **without changing this
discriminator**: the account identity now enables a separate colo observation (the trace runs beside
the generic probe and only its `colo` is used), while the generic liveness question stays exactly as
this ADR decided. Asking that tunnel `warp=on` would still be the restart loop the port-length rule
avoids.
