# ADR-0153 — AnyTLS is a node kind of its own, not a Trojan variant

**Status:** Accepted (iteration 56).
**Date:** 2026-10-21
**Related:** `ADR-0152` (NaiveProxy, the sibling added in the same pass), `ADR-0154`,
the pinned `upstream/sing-box.toml` → **1.14.3**.

---

## Context

AnyTLS is a TLS-only, multiplexed proxy whose share links put a single password in the userinfo and
which the pinned sing-box builds as `type: "anytls"`. The superficial shape — "a password over TLS" —
is Trojan's, and the temptation is to carry it as a Trojan variant with a flag.

The two are not the same thing on the wire: the framing, the padding scheme and the UDP-over-TCP
treatment are AnyTLS's own. A flag would put a third meaning into Trojan's shared fields, and the
day the two diverge further the flag becomes a protocol of its own with none of the compiler's
exhaustiveness behind it.

There was also a concrete defect: `anytls://` was **implemented but not listed in the detector**, so
a pasted link fell through to the Base64 path and was reported as garbage. A scheme the parser
supports must reach the parser.

## Decision

**`ProtocolKind::AnyTls` is a node kind, with `ServerSpec::AnyTls(AnyTlsSpec)` and
`RequiredBackend::SingBox`.** One password and one TLS block; there is no separate username. The
password travels in the share link's userinfo and in sing-box's `password` field.

**TLS is mandatory**, and the compiler rejects a spec whose TLS is disabled — not because the
importer cannot produce one, but because there is no cleartext AnyTLS to produce. The importer
normalizes a link that says `security=none` (common in the corpus) into an enabled TLS block and
records that it did so, rather than refusing a link the user can plainly see is well-formed.

**Unlike NaiveProxy, no TLS option is dropped.** The pinned sing-box AnyTLS outbound accepts the full
`TlsOptions` container — uTLS and Reality included — so the compiler passes the block through with
the ordinary `add_tls`. The asymmetry with `ADR-0152` is intentional and is a fact about two
different outbounds, not an inconsistency in ours.

## Consequences

**Positive.** `anytls://` is detected, parsed, validated, canonicalised and compiled like every other
protocol, and a corpus link that under-specifies TLS imports as a usable node instead of as garbage.

**Cost.** One more arm in each place a protocol is matched, and one more column value in the `proto`
column (`ANYTLS`).

**Accepted limits.** AnyTLS is sing-box-only by construction; the pinned Xray has no AnyTLS outbound,
so a node of this kind is `RequiredBackend::SingBox` and is refused when only Xray is available.
