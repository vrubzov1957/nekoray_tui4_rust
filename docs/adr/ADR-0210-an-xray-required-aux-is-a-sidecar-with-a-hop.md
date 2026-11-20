# ADR-0210 — An Xray-required AUX is a sidecar with a hop, and chacha goes back to stock sing-box

**Status:** Accepted (iteration 78).
**Date:** 2026-11-21
**Related:** `ADR-0209` (the second sidecar engine and the engine seam), `ADR-0203` (MASQUE rides the
Xray sidecar), `ADR-0117` (a node that needs another engine is reached through a loopback SOCKS
sidecar), `ADR-0127` (chain protocol policy is one table), `ADR-0154` (a WARP tunnel is asked WARP's
own probe), `ADR-0052` (the chain hop is the same SOCKS credential for every member).

---

## Context

Chain mode ran a subset of the catalogue. Whether an AUX could sit behind a Primary was decided by a
table that read two facts — the AUX's protocol and the Primary's — and a third, implicit fact:
the AUX's **backend**. A node whose `required_backend()` is `Xray` was refused with
`ChainBlock::XrayRequired`, because the chain's own hop was a `sing-box` `chain-in` listener and the
plan compiles only stock-sing-box protocols. The live database copy (`tmp/iter78/db.sqlite3`, 1 729
servers) carried 1 157 rows with `runtime_backend = 'xray'`: 1 026 `xhttp` transports, 114 `unsafe`
uTLS fingerprints, 7 `xtls-rprx-vision-udp443`, and 10 Shadowsocks rows that were on Xray only
because of a spelling.

The assumption behind the refusal was that Xray cannot dial through a SOCKS hop. It was checked
rather than inherited, twice:

- a local Xray XHTTP server plus an Xray client with `streamSettings.sockopt.dialerProxy` pointed at
  a stock sing-box `chain-in`: direct **200**, chain **200**;
- the real `tmp/amnezia_for_xray2.json` VLESS/REALITY/Vision outbound plus the same hop: **200**.

So Xray's own chaining mechanism — the one the Primary's WARP rows already use (`ADR-0203`) — works
for exactly the transports chain mode was refusing. The refusal had become a claim about a mechanism
that had since been measured.

The Shadowsocks rows were a separate mistake. Xray aliases `chacha20-poly1305` and
`xchacha20-poly1305` to the same AEAD that stock `sing-box` calls `chacha20-ietf-poly1305` /
`xchacha20-ietf-poly1305`; nothing about them needs Xray. They were on Xray because the classifier
compared the stored string to stock `sing-box`'s list instead of asking the engine's own alias table.

## Decision

**1. The chain table reads two facts, not three.** `chain_support_for(aux_protocol,
primary_protocol)` no longer takes a backend. `ChainBlock::XrayRequired` is kept as a variant
because a stored message may still spell it, but the table **never produces it** — the same
retirement `ChainBlock::Mu` went through in `ADR-0203`. The default stays "allowed": a protocol is
refused only when it is known not to work through a chain (`CD-11`), and a new protocol is not
blocked by a table nobody extended.

**2. An AUX that needs Xray is a sidecar, and the Primary is not.** `sidecar_job_for(spec,
is_primary)` returns `SidecarJob::Xray` only when the spec is **not** the Primary and its
`required_backend()` is `Xray`. A Primary that needs Xray keeps its coordinator-managed
`RunningXray`, unchanged: that path already owns the user-facing SOCKS listener, and rewriting a
working path to prove a point is not a seam. An AUX becomes a loopback SOCKS endpoint the plan dials
— the shape WARP and AWG already have (`ADR-0117`) — and the actor's per-node port, digest,
idempotence, restart and sweep apply without a second implementation.

**3. The renderer is the Primary's renderer plus one outbound.** `xray::sidecar_config` calls the
existing `generate_config(spec, port, hop)`; with a hop it sets
`streamSettings.sockopt.dialerProxy = "chain-hop"` on the node's outbound and appends a `socks`
outbound under that tag pointing at the Primary's `chain-in` with the session credential. There is
no second plan builder, so a Primary and an AUX cannot diverge by accident; the only difference
chain mode asks for is where the server connection is dialled. `semantic_hash` includes the hop
(port and password), so an `epoch` move restarts the sidecar instead of leaving it holding a
connection through a listener that is gone (`CD-09`).

