# ADR-0126 — WGx в chain: хоп в сайдкаре через `sockopt.dialerProxy` (CD-04, CD-09, CD-10, CD-24)

**Status:** Accepted (implemented in iteration 46)
**Date:** 2026-10-10
**Numbering:** the chain handbook reserves ADR-0124…0133 for chain decisions; this is the ADR-0126
the handbook names for `CD-04`, `CD-09`, `CD-10` and `CD-24`.
**Introduced by:** the chain implementation handbook §4.4, §4.6, §5.2, §9 and `CD-04`, `CD-09`, `CD-10`,
`CD-24`.

---

## Context

Iteration 45 built the sing-box seam of PR A (ADR-0125): a loopback `chain-in` on the Primary and a
`detour: "chain-hop"` on each AUX's proxy outbound. That topology is correct for sing-box AUX, because
their proxy outbound is TCP and the detour catches it.

A `WGx` (WireGuard-through-Xray) auxiliary is different in one way that the detour does not cover: the
sidecar's own outbound is WireGuard, which is UDP, and the endpoint dial leaves the process through its
own `streamSettings`. A `detour` on the AUX's bridge would route the loopback dial back through the
Primary — which is the very hop the sidecar is trying to reach through its own dial.

Two measured facts constrain the answer:

- `S3` (recorded in `docs/architecture/chain-spike-results-v1.md`) shows that on the pinned
  `Xray 26.3.27` the `streamSettings.sockopt.dialerProxy` field and the `streamSettings.finalmask.udp`
  noise coexist on the same outbound — the `WireGuard` outbound can be pointed at a SOCKS hop **and**
  keep its masking, and the endpoint dial really leaves through the hop (`test
  a_hop_goes_into_the_sidecar_beside_the_finalmask` in `xray_wg.rs`, `test
  no_hop_adds_nothing_to_the_sidecar_config`).
- `ADR-0128` already made the sidecar's identity the SHA-256 digest of its `WarpSecrets`. That digest is
  what restarted a sidecar when its secrets, decoy or endpoint changed. For chain mode the identity must
  also cover the hop, because a changed hop is a changed sidecar config — but only when the hop is
  actually part of the config (CD-04 says the hop is inside the sidecar config, not a detour).

The question is therefore four things at once: **where** the hop lives for WGx, **what** keys the sidecar
restart, **when** it restarts, and **which port** it restarts on.

## Decision

### 1. The hop lives inside the sidecar's own config (CD-04)

With a hop, `xray_wg::render` adds a `chain-hop` SOCKS outbound to the sidecar's own `outbounds` list
and points the `wireguard` outbound at it through `streamSettings.sockopt.dialerProxy: "chain-hop"`. The
existing `finalmask` the decoy produced is kept beside it — the merge is **beside**, not instead of
(`P0.4`). With no hop the config is byte-for-byte what it is without chain mode (`R3`).

