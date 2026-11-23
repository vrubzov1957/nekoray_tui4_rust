# ADR-0232 — ECH is stored as bytes, and each engine gets the envelope it reads

**Status:** Accepted (iteration 88).
**Date:** 2026-11-23
**Related:** `ADR-0214` (the `!` mark), `ADR-0230` (stock sing-box first),
`crates/neko-domain/src/server.rs::{EchConfig, TlsOptions}`,
`crates/neko-runtime/src/singbox/compiler.rs::ech_configs_pem`.

---

## Context

Encrypted Client Hello arrives in share links as `ech=<Base64 ECHConfigList>`, and both pinned
sing-box builds and Xray accept it — with different spellings:

- `sing-box` and `sing-box-lx` want `tls.ech.config` as a PEM block,
  `-----BEGIN ECH CONFIGS-----…-----END ECH CONFIGS-----`;
- Xray wants `tlsSettings.echConfigList` as the Base64 value the link carried.

A link may also say `ech=true` without a list: ECH is enabled and the config is resolved through
DNS. The importer used to drop the field entirely, so an ECH node connected without its encrypted
hello.

## Decision

**1. The model keeps the bytes and one bit.** `TlsOptions.ech: Option<EchConfig>`, where
`EchConfig.config_list: Option<String>` is the raw `ECHConfigList` still Base64. `None` on the
option means "the link said nothing"; `Some(EchConfig { config_list: None })` means "enabled,
resolved through DNS". The two are different states and both survive serialization.

**2. The renderer owns the envelope.** The stock/lx builder wraps the bytes in the `ECH CONFIGS`
PEM block; Xray writes `echConfigList` verbatim. A Base64 value is never decoded and re-encoded,
because the engines compare byte strings and an implementation-specific re-encoding is a different
config.

**3. ECH is TLS-only.** `normalize.rs` drops the field when the node's TLS mode is `Disabled` and
warns `warn_ech_requires_tls`; an `ech` on a REALITY/`security=none` link is not meaningful and the
engines reject it. An invalid value is dropped with a warning, never a refusal: the rest of the node
is still usable, and `ech=true` remains a valid "enable it" request.

## Consequences

- The ECH block reaches the engine that can start it, under the encoding that engine reads, from one
  model field.
- A link with `ech=true` and no list still enables ECH through DNS; the model does not invent a
  config from an empty string.
- ECH does not change the engine by itself: stock sing-box renders it, so the default stays stock
  (`ADR-0230`).
- The row's canonical URI keeps the original spelling, so an export round-trips the value without
  the PEM wrapper leaking into the share link.
- Existing rows lack the field; a re-import is required for it to appear.

## Alternatives considered

- **Store the PEM.** It is a renderer's envelope, not the link's value; Xray would have to strip it
  and the canonical URI would carry an engine-specific blob.
- **Store decoded bytes.** The engines accept the Base64 text, and decoding would add a failure mode
  (padding, whitespace) for no wire benefit.
- **Append to `TlsOptions` as a bool only.** It loses the list and cannot serve Xray, whose field
  needs the bytes.
- **Refuse an unparseable value.** One bad field would drop an otherwise working node; a warning is
  the same policy the importer applies to other optional TLS fields.
