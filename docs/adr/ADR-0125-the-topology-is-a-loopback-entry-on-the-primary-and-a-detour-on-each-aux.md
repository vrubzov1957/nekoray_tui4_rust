# ADR-0125 — the topology is a loopback entry on the Primary and a detour on each AUX

**Status:** Accepted (implemented in iteration 45)
**Date:** 2026-10-10
**Numbering:** the chain handbook reserves ADR-0124…0133 for chain decisions; this is the ADR-0125
the handbook names for `CD-03` and `CD-06`.
**Introduced by:** the chain implementation handbook §4.4, §4.6 and `CD-03`, `CD-05`, `CD-06`.

---

## Context

A chain is two hops: the traffic reaches the AUX, and the AUX reaches the destination through the
Primary. The question is where the first hop lives. The two candidates are:

1. a process that proxies between the AUX and the Primary, joining them into one path; or
2. each AUX dialling the Primary directly through a loopback entry the Primary already serves.

The second is what the handbook chose. It also fixes where the entry lives: always in the **sing-box
Primary**, even when the Primary's own outbound is the Xray backend. The handbook's §19.1 records why
that is not a special case: an Xray Primary is itself a sing-box process talking to a loopback Xray
sidecar (`primary_xray`, via `synthetic_socks_spec`), so `chain-in` has one home.

## Decision

1. **Each AUX stays a separate process.** Its proxy outbound gets `detour: "chain-hop"`; `chain-hop`
   is a SOCKS5 outbound on `127.0.0.1:<chain-in port>` with the session credentials (`CD-03`). An
   AUX changing membership does not restart the Primary, and the Primary changing does not rebuild
   the AUX config (the AUX config carries no `epoch`).
2. **`chain-in` is a SOCKS inbound on the Primary, on loopback only**, with `users` naming the
   session credentials (`CD-05`, `R6`). It is never bound to a LAN address, even when the Primary
   shares the LAN.
3. **The route rule stands first.** `{"inbound": ["chain-in"], "outbound": "proxy"}` is prepended to
   `route.rules`, before the TUN bridge rule and every user split rule (`CD-06`). A split rule cannot
   re-route a chained AUX request away from the Primary's own proxy.
4. **The AUX's proxy loses its `domain_resolver` key** and keeps everything else (`CD-08`, `ADR-0131`).
5. **With no chain route the compiler emits nothing new.** `CompileInput.chain: Option<ChainRoute>`
   is `None` in ordinary mode, and `chain-in`, the rule and the `detour` exist only when it is
   `Some` (`R3`).

## Consequences

- One extra loopback hop and no extra process: the AUX and the Primary are the two processes the
  product already runs. The cost is that the AUX's config depends on the Primary's `chain-in` port,
  which is why the port is fixed for the life of the intent (`ADR-0124`).
- The Primary must be alive for any AUX to work. That is the mode, not a defect; the refusal is
  `ChainRequiresPrimary` (`ADR-0130`).
- Because the entry lives in sing-box, an Xray Primary needs no separate code path, and the same
  `chain-in` serves both a sing-box AUX and (in a later iteration) an Xray AUX.
- The compiler is where the topology is stated, and `tests/chain_golden.rs` proves the off case is
  byte-identical and the on case adds only the entry, the first rule and the hop.

## Alternatives rejected

- **A bridge process joining AUX and Primary.** A new process type, which `R10` forbids, and a
  lifetime to manage for no behaviour the loopback entry does not already give.
- **Put `chain-in` in the Primary's Xray sidecar when the Primary is Xray-backed.** Two code paths
  for one entry, and the sing-box Primary is the process the traffic already passes through anyway
  (§19.1).
- **`proxySettings` on the AUX's outbound (Xray's older spelling).** Removed from Xray and refused
  with `PrintRemovedFeatureError` on the pin; the sing-box path uses `detour`.
- **Let a user split rule override the chain rule.** The rule order exists so that a chained request
  cannot be sent somewhere other than the Primary's proxy; a user rule that redirected it would be a
  direct-egress leak wearing a routing rule's clothes.
