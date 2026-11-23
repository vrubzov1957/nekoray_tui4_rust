# ADR-0230 — Stock sing-box is the default engine; Xray and lx answer only for their own features

**Status:** Accepted (iteration 88).
**Date:** 2026-11-23
**Related:** `ADR-0015` (the auxiliary-fallback boundary), `ADR-0212` (XHTTP on lx), `ADR-0213` (the
stored backend is the engine), `crates/neko-domain/src/server.rs::ServerSpec::required_backend`.

---

## Context

Three engines are pinned: stock `sing-box 1.14.4`, `sing-box-lx 1.14.4-lx.35` and `Xray 26.10.31`.
The same node can often be rendered by more than one of them, and the choice is not cosmetic: Xray
and lx are sidecars with their own process, port and failure mode. Before iteration 88 the
classifier was a series of additions — XHTTP to lx (`ADR-0212`), unsafe uTLS and Vision-over-UDP443
to Xray, AmneziaWG to lx — with no stated default. Adding VLESS encryption, ECH, TCP HTTP-header
and mKCP without a rule would have made the next field decide an engine by accident.

The maintainer's instruction for this iteration is explicit: **stock sing-box first, then Xray or
lx only when the node's own fields require it.**

## Decision

`ServerSpec::required_backend` answers in this order:

1. **Xray-only transport** (`Transport::TcpHttpHeader`, `Transport::Mkcp`) → `Xray`. This is an
   engine fact, asked before every other rule: no other feature can turn a transport stock sing-box
   and lx cannot start into one they can.
2. **Xray-only TLS/flow** — `unsafe`, `randomizednoalpn`, `hello*` fingerprints, and
   `xtls-rprx-vision-udp443` → `Xray`.
3. **AmneziaWG** → `SingBoxLx` (a different sing-box build, `ADR-0209`).
4. **VLESS encryption** → `SingBoxLx`. Xray accepts the field too, but a node that has already
   returned above keeps Xray; lx is the engine that already shares the stock outbound builder.
5. **XHTTP** → `SingBoxLx` (`ADR-0212`).
6. **Everything else** → `SingBox`.

Hysteria v1, Hysteria2, TUIC, SOCKS, HTTP proxy, NaiveProxy, AnyTLS, Shadowsocks and every WARP
kind stay on stock sing-box: the pinned sing-box implements each of them, and the model preserves no
Xray-only feature for any of them.

## Consequences

- Every ordinary node keeps the smallest runtime: no sidecar process, no extra port, no sidecar
  start timeout.
- The order is the contract. A new Xray-only feature is added to step 2; a new lx-only feature to
  steps 4–5; a feature stock sing-box has is added to step 6 by doing nothing at all.
- A node with both an Xray-only feature and VLESS encryption goes to Xray, which renders both. It
  does not lose the feature merely because lx is the "encryption engine".
- The classifier is a pure function over the spec, so the stored backend and the tester both read
  the same answer (`ADR-0213`).
- `scripts/verify-static.py` pins the two lx arms and the default so a later addition cannot move a
  protocol off sing-box without saying why.

## Alternatives considered

- **Route every VLESS node to Xray.** Xray renders VLESS well, but it is a second process for
  nodes stock sing-box runs unchanged, and it refuses VLESS without TLS unless the encryption layer
  is present.
- **Route every encrypted node to lx.** lx is a sidecar too; a REALITY node is already covered by
  stock sing-box.
- **Make the engine a per-link field.** The link does not name an engine, and a stored choice would
  be a second classifier that drifts from the spec.
- **Try stock first and fall back at start time.** A failed start is a runtime failure the user sees
  as a connection error; the fields are known at import time, which is where the choice belongs.