**4. Shadowsocks chacha is stock sing-box again.** `required_backend()` stops returning `Xray` for
`ShadowsocksSpec` methods `chacha20-poly1305` and `xchacha20-poly1305`; the compiler projects the
name to `chacha20-ietf-poly1305` / `xchacha20-ietf-poly1305` at render time via
`sing_box_shadowsocks_method`. The **stored** method does not change, and neither does the canonical
URI: an exported link must still say what the subscription said. The alias is one function with a
test, not a mutation during import.

**5. The tester measures Xray through the chain.** `tester.rs` already built an ephemeral Xray for
Xray specs; it now passes the hop too, so a chain measurement of an AUX is a measurement of the path
the user will actually run, not of a direct connection.

**6. Addendum (post-delivery): the hop's credential is `servers[].users[]`.** The first live run
showed every chained `*x` sidecar dialling `chain-in` and failing in 0–1 ms. The cause was a
hand-written hop in `xray::generate_config` that named the SOCKS credential as
`settings.auth: {user, pass}` — a shape Xray ignores. The hop is now built by
`chain::chain_hop_xray`, the same function the WARP path uses, which emits
`settings.servers[].users[].{user, pass}`. The regression is pinned by
`a_chained_xray_sidecar_names_its_hop_credentials_as_servers_users`; live proof after the fix is a
local XHTTP node measured **direct 157 ms / chained 255 ms with `measured_via_chain=1`**, and a real
WARP Primary's `chain-in` answering `204`. The refusal this bug produced (an unauthenticated hop) was
indistinguishable from "the node is dead"; the sidecar-admission changes in `ADR-0211` make the two
distinguishable.

## Consequences

- **1 026 `xhttp` rows** can be members of a chain instead of being refused; **114 `unsafe` uTLS**
  and **7 vision-udp443** rows likewise. They still require Xray — this ADR changes the chain, not
  the backend.
- **10 Shadowsocks rows** leave Xray for stock `sing-box`, which is the priority the product states:
  stock before fork, and minimum engine surface. Their links and stored specs are unchanged.
- The chain's hop is TCP and the Xray sidecar's data path is TCP, so the UDP caveat recorded in
  `ADR-0209` does not apply here; an Xray node with a UDP-only transport remains bounded by Xray's
  own rules.
- A chain measurement now starts a sidecar as well as the Primary. That is the same lifecycle cost
  WARP already pays, and it is why the sidecar layer was generalized before this change rather than
  after it.
- If a future Xray regression breaks `dialerProxy` — it did once inside the 26.4.x line, and the
  upstream issue was closed as not planned — the fallback is one table row returning a named block,
  not a rewrite. `docs/upstream-pinning.md`'s rule already requires repeating the Xray spikes before
  a pin moves.
- The chain test suite gained cases that assert the retired block is never produced, and the static
  verifier asserts the hop tag and the alias function exist, so a later "cleanup" cannot silently
  restore the refusal or the Xray spelling.

## Alternatives considered

- **Move the Xray-required rows to `sing-box-lx` for chain mode.** Rejected at the time: XHTTP is
  measured to work through Xray's `dialerProxy`, and moving ~1 000 live rows to a downstream fork is
  a behavioural change with no chain benefit. **Superseded for XHTTP by `ADR-0212`**: chain was not
  the only question. Xray 26 refuses VLESS without TLS, and 284 XHTTP rows have no TLS, so the engine
  itself cannot run them; lx can. The migration is scheduled for iteration 79 under a per-row
  compatibility rule, not as a blanket move.
- **Teach the plan's `sing-box` XHTTP.** Not available in the pinned 1.14.4 (checked in the source
  tree); waiting for a future sing-box would leave chain mode refusing the majority of the
  catalogue.
- **Rewrite the Primary Xray path as a sidecar too.** Rejected: it works, it is already inside the
  coordinator, and a rewrite would move the user-facing listener for symmetry alone.
- **Normalise the Shadowsocks method at import.** Rejected: it would change the canonical URI and
  make an export disagree with the subscription. The projection belongs at the renderer, where the
  engine's spelling is the only thing that matters.
