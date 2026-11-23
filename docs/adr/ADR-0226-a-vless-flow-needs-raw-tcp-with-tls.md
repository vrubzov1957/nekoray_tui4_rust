# ADR-0226 — A VLESS `flow` is refused at import unless it is raw TCP with TLS/REALITY

**Status:** Accepted (iteration 85). Amended by `ADR-0231` (iteration 88): a VLESS encryption layer
is now a third valid connection for Vision.
**Date:** 2026-11-22
**Related:** `ADR-0023` (typed XHTTP), `ADR-0212` (XHTTP on `sing-box-lx`), `ADR-0210` (Xray for
the features sing-box cannot express), `ADR-0231` (VLESS encryption is a security layer),
`crates/neko-import/src/normalize.rs::validate_vless_flow_transport`.

---

## Context

A subscription can carry a VLESS link whose `flow` is `xtls-rprx-vision` while its `type` is
`ws`, `grpc`, `http`, `httpupgrade` or `xhttp`. The field is **not** a transport feature; it is a
record-layer splice that needs the TLS connection itself. All three engines in the stack agree:

* **`sing-box-lx`** passes the dialed connection to `vless.Client.DialEarlyConn`, which calls
  `prepareConn(conn, conn)`. `lx_vision.go` registers one extra concrete type with Vision — the
  fork's own `*encryption.CommonConn` (`SPEC 105`) — and no transport wrapper is registered. A
  WebSocket/gRPC/HTTP/XHTTP connection is therefore not a "valid supported TLS connection".
* **Stock `sing-box`** (`sagernet/sing-vmess`) does the same lookup against `crypto/tls` and uTLS
  only; a transport wrapper is not in the registry.
* **`xray-core`** (`proxy/vless/outbound/outbound.go`) accepts Vision only when the connection is
  `*tls.Conn`, `*tls.UConn`, `*reality.UConn` or its encryption `*CommonConn`; otherwise it returns
  `XTLS only supports TLS and REALITY directly for now.`

The engines accept the **JSON** at `sing-box check` time, so the failure appears only when the node
is dialled. That is the worst place for it: the row stores successfully, looks like an ordinary
node, and then fails with a message about a field the user never chose. The live catalogue had ten
such rows before a refresh, and one remained after it.

Plain TCP without TLS is the same case: Vision needs `*tls.Conn`/`*reality.UConn` beneath it, and
neither engine can splice a cleartext TCP connection.

## Decision

**The importer refuses the link.** In `normalize_for_sing_box`, after the transport and TLS are
normalized, a VLESS `flow` (`xtls-rprx-vision` or `xtls-rprx-vision-udp443`) must satisfy both:

1. `transport == Transport::Tcp`;
2. `tls.mode == TlsMode::Tls || tls.mode == TlsMode::Reality`, **or** the node carries the VLESS
   encryption layer (`ADR-0231`).

Otherwise `finish_draft` returns an error naming the actual transport, and the subscription/import
counts the entry as skipped instead of writing a row. The error is one sentence, e.g.
`VLESS flow 'xtls-rprx-vision' requires the tcp transport, but this link uses xhttp`.

The validator runs **after** `normalize_transport`, `normalize_tls` and
`normalize_vless_encryption`, so a repaired transport, a repaired TLS mode or a preserved layer is
what it judges.

## Consequences

- A broken link is refused where the user can see the reason (the import report), not when they try
  to connect a row that could never work.
- The ten measured rows are no longer re-imported; the next subscription refresh drops them. Rows
  already in a database stay until that refresh, which is the ordinary lifecycle of a corrected
  importer.
- A valid vision node — raw TCP with TLS or REALITY, including the Xray-only
  `xtls-rprx-vision-udp443` — is unchanged.
- No schema change and no new runtime refusal: the product never stores the combination.
- The policy is pinned in `scripts/verify-static.py` and in three tests (xhttp/gRPC/HTTP refused,
  cleartext TCP refused, TLS/REALITY TCP accepted).

## Alternatives considered

- **Drop the `flow` silently at import.** It would make the node work where the server ignores the
  field, but it changes what the subscription asked for and hides a real misconfiguration. A refused
  entry with a reason is more honest and matches the importer's existing handling of unusable
  profiles.
- **Store it and let the engine fail.** That is the defect: a successful import followed by a
  guaranteed dial failure, with a message that names neither the flow nor the transport.
- **Route the combination to Xray.** Xray refuses it at dial time for the same reason; the backend
  would just be a different way to fail.
- **Accept it for `sing-box-lx` because `lx_vision.go` says SPEC 105.** That registry entry is for
  the fork's encryption layer, not for transport wrappers; the VLESS outbound hands it the transport
  connection, not a `CommonConn`, for XHTTP/WS/gRPC.
