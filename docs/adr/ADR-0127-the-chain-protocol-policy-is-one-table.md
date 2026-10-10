# ADR-0127 — the chain protocol policy is one table, and the default is "allowed"

**Status:** Accepted (implemented in iteration 43, PR A foundation; the chain session itself is not
yet built)
**Date:** 2026-10-10
**Introduced by:** iteration 43, the chain implementation handbook §4.5 (`CD-11`, `R12`).
**Rules invoked:** §22.23 (no new dependency), §22.26 (the unverified stays marked). The live gates
that would confirm the table's rows are `S4` and `S3` and are **not run**; see
`docs/architecture/chain-spike-results-v1.md`.

---

## Context

Chain mode lets an AUX node run through a Primary. Not every protocol survives that: some need the
Xray backend, which a sing-box hop does not carry; `usque` has no upstream-proxy option; QUIC runs
badly on top of another tunnel. Before this decision the answer for "may this node run through a
chain" did not exist anywhere.

## Decision

1. `neko-domain/src/chain.rs` owns the answer. `chain_support(aux, primary)` is a pure function.
   It reads the node's protocol, the backend the node already requires, and the protocol of the
   Primary. It reads no state and performs no I/O.
2. The refusal is derived from `ServerSpec::required_backend()`, not from a second list. XHTTP,
   `vision-udp443`, uTLS `unsafe`/`randomizednoalpn`/`hello*` and `chacha20` are already classified
   there as Xray-only. A duplicate list would be two sources of truth.
3. The default is "allowed". A protocol is refused only when it is known not to work through a chain.
4. Order of the checks: `Mu` first (refused whatever its backend says), then Xray-required, then the
   QUIC warnings, then `Supported`.
5. `Wgx` is `Supported`. The `WgDisabled` block exists in the type but is not produced until the
   `S3` spike (finalmask together with `sockopt.dialerProxy` on the pinned Xray) has run.
6. The table is the emergency switch (`CD-20`): a protocol found broken after release moves to
   `Unsupported` in a patch release. No cargo feature is added.

## Consequences

- The TUI and the API may display the answer; neither decides it (`R8`). `verify-static.py` checks
  that `pub fn chain_support` is defined once, in this file.
- A node that needs Xray is refused with its own reason (`XrayRequired`), not with the generic
  `UnsupportedProtocol` used outside chain mode.
- The table cannot yet refuse a connection: the pre-flight in `neko-control` that calls it is part
  of PR A's remaining work.

## Alternatives rejected

- **A per-protocol `supported_in_chain` field on each spec.** Spreads the policy across protocol
  modules, where nobody reviewing a chain change would look.
- **Default "refused", allow-list.** Every new protocol would be unusable in chain until someone
  remembered the table. The handbook chose the opposite default deliberately.
- **Refusing WGx now.** Would drop the most-used WARP path before `S3` has measured it.
