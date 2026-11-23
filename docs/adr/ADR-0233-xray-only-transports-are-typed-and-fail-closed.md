# ADR-0233 — Xray-only transports are typed and fail closed, never emulated

**Status:** Accepted (iteration 88). Amends `ADR-0212` (XHTTP on lx) by widening the transport set
it covers.
**Date:** 2026-11-23
**Related:** `ADR-0230` (engine order), `ADR-0231` (VLESS encryption),
`crates/neko-domain/src/server.rs::Transport`,
`crates/neko-runtime/src/singbox/compiler.rs::add_transport_tls`.

---

## Context

The corpus contains two Xray transports that stock sing-box and `sing-box-lx` do not implement:

- **TCP HTTP-header** — Xray's `tcpSettings.header.type = http`. This is raw TCP whose first bytes
  look like an HTTP request. The old parser mapped it to `Transport::Http`, which stock sing-box
  renders as **HTTP/2** — a different wire protocol. The node stored successfully and could only
  fail at dial time, and only a warning said anything.
- **mKCP** — Xray's `kcp` transport with a header type (`none`, `srtp`, `utp`, `wechat-video`,
  `dtls`, `wireguard`, `dns`) and an optional seed.

Xray 26 also refuses VLESS without TLS **or another encryption layer**. That makes one subset
impossible for every pinned engine: a no-TLS, no-encryption VLESS node with a TCP HTTP-header or
mKCP transport. Neither sing-box build has the transport, and Xray refuses the node.

## Decision

**1. Both are typed variants.** `Transport::TcpHttpHeader { path, host }` and
`Transport::Mkcp { header_type, seed }` replace the silent `Http` mapping. The parser recognises
`headerType=http` on `type=tcp`, and `type=kcp` with its header type and seed.

**2. The classifier sends them to Xray.** They are asked before every other engine rule
(`ADR-0230`), because no other feature can make them start on a sing-box build.

**3. The renderers fail closed.** The stock and lx builders return an error naming Xray; they never
emit a raw-TCP outbound that cannot connect. Xray writes `rawSettings.header.type = http` with the
request path/Host arrays, and `kcpSettings.header.type` plus `seed`.

**4. The impossible subset is imported as runtime-incompatible.** `mark_unrenderable_xray_transport`
sets `RuntimeCompatibility::Unsupported` with reason
`xray_transport_requires_vless_security` for a no-TLS VLESS node whose transport is Xray-only. The
row is preserved for export and the details pane says why; it is not refused, because the link is
valid and a future engine may run it.

## Consequences

- No node is ever mapped to a different wire protocol. The failure mode of an unrenderable transport
  is a named refusal at render time, not a connection that silently speaks HTTP/2.
- A VMess/Trojan node with mKCP is a normal Xray node and runs; only the VLESS-without-security
  subset is marked unsupported.
- `Transport::Http` stays for links whose `type` really is HTTP/H2; the existing refusal for mapping
  it to modern Xray is unchanged.
- The canonical URI and dedupe key now distinguish `tcp-http-header` and `kcp` from `http` and
  `tcp`, so two links that speak different protocols are no longer one row.
- `normalize.rs` uses the transport Host as the TLS SNI for these transports too, the same rule as
  WebSocket/HTTP.

## Alternatives considered

- **Keep mapping TCP HTTP-header to `Transport::Http`.** That was the defect: it changes the wire
  protocol and the engine starts a config that cannot reach the server.
- **Refuse the whole link.** It is recoverable for export and may run on a later engine; the product
  already keeps runtime-incompatible rows with a reason.
- **Emulate TCP HTTP-header with a WebSocket transport.** The bytes on the wire differ and the server
  expects its own camouflage; it would fail exactly where the mapping does.
- **Send mKCP to lx.** lx is a sing-box build and has no `kcp` transport either.
