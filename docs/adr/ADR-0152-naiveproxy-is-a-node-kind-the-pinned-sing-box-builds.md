# ADR-0152 — NaiveProxy is a first-class node kind, compiled to the pinned sing-box's `naive` outbound — and only the TLS fields that outbound accepts

**Status:** Accepted (iteration 56).
**Date:** 2026-10-21
**Related:** `ADR-0153` (AnyTLS, the sibling added in the same pass), `ADR-0154`,
`ADR-0097`-family (a pinned engine is the product's contract for what a protocol means),
the pinned `upstream/sing-box.toml` → **1.14.3** and `upstream/xray.toml` → **26.3.27**.

---

## Context

The importer knew VLESS, VMess, Shadowsocks, Trojan, Hysteria2, TUIC and SOCKS. A `naive://` link was
not recognised at all, so it arrived as "unsupported URI scheme" or — because the detector did not
list the scheme — fell through to the Base64 path and was reported as garbage.

NaiveProxy is not a variant of Trojan or of HTTP. Its credential is HTTP Basic over an HTTP/2 (or
HTTP/3) CONNECT tunnel, and the pinned sing-box builds it as its own outbound, `type: "naive"`.
Modelling it as "Trojan with an extra flag" would have meant a second, divergent meaning for a field
every other protocol shares.

## Decision

**`ProtocolKind::Naive` is a node kind of its own, with `ServerSpec::Naive(NaiveSpec)` and
`RequiredBackend::SingBox`**, imported and compiled through the same domain → importer → compiler
path as every other protocol. No new dependency, no second representation.

### Support is decided by the pinned engines, not by what a protocol deserves

| Protocol | sing-box 1.14.3 | Xray 26.3.27 | Decision |
| --- | --- | --- | --- |
| NaiveProxy | `type: "naive"` | no | **implemented end to end** |
| Mieru | no | no | recognised, refused by name |
| Juicity | no | no | recognised, refused by name |

The refusal is a **named** one — `Mieru is not supported by the pinned runtimes (sing-box 1.14.3,
xray 26.3.27)` — not a generic "malformed link". A user pasting a real Mieru link has done nothing
wrong, and "unsupported URI scheme" sends them to look for a typo in a correct link. The scheme is
listed in the detector precisely so the refusal can happen: a scheme the detector does not list
never reaches the parser that refuses it. `ssr://` and `tg://` were added on the same reasoning.

### The TLS block is what the outbound accepts, and nothing else

sing-box's NaiveProxy outbound accepts `enabled`, `server_name` and a custom certificate only. It
rejects `insecure`, a non-empty `alpn`, uTLS, Reality, certificate pins and version bounds — at
startup, with a message about a field the user never chose here. So:

* the **normalizer** marks such a profile *runtime-incompatible* rather than dropping a security
  decision silently;
* the **compiler fails closed** with the field named, for a spec written by an older build or edited
  by hand.

Both halves matter: silently dropping `insecure` would turn a deliberately insecure profile into a
secure one that then fails to connect, and emitting a field sing-box rejects would fail later with a
message that names neither the protocol nor the reason.

### Known limitation, stated rather than hidden

NaiveProxy's outbound depends on the build shipping the Cronet runtime library (`libcronet.so` /
`libcronet.dll`). A machine whose `sing-box` lacks it will fail **at start**, not at compile. That is
the honest report: the compiler emits a correct outbound, and the runtime's existing start-failure
path carries the engine's own words.

## Consequences

**Positive.** NaiveProxy imports from URI (`naive+https://`, `naive+quic://`, and the bare
`naive://`), from sing-box JSON, from Clash YAML and from legacy Neko JSON; it round-trips through
the canonical URI, so a re-export and a de-duplicate behave as they do for every other protocol.

**Cost.** One more arm in each of the five places a protocol is matched (`ProtocolKind`,
`ServerSpec`, the outbound compiler, the canonical URI, the importer's three formats) and one more
variant in the normalizer. Those matches are exhaustive by construction, so the compiler names every
place a new protocol has to appear.

**Accepted limits.** Mieru and Juicity are refused, not emulated. No HTTP/2-vs-HTTP/3 negotiation:
`quic` is a property of the link, imported and compiled as written.
