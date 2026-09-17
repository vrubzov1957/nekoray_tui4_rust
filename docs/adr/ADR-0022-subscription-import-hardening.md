# ADR-0022: Import hardening for real-world subscription sources

Status: Accepted (decision 7 superseded by ADR-0023)
Date: 2026-09-17
Updated: 2026-09-17 (decision 7 superseded by ADR-0023)

## Context

Users reported that some subscriptions would not open at all: the application either declared a
plain-text source to be binary, or rejected it for containing lines that were too long. Both
symptoms reproduce on a real 2.7 MiB aggregator dump (9,949 share links, mixed
VLESS/VMess/Trojan/Shadowsocks/Hysteria2) and both were hard failures of the whole source rather
than per-entry rejections.

A statistical pass over that dump — streaming, never loading it into a single string — produced the
following artifact inventory. Every class below is a provider-side mangling that the importer was
treating as fatal or, worse, silently misreading.

1. **Encoding gate false positive.** The document is valid UTF-8 but carries 76 forbidden control
   characters, most of them C1 controls produced when emoji flags in `path`/`authority` parameters
   were round-tripped through a CP1251-ish decoder. `sanitize_or_reject_controls` allowed at most 32
   forbidden characters in total, so a long document with a handful of damaged links was rejected
   wholesale as binary.
2. **Overlong-line gate false positive.** `validate_source` rejected any source containing a line
   over 64 KiB. Single-line wrapped payloads legitimately exceed that.
3. **HTML-escaped query separators.** 105 lines carried `&amp;` instead of `&` (393 entities), which
   made every parameter after the first keyed `amp;<name>`. A link that does carry `pbk=` was
   therefore reported as "Reality public key is missing", and other parameters were dropped in
   silence.
4. **Channel tags glued onto the transport value.** Aggregators append their channel handle after
   the transport parameter (`type=tcp%231%E2%9B%91%EF%B8%8F@channel`, `type=tcp@channel`,
   `type=tcp,`, and a double-decoded `type=tcp\u{ac}e=volt____network`). The transport kind became an
   unrecognized token and the entry was rejected. The same shape appears inside VMess JSON
   (`"net": "tcp#…@channel"`).
5. **Mislabeled scheme.** 11 Shadowsocks-schemed and 1 VMess-schemed link were structurally VLESS:
   a UUID credential plus an Xray-style query. They failed as "credentials are not UTF-8" and
   "VMess payload is not valid base64".
6. **Percent-encoded base64 padding.** `ss://<base64>%3D%3D@host:port` is not base64 alphabet, so the
   credential decode failed even though the payload is well-formed.
7. **Lost query delimiter.** In the wrapped `ss://` form the decoded payload ends `host:port?`; the
   trailing separator made the port non-numeric, so the endpoint fell through to "port is missing".

The dump also contains three classes with no recoverable intent. These are documented here so that a
future change does not mistake them for unfinished work:

- 175 VLESS links whose credential slot holds a channel handle (`t.me.SomeChannel`, `tmp_user`)
  rather than a UUID. A full scan confirmed no UUID appears anywhere else in those lines.
- 44 links using the `xhttp` transport, which stock sing-box does not implement (it exists only in
  third-party forks such as `sing-box-extended`; the pinned upstream is sing-box 1.13.21).
  **Reclassified in ADR-0023:** XHTTP is not unrecoverable. It has no sing-box rendering, but the
  project ships an auxiliary Xray sidecar that speaks it natively, so it became a typed canonical
  transport instead of a rejection.
- 1 Reality link truncated after `type=tcp`, with no public key anywhere in the line.

## Decision

1. **The control-character allowance scales with the document.** `sanitize_or_reject_controls`
   permits a sparse number of forbidden characters proportional to document size
   (`chars / 4096`, floor 32) and only while they remain a negligible fraction of the text. Dense
   binary is still rejected, which the existing `rejects_dense_binary_controls` test continues to
   assert.
2. **Overlong lines are only fatal when they are a minority.** A source whose every line is overlong
   is a wrapped single-line payload and is accepted; a mixed document with a genuinely runaway line
   is still rejected.
3. **HTML entities are decoded before any query parsing.** `decode_html_entities` maps `&amp;`,
   `&#38;` and `&#x26;` (case-insensitively) back to `&`. Only the ampersand forms are handled,
   because only they change how the query is split.
4. **A transport kind is read as a bare token.** `transport_kind_token` truncates at the first
   character outside `[A-Za-z0-9_-]`. A transport kind is a closed vocabulary of bare tokens, so the
   dropped characters are by construction provider noise. This is applied in `transport_from_parts`
   itself, so the URI, VMess, Clash and Xray paths all inherit it.
5. **Scheme mislabels are repaired only under a narrow, verifiable condition.** A `ss://` or
   `vmess://` link is reparsed as VLESS only when its credential slot parses as a UUID *and* its
   query carries both `type` and one of `security`/`encryption`. No genuine Shadowsocks or VMess link
   can satisfy that, and `genuine_shadowsocks_and_vmess_links_are_left_alone` locks the negative
   case.
6. **Shadowsocks credentials are percent-decoded before base64 decoding**, so `%3D` padding is
   accepted, and **a port is read as its leading digit run**, so a stray separator left behind by a
   lost query delimiter no longer discards the endpoint.
7. **`xhttp` is reported, not mapped.** Translating it to the plain `http` transport would produce a
   server that cannot connect, because the two are not wire-compatible. The entry is rejected with a
   message that names the actual cause. This follows the position already recorded in the
   iteration-10 report: the renderer does not pretend that unsupported transports are covered.
8. **A credential that is not a UUID stays rejected, with an actionable message.** The message now
   states that VLESS, VMess and TUIC credentials must be a UUID, because the observed failure mode is
   a channel handle sitting in the credential slot.
9. **Every repair is reported.** Each repair pushes a stable warning code
   (`repair_html_entities`, `repair_scheme_mislabel`, …) built by the single `repair_warning`
   constructor, so no repair can change a server silently.

## Consequences

On the reference dump the two source-level gates turn a hard failure into a preview, and the URI
repairs reduce rejections from 271 to 220 out of 9,949 entries:

| stage | valid | rejected | collapsed duplicates |
| --- | --- | --- | --- |
| after source gates only | 8,260 | 271 | 1,418 |
| after URI repairs | 8,235 | 220 | 1,494 |

The valid count moves slightly *down* while rejections drop, because repairs unify variants that
previously looked distinct — a mangled `type=tcp#…@channel` link now produces the same dedupe key as
the clean copy of the same node. Collapsing those is the intended outcome, not a loss.

The 220 remaining rejections are exactly the three unrecoverable classes described above.

`fixtures/import/aggregator-artifacts` reproduces all ten repairable shapes plus the three
unrecoverable ones with synthetic hosts, UUIDs and passwords; it is wired into
`compatibility_fixture_corpus_maps_supported_shapes` and to a dedicated test that asserts the
resulting transports, Reality key and protocol classification. Live subscription credentials are
deliberately not committed.

The main risk accepted here is that truncating a transport token could mask a genuinely unknown
transport. This is bounded: the truncation only removes characters that cannot occur in a transport
kind, an unknown *token* still reaches the `unsupported sing-box transport` arm, and the sanitizer
turns `#only-a-tag` into an empty kind, which maps to the existing TCP default rather than to a
guessed transport.
