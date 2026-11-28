# ADR-0257 — One scheme list feeds detection and candidate extraction

**Status:** Accepted (iteration 102).
**Date:** 2026-11-28
**Related:** `ADR-0022` (subscription import hardening), `ADR-0258` (AnyTLS session tuning),
`crates/neko-import/src/detector.rs`, `crates/neko-import/src/lib.rs`,
`crates/neko-import/src/protocols/uri.rs`.

---

## Context

A vpnctl-exported node was reported as **"invalid"** when pasted into NekoTUI:

```
anytls://<password>@<host>:10443?security=reality&sni=<target>&fp=firefox&pbk=<key>&sid=<id>&min_idle_session=2&...
```

The URI parser already understood the link: `parse_tls` reads `security`, `sni`, `pbk`, `sid` and
`fp` for every scheme, and `parse_anytls` reads the password and TLS block. A unit test that calls
`parse_uri_with_warnings` directly on that text passes and produces `TlsMode::Reality` with the
expected key and short id.

The paste failed one stage earlier. `detect_format` classified the text as `ImportFormat::Uri` from
its own `URI_SCHEMES` list, then `parse_container` asked `extract_candidates` for the links in the
paste, and `extract_candidates` scanned a **second, private** `PROXY_SCHEMES` list. That copy had
never learned `anytls://` (nor `naive://`, `naive+https://`, `naive+quic://`), so it produced no
candidates and the pipeline ended with `no supported proxy entries found`. The detector's answer and
the scanner's answer were both "correct" against their own list, which is why nothing failed until a
user pasted the scheme.

## Decision

**There is one scheme list, `detector::URI_SCHEMES`, and both stages read it.**

`extract_candidates` and `has_known_scheme` alias it (`const PROXY_SCHEMES: &[&str] =
crate::detector::URI_SCHEMES`). Adding a supported protocol now means adding one string, and the
detector cannot name a paste `Uri` while the scanner refuses to find it.

Refused schemes (`juicity://`, `ssr://`, `tg://`) stay in the list on purpose. Reaching
`parse_uri_with_warnings` makes them fail **by name** ("ShadowsocksR is not supported"), which is a
better answer than a paste that silently loses the line. This is the behaviour the list already
promised in its comment about refusal.

## Why the importer, not the exporter

The server side was checked before touching the client, because the export format is the older and
more widely copied of the two:

- The published `anytls://` grammar carries host, port, password, SNI and insecure flag only
  (`anytls-go`). Reality has no standard slot in it.
- The de-facto extension the exporter writes — `security=reality`, `pbk`, `sid`, `fp` — is the same
  one `singbox-launcher` documents ("`pbk=` present in the link → a `tls.reality` block appears in
  the body") and LxBox implements.
- `sing-box-extended` at the version vpnctl pins does have a link parser
  (`parser/link/anytls.go`), but it reads only `insecure`, `sni`, `alpn`, `fp` and `tfo`: it ignores
  `security`, `pbk` and `sid` as well. The stock upstream sing-box has no link importer at all.

So there is no quieter encoding the exporter could emit that the Rust importer would already accept,
and the link is already the best available one for Reality-capable clients. The defect was the
importer's candidate stage, not the exporter's format.

## Consequences

- `anytls://`, `naive://`, `naive+https://` and `naive+quic://` pastes reach their parsers.
- Refused schemes reach the named-refusal path.
- `every_scheme_the_detector_knows_is_a_candidate` fails if the two stages drift again.
- The list is still a static array, not a trait inventory: a protocol added behind a feature gate
  must be added to `URI_SCHEMES` explicitly. The test makes that omission loud instead of silent.

## Verification

- `a_vpnctl_anytls_reality_link_survives_the_candidate_stage` (preview level, fails on the base
  commit with the reported message), `a_naive_link_survives_the_candidate_stage`,
  `every_scheme_the_detector_knows_is_a_candidate`.
- `a_vpnctl_anytls_reality_link_compiles_to_an_outbound` (import → compiler).
- Live: the pasted node previewed as one valid node, the compiler's outbound passed
  `sing-box check` on the pinned stock sing-box 1.14.4, and three SOCKS requests answered HTTP 200.
