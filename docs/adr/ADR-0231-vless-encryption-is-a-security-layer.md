# ADR-0231 — A VLESS `encryption` value is a security layer, not a rendering detail

**Status:** Accepted (iteration 88). Amends `ADR-0214` (the `!` mark) and `ADR-0226` (a VLESS flow
needs raw TCP with TLS).
**Date:** 2026-11-23
**Related:** `ADR-0212` (XHTTP on lx), `ADR-0230` (stock sing-box first),
`crates/neko-domain/src/server.rs::{VlessSpec::encryption_layer, is_encrypted, xray_can_render}`,
`crates/neko-import/src/normalize.rs::normalize_vless_encryption`.

---

## Context

`sing-box-lx` and Xray speak VLESS's own encryption layer (`encryption=mlkem768x25519plus…`), and
the corpus contains 642 links that carry one. Stock `sing-box 1.14.4` rejects the field at
`check` time (`unknown field "encryption"`); lx accepts it, and Xray 26 accepts it too. Without a
model field the importer stored such a link as plain VLESS: the row looked healthy, routed to stock
sing-box, and the server refused the connection because the layer was missing.

The layer also changes two rules recorded elsewhere:

- `is_encrypted()` (`ADR-0214`) said VLESS without TLS is unencrypted, because the model had no
  other layer. A VLESS link with `security=none` **and** the ML-KEM layer is encrypted on the wire.
- `validate_vless_flow_transport` (`ADR-0226`) required raw TCP **and** TLS/REALITY for
  `xtls-rprx-vision`. lx documents that its encryption layer is a valid TLS-like connection for
  Vision, and Xray accepts its `*CommonConn`; refusing those links would drop working nodes.

## Decision

**1. The field is stored and named.** `VlessSpec.encryption: Option<String>` holds the layer.
`encryption_layer()` is the one predicate: `None`, the empty string and the literal `none` mean "no
layer". The normalizer keeps only values starting with `mlkem768x25519plus.`; provider text appended
to `encryption=none` and leaked VMess cipher names are dropped with `warn_vless_encryption_noise` or
`warn_vless_encryption_ignored` instead of being handed to an engine.

**2. It is a security layer for the domain questions.** `is_encrypted()` returns `true` when a
layer is present, and `xray_can_render()` accepts a no-TLS VLESS node when it has one (Xray 26
refuses VLESS without TLS *or another encryption layer*).

**3. It is rendered only by the engine that parses it.** The stock outbound builder refuses with a
message naming `sing-box-lx`; the lx builder emits `encryption`. The classifier sends the node to
lx (`ADR-0230`). Xray emits `settings.encryption` whether or not TLS is present.

**4. Vision is legal with the layer.** The flow rule now accepts
`TlsMode::Tls`, `TlsMode::Reality` **or** a VLESS encryption layer, and its refusal text says so.

## Consequences

- A 642-link block connects instead of failing at dial time with a message about a field the user
  never chose.
- The `!` mark is correct for both halves of the VLESS range: no TLS and no layer still wears it; a
  layer removes it.
- A no-TLS Vision link with the layer is imported and routed to lx or Xray, where it runs, rather
  than refused as `ADR-0226` used to require.
- Existing rows lack the field. A subscription re-import is required for the layer to appear; this is
  stated in the CHANGELOG and the iteration report. Until then those rows behave as before.
- Stock sing-box never receives the field: the compiler refuses it by name rather than writing a
  config `sing-box check` rejects.

## Alternatives considered

- **Drop the field.** It is the defect: the node is stored as a different wire protocol from the one
  the server speaks.
- **Store it but keep the node on stock sing-box.** The config fails at start; a fail-closed renderer
  plus a classifier rule is the only honest combination.
- **Treat it as TLS.** It is not: `security` stays `none` on the link and the engines keep the two
  fields separate. Conflating them would change the wire shape.
- **Keep `ADR-0226`'s TLS-only flow rule.** It would refuse working lx/Xray nodes.
