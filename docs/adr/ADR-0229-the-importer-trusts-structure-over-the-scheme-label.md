# ADR-0229 — The importer trusts structure over the scheme label, and repairs prefixes through a table

**Status:** Accepted (iteration 88).
**Date:** 2026-11-23
**Related:** `ADR-0213` (the stored backend is the engine), `ADR-0226` (a VLESS flow is refused at
import), `crates/neko-import/src/protocols/uri.rs::{parse_ss, parse_vmess_payload,
repair_mislabeled_scheme, prefixed_scheme}`.

---

## Context

The 2026-09-05 corpus contains 501,755 unique links. Its largest recoverable block does not name a
protocol the product lacks: 9,551 links are labelled `ss://` while carrying a complete VMess JSON
profile (`add`, `id`, `port`, `net`, `tls`, `path`, `host`). The `ss://` branch only expected
`method:password` or `base64(method:password@host:port)`, so it decoded the credential slot and
never asked whether the decoded object was a profile. Rewriting the label to `vmess://` made 9,388
of them parse (98.3%) — the defect was the envelope, not the data.

Two other envelope defects show up in the same block:

- 1,404 `ss://<uuid>@host` links are VLESS links whose query was lost. The existing repair needed a
  transport **and** a security key, so a UUID credential with no query fell through to the
  Shadowsocks decoder and failed as non-UTF-8.
- 78 scheme spellings are a known scheme with a country/channel prefix (`germanyvmess://`,
  `ingss://`, `ar-vless://`, `hiddifyhttps://`). A suffix match alone is wrong: `less://` is a
  truncated `vless://`, not `ss://`.

338 `vmess://` payloads also carry the payload after a query (`?remarks=…`), percent-encoded, or
followed by a display token. In all three cases the Base64 prefix decodes; the envelope does not.

## Decision

**1. The importer reads structure before it reads the label.** In `parse_ss`, when the authority has
no `@`, the body is percent-decoded and tried as JSON, then Base64-decoded and tried as JSON. A
profile is recognised by the three fields VMess itself requires — address, id and port — and parsed
by `parse_vmess_object`. The same check runs on the credential slot of a wrapped
`ss://<payload>@host:port`, because the profile's own address wins over the redundant endpoint.

**2. A UUID credential is VLESS, with or without the query.** In `repair_mislabeled_scheme`, an
`ss://` or `vmess://` authority whose userinfo parses as a UUID becomes `vless://`. The query is
evidence, not a requirement: a `?plugin=` with neither `type` nor `security` stays Shadowsocks; any
other query, and no query at all, are VLESS-shaped.

**3. Provider prefixes are repaired through an explicit list.** `prefixed_scheme` lists the bases
the importer knows, longest first (`hysteria2` before `hysteria`, `socks5` before `socks`), refuses
to treat a canonical scheme as another scheme plus a prefix, and special-cases `less` → `vless`.
Nothing is guessed from a suffix alone.

**4. VMess envelope repairs are local to the payload.** A query after the payload is cut at `?`, a
display token is cut at the first space, and a percent-encoded payload is decoded only when the raw
prefix is not valid Base64. Each repair emits `repair_vmess_payload_envelope`.

## Consequences

- The 9,388 measurable VMess recoveries, the ~1,404 VLESS recoveries and the ~155 prefixed links
  become ordinary rows instead of skipped entries.
- The recovery never invents a credential: the structural check requires the fields the protocol
  needs, and a payload that fails it still falls through to the old error.
- `less://` and `hysteria2://` are the regression tests for the table: a blind suffix match would
  turn one into Shadowsocks and the other into Hysteria v1.
- The repaired link keeps its original format (`ImportFormat::Uri`) and gains a warning with a
  stable code, so the import report explains why a row appeared.
- No engine or schema change: the output is the same model an ordinary link produces.

## Alternatives considered

- **Refuse a mislabelled link.** It discards the largest recoverable block on a technicality about
  the producer's label, which is exactly the "link that can be recovered must be recovered" rule.
- **Rewrite every `ss://` as `vmess://`.** Only 9,388 of 9,551 parse; the other 163 are broken for
  reasons the label does not explain, and a rewrite would hide their real error.
- **Suffix matching for provider prefixes.** Short, and wrong on `less://` (a truncated `vless://`)
  and on any canonical name that ends in another (`hysteria2`, `socks5`).
- **Require the full VLESS query.** That is the old rule, and it is what left 1,404 UUID links
  unimported.