This is the WGx analogue of ADR-0125's detour, but the hop is not a detour here: it is part of the
sidecar's own configuration. An AUX whose bridge sees no hop and whose plan entry is a loopback SOCKS
dial to a sidecar this process owns carries **no** `detour` — a detour on that bridge would route the
loopback dial through the Primary. The compiler's exemption is the `CompileInput.sidecar_nodes` set,
filled by control where the bridge is made (iteration 46's compiler change).

### 2. The sidecar key is `(node, epoch, spec_hash)` (CD-24, CD-09)

`spec_digest(secrets, hop)` in `crates/neko-control/src/warp.rs` — not in the runtime's `engine.rs`,
because the actor does not own the specification — hashes the `WarpSecrets` **and** the hop's port,
password and epoch together. The password stays a `SecretString`, so `Debug` redacts it and no `tracing`
call can print it (`R11`).

The hop is `ChainHop { port, password: SecretString, epoch }` in `neko-domain/src/chain.rs`. It is the
session route plus the epoch — `ChainHop::from_route(&route, epoch)`. The port and password come from the
session; the epoch comes from the coordinator. The three together are the triple the handbook names in
§4.6. The port is deliberately **not** in the key (ADR-0128 kept that decision): the port is what the
OS chose and what the AUX plan dials; putting it in the digest would restart every start.

### 3. The epoch moves on every Primary (re)start in chain (CD-09)

The coordinator increments `chain_epoch` once per successful Primary start while the route is present
(`coordinator.rs`, `Command::StartPrimary` arm). An applied epoch is published as
`AppliedChain.epoch`. A restart of the Primary — including the restart that happens when the user
changes the Primary, toggles TUN, or re-applies for any other reason — increments the epoch.

### 4. The restart is reconciled after apply (CD-09, CD-10)

`load_runtime_specs` runs **before** the coordinator applies the plan, and the epoch is decided **during**
that apply (it counts Primary starts). So the sidecar is started at load with the epoch control currently
believes (`current_chain_hop`), and `AppService` reconciles the sidecars **after** a successful apply
whose applied epoch moved (`reconcile_chain_sidecars`). The second call passes the new epoch; the digest
differs; the actor restarts the sidecar on the port it was holding.

On an apply that does **not** move the epoch — adding an AUX, toggling LAN, editing a non-chain setting —
the second call passes the same epoch and the actor reuses the live process (`up_spec` idempotence). The
hash is what makes \"restart exactly when the handbook says\" fall out of ordinary `up_spec` rather than a
second restart route.

### 5. The previous port is tried first (CD-10)

`up_spec` reads the held port before restarting. The sidecar is stopped before the new one binds, so the
port it held is normally free; `is_free` checks it and the AUX plan dials the same port it dialled before.
Only when the held port is taken does the sidecar take a fresh ephemeral one. In the normal path this
never happens, because the sidecar is stopped before it restarts; the rare path is recorded as a
limitation, not half-built.

### 6. The diagnostic names the cause (handbook §9)

A restart is logged once, at `info`, on the `chain` target:

```
chain.sidecar_restarted node=<id> epoch=<n> port=<n> port_changed=<bool> reason=<epoch|spec_hash>
```

- `reason = "epoch"` when the chain epoch moved and the spec did not.
- `reason = "spec_hash"` when the spec changed at the same epoch (a changed secret/decoy/endpoint).
- `port_changed` is true only on the rare path where the held port could not be reclaimed (`CD-10`'s
  tail).

A first start (`held` is `None`) is **not** reported as a sidecar restart — a sidecar that was started,
not moved, is ordinary WARP startup and is logged by the existing `the WARP sidecar is up` line.

### 7. The hop is attached only when a chain is applied *and* a Primary is in the plan

`chain_hop_for` builds the hop from `desired.chain` and the current applied epoch. An AUX is compiled
with the hop only when the chain is applied (`CD-04`, the compiler's gate). A sidecar is started with the
hop only under the same condition, so `S-A` (intent on, no Primary) starts no chained sidecar, and
`chain = off` starts a sidecar identical to before (`R3`).

## Consequences

- A WGx auxiliary in a chain dials the WireGuard endpoint **through** the Primary's `chain-in`. The
  endpoint leaves the sidecar through `dialerProxy`, not through a detour, so the UDP path is caught.
- A Primary restart restarts every WGx sidecar the chain owns, because the epoch changed and the digest
  changed. The restart is one `stop` + one `up_spec` per sidecar; the port is preserved in the normal
  case. This is seconds, and it is the cost of not leaving a UDP flow through a listener that is gone.
- A changed chain-in password or epoch restarts the sidecar; a changed decoy/endpoint/secret also restarts
  it; the log says which. This is the same restart the ordinary WARP path already did (ADR-0128), now
  extended to the hop.
- An AUX whose plan entry is a bridge to a sidecar this process owns does not get a `detour`. That AUX
  is compiled with the hop only, and the hop is the sidecar's. The exemption is by node id, listed in
  `CompileInput.sidecar_nodes`.
- The hop is **not** a `ChainSession`. It lives in the domain, but `DesiredRuntime.chain` still holds the
  session; the hop is built from the session and the epoch where the control layer starts the sidecar.
  `ChainHop` does **not** go into `DesiredRuntime.chain`, `AppliedRuntime.chain`, or
  `RuntimeSnapshot.chain` — CD-09 does the restart through the post-apply reconcile, and the port is
  preserved by the actor, not by the snapshot (CD-10).

## Alternatives rejected

- **A `detour: "chain-hop"` on the WGx AUX's bridge.** The bridge's outbound is a loopback SOCKS dial to
  a sidecar this process owns. Chaining that dial would send it through the Primary and back. The sidecar
  owns the hop, so the hop goes in the sidecar's own config.
- **A separate process joining the sidecar and the Primary.** A new process type, which `R10` forbids, and
  a lifetime to manage for behaviour the `dialerProxy` field already gives.
- **Put the hop in the AUX plan as a field, like `chain-in` is in the Primary plan.** The hop is the
  sidecar's configuration, not the plan's. The plan carries the bridge endpoint (the sidecar's SOCKS
  port); the sidecar carries the hop. Two different things.
- **Key the sidecar only on the secrets, and restart on every apply.** Would restart every sidecar on
  every apply, including applies that only added an AUX. The epoch in the digest is what makes the restart
  precise.
- **Include the port in the digest.** Would restart every sidecar on every start, which is what
  `ADR-0128` removed. The port is preserved by the actor instead.
- **Persist the hop in the snapshot and restart from it.** The hop is derivable from the session and the
  applied epoch; persisting it is a second place to say the same thing, and the session's password would
  have to travel somewhere it does not today.

## Verification

- `crates/neko-runtime/src/warp/xray_wg.rs`: `test a_hop_goes_into_the_sidecar_beside_the_finalmask`
  (the hop and the finalmask coexist, the hop is the second outbound, the rule still points at `warp`);
  `test no_hop_adds_nothing_to_the_sidecar_config` (off is byte-identical).
- `crates/neko-domain/src/chain.rs`: `test
  a_chain_hop_carries_the_route_and_the_epoch_without_printing_the_secret`.
- `crates/neko-control/src/warp.rs`: `test the_spec_digest_follows_the_chain_hop` — same hop, same
  digest; different hop (port/password/epoch), different digest; no hop, different digest.
- `crates/neko-runtime/tests/chain_golden.rs`: `chain_on_skips_an_aux_that_is_a_sidecar_bridge` — the
  bridge AUX carries no `detour` and no stripped `domain_resolver`, and ordinary AUX entries still get
  both; `chain_on_adds_only_the_entry_and_the_first_rule_to_the_primary` — the Primary gets `chain-in`
  and the first rule and nothing else.
- `docs/architecture/chain-spike-results-v1.md`: `S3` — `finalmask` beside `dialerProxy` on the pinned
  Xray, and the endpoint dial leaves through the hop.
- `crates/neko-runtime/tests/chain_live.rs`: `s3_xray_accepts_the_finalmask_beside_the_dialer_proxy` —
  the pinned Xray starts the merged config and the WireGuard endpoint dial really leaves through the hop
  (ignored at test time, run by `just chain-spikes`).

## Related records

- `ADR-0125` — the topology: loopback entry on the Primary, detour on each AUX. This record extends it
  for the WGx sidecar, where the hop is inside the sidecar config instead of a detour.
- `ADR-0124` — intent and fact, session not persisted. The hop is built from the session and the epoch.
- `ADR-0128` — the sidecar key includes the spec. This record extends the digest with the hop.
- `ADR-0130` — fail-closed refusal (`ChainRequiresPrimary`). A WGx auxiliary without an applied chain is
  refused, not run directly.
- `ADR-0134` — the applied sidecars are supervised by the application. This record is one of the things
  the supervisor reconciles: a dead WGx sidecar is restarted on the next tick through the same
  `ensure_sidecar_for` path, which now carries the hop.
- `CD-04`, `CD-09`, `CD-10`, `CD-24` — the handbook decisions this record implements.
