# ADR-0258 — AnyTLS session tuning belongs to the node

**Status:** Accepted (iteration 102).
**Date:** 2026-11-28
**Related:** `ADR-0257` (one scheme list), `ADR-0153` (AnyTLS as a node),
`crates/neko-domain/src/server.rs`, `crates/neko-import/src/protocols/uri.rs`,
`crates/neko-import/src/export.rs`, `crates/neko-runtime/src/singbox/compiler.rs`.

---

## Context

sing-box's AnyTLS outbound has three client-side knobs beside the password and TLS block:

| Field | sing-box default | Meaning |
|---|---|---|
| `idle_session_check_interval` | `30s` | how often idle sessions are checked |
| `idle_session_timeout` | `30s` | how long an idle session is kept |
| `min_idle_session` | `0` | how many idle sessions the cleanup leaves open |

The vpnctl exporter writes all three into the share link, because they are part of the node's
recipe. The importer parsed the Reality fields but dropped these three: the link's tuning silently
became the runtime defaults, so the same node behaved differently in NekoTUI than in the client it
was tuned for. `min_idle_session` is a cleanup floor, not a warm-up — it opens nothing by itself —
but "tuned to 2" and "tuned to 0" are still different client behaviour under sequential load.

`singbox-launcher`'s generated AnyTLS contract names exactly these link parameters
(`idle_session_check_interval`, `idle_session_timeout`, `min_idle_session`), so treating them as an
unknown vendor extension would be wrong.

## Decision

**The three values are optional fields of `AnyTlsSpec`, read from every input, validated once, and
emitted wherever the node is written out.**

1. Domain: `AnyTlsSpec` gains `idle_session_check_interval: Option<String>`,
   `idle_session_timeout: Option<String>`, `min_idle_session: Option<u32>`, all
   `#[serde(default, skip_serializing_if = "Option::is_none")]`. Existing `spec_json` rows and
   backups load unchanged; `None` means "the source did not state it", so the runtime default
   applies.
2. Link: `parse_anytls` reads the three query names. An unparsable `min_idle_session` is dropped
   (the reference client drops it too); a negative or over-range value cannot be represented in
   `u32`.
3. sing-box JSON and Clash: the structured importer reads the same names, including the Clash
   spellings (`idle-session-check-interval`, `idle-session-timeout`, `min-idle-session`), so the
   authoritative `sing-box.json` artifact round-trips.
4. Normalization: a duration is kept only when it is one positive number plus one unit
   (`30s`, `500ms`, `1.5h`). Anything else is **dropped with `warn_anytls_duration`**, because the
   value would otherwise reach the engine and stop the whole config from loading.
5. Compiler: the fields are emitted before `add_tls`, so a node that states them renders the
   documented sing-box shape; a node that does not renders exactly the pre-iteration outbound.
6. Canonical link: the exporter writes them back, so an exported link and an imported one describe
   the same client.
7. Identity: **not** part of `dedupe_key`/`canonical` identity. They describe how the same node is
   dialled, not which server it is; two rows differing only in tuning are still one node.

## Why not a free-form parameter bag

The fields are a closed set the runtime documents. Carrying arbitrary query keys would let a link
write arbitrary sing-box options through the importer, and would make a typo indistinguishable from
a tuning choice. A new engine knob gets a field and a test, like these three.

## Verification

- `anytls_reality_link_keeps_the_extension_and_session_tuning` — link in, spec and canonical out.
- `anytls_outbound_carries_the_session_tuning` — compiler emits the fields, and a bare node emits
  none of them.
- `maps_singbox_anytls_outbound_and_forces_tls` — the sing-box JSON artifact keeps the tuning.
- `a_vpnctl_anytls_reality_link_compiles_to_an_outbound` — the whole reported path.
- Live: the node compiled from the pasted link ran against the real server on pinned sing-box
  1.14.4; `sing-box check` accepted the config and three SOCKS requests returned HTTP 200.
