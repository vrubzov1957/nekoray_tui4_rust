# ADR-0256 — The TUN excludes the endpoint the sidecar actually dials

**Status:** Accepted (iteration 101). Extends `ADR-0120`, which excludes the stored tunnel.
**Date:** 2026-11-26
**Related:** `ADR-0108` (the attempt sweep and `last_ok`), `ADR-0117` (WARP is an ordinary node plus a
live sidecar record), `ADR-0120` (one capture kills the tunnel), `ADR-0251` (a sidecar's own dial),
`crates/neko-control/src/warp.rs`, `crates/neko-control/src/app.rs`,
`crates/neko-runtime/src/singbox/compiler.rs`.

---

## Context

The maintainer reported it as systematic: **enabling the TUN kills internet on the whole machine for
about a minute, then it comes back by itself**, and the traffic graph shows no incoming traffic for
that minute. It happens with the primary TUN (`t`), not only with the AUX sidecar the earlier report
mentioned.

`ADR-0120` established the mechanism: on macOS nothing binds the WARP sidecar's UDP socket to the
physical interface, so with `auto_route` that UDP enters the TUN, the `process_path → direct` rule
re-emits it, and a re-emitted WireGuard session does not survive — **one capture is enough**. The
fix was to put each node's stored `WgWarpSpec.tunnel` into `route_exclude_address`.

The stored tunnel is not what the sidecar necessarily dials. `attempts_for` tries the node's own
address first and then draws from the generator's pool (`ENDPOINT_PREFIXES` × `ENDPOINT_PORTS`); the
attempt that passes the probe is recorded in the actor as `via: wg:<address>:<port>` and promoted as
`last_ok`. A live primary TUN measured during this iteration excluded `162.159.192.3/32`, while the
running sidecar's Xray config and the TUN's own connection list both named `8.34.146.44:1074`:

```
route get 8.34.146.44   → utun6          route get 162.159.192.3 → en0
TUN connections         → udp 172.19.0.1 → 8.34.146.44:1074 chain ['direct'] proc xray
```

So the TUN captured exactly the transport `ADR-0120` says it must not, and the machine paid the
measured price: direct TLS reset, both SOCKS ports refusing.

The minute of outage is the sweep's arithmetic. While the TUN is up, every pool draw is captured and
fails its own probe, so the sweep can only be admitted on an address that is already excluded (the
node's own endpoint, which is a bad draw often enough to be worth retrying). The recovery is the
retry that finally lands there; the tunnel then holds because its endpoint is outside the route.

## Decision

**The endpoint the live sidecar actually dials is added to the TUN's `route_exclude_address`, beside
the stored tunnel.**

1. `LiveSidecar::wireguard_endpoint()` parses the actor's `via` (`wg:<ip>:<port>`). `h2`/`h3` and
   anything else answer `None`: MASQUE dials the account's deterministic endpoint, which
   `ServerSpec::tun_bypass_endpoints()` already contributes.
2. `AppService::load_runtime_specs` remembers the key of every server it bridged to a sidecar, asks
   the WARP actor for those live records **only when `desired.tun_enabled`**, and appends the parsed
   endpoints to the same list the stored tunnels go into. The compiler still sorts and deduplicates.
3. A busy or unavailable actor is a warning, not a failed apply. The stored tunnel stays excluded,
   and the alternative — refusing to start a TUN because a status query lost a race — is worse for
   the user than one apply on the pre-`ADR-0256` list.

The stored tunnel remains in the list on purpose: it is the first attempt of every sweep, so it is
the address the sidecar will dial when the pool is not needed.

## Why not exclude the whole pool

`ENDPOINT_PREFIXES` is 13 `/24`s (about 3 300 addresses). Several of them (`8.6.112.0/24`,
`188.114.96.0/24`…) are ordinary Cloudflare edge ranges used by unrelated websites. Excluding them
from the route would send that traffic **outside** the tunnel, silently undoing the reason the user
turned the TUN on. The pool is a list of places the transport *may* dial, not a list of addresses
that are ours.

## Why the live record and not the plan's dial

`ADR-0120` already answers this: the plan dials `127.0.0.1:<sidecar port>` after the bridge
(`ADR-0117`), and an ordinary node's dial address is the remote server that **must** travel through
the TUN. The only address that belongs outside the route is the far side of the tunnel this process
carries, and for WARP that is the attempt the actor admitted.

## Residual limitation

A sidecar restarted **later in the same apply** (the chain-epoch reconcile is the one path that can do
this) may draw an endpoint that was not in the list read a moment earlier. With the TUN already up,
that attempt fails its probe and the sweep falls through to an excluded address rather than admitting
it, so the failure is a slow start, not a dead tunnel. The next apply re-reads the live record and
excludes the new winner. Closing this fully would mean pinning the endpoint in the node's stored
spec; that is a product decision (about a user's data), not a route fix, and is not taken here.

## Verification

- `neko-control`: `only_a_wireguard_attempt_answers_a_live_endpoint` — `wg:8.34.146.44:1074` parses,
  `h2`/`h3`/a bad address/a bad port/`wg:` without one do not.
- `neko-runtime`: `the_tun_keeps_the_plans_tunnel_endpoints_out_of_its_route` (from `ADR-0120`)
  proves the list becomes `/32`/`/128` routes, sorted and deduplicated, and that a plan without WARP
  renders the same config as before.
- Live diagnosis recorded in `docs/working/nekotui-rs-iteration-101-working.md`: the stored tunnel
  and the live attempt named above, the route table, and the TUN's connection list.
- The full live confirmation (TUN on with a WARP primary, direct TLS and both SOCKS ports working,
  exit IP a WARP address) is a manual step after the packaged build is replaced; the running
  packaged instance was deliberately left untouched while the iteration was written.
