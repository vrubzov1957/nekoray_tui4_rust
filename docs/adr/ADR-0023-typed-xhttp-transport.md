# ADR-0023: XHTTP is a typed canonical transport rendered by the auxiliary Xray backend

Status: Accepted
Date: 2026-09-17
Supersedes: ADR-0022 decision 7 (`xhttp` is reported, not mapped)

## Context

ADR-0022 hardened the subscription importer against provider-side mangling and, in decision 7,
deliberately kept `xhttp` rejected: *"`xhttp` is reported, not mapped. Translating it to the plain
`http` transport would produce a server that cannot connect, because the two are not wire-compatible.
The entry is rejected with a message that names the actual cause."*

That decision was correct about one thing and wrong about another.

It was correct that XHTTP must not be translated into the canonical `http` transport. XHTTP is a
Project X transport with a different wire protocol; a `http`-transport server built from an XHTTP
link cannot connect.

It was wrong to conclude that XHTTP therefore could not be represented. ADR-0015 decision 10 already
prescribed the path: *"XHTTP/splitHTTP, FinalMask and mKCP must be added as typed canonical fields
with parser/export/dedupe fixtures, then rendered and validated by Xray, before their classifier
branches are enabled."* XHTTP is not an unsupported shape — it is a shape whose canonical
representation had not been written yet. The project already ships an auxiliary Xray sidecar
precisely for semantics stock sing-box cannot express, and Xray speaks XHTTP natively.

The practical cost of the omission was large. On a real 1,000-entry aggregator subscription
(`ss.txt`, mixed VLESS/VMess/Shadowsocks), 51 VLESS nodes carried XHTTP. That was 81% of all
rejections in the file: the source previewed 840 valid / 63 rejected entries where it should have
previewed 890 / 13. A user-visible majority of a modern aggregator's VLESS nodes were being thrown
away while the runtime that could run them was already present.

A second, independent defect surfaced in the same pass: `vmess://<base64>#<name>` links were being
rejected as "VMess payload is not valid base64" because the URI fragment was being fed into the
base64 decoder. This is unrelated to XHTTP and is fixed here because it was found by the same
investigation.

## Decision

1. **XHTTP becomes a typed canonical transport.** `Transport::Xhttp { path, host, mode }` is added
   to the canonical domain model (`crates/neko-domain/src/server.rs`) alongside `Ws`, `Grpc`,
   `Http`, `HttpUpgrade` and the rest. It is a first-class member of the closed transport vocabulary,
   not a passthrough of raw provider JSON.
2. **The transfer mode is a typed enum with the exact wire spelling.** `XhttpMode` is
   `Auto | PacketUp | StreamUp | StreamOne`, serialized kebab-case as `auto`, `packet-up`,
   `stream-up`, `stream-one` — the exact strings Xray accepts in `xhttpSettings.mode`. Parsing is
   tolerant (empty, unknown and absent values all resolve to the documented `auto` default) but the
   *rendered* value can never drift from the wire spelling, because there is one `as_str()` that both
   the serializer and the renderer use.
3. **The canonical shape is the whole share-link shape, not a subset.** Xray's XHTTP
   `streamSettings` accepts exactly `host`, `path`, `mode` and `extra`. Only the first three have a
   share-link spelling, so the canonical model carries exactly those three. `extra` (Xray's
   server-side XMUX/`xPaddingBytes` tuning block) has no `vless://`/`vmess://` representation and is
   therefore *not* invented here; a server that needs it is out of scope for this ADR.
4. **`splithttp` is the same transport under its former name.** The parser accepts `xhttp`,
   `splithttp`, `split_http` and `split-http` and normalizes all four to `Transport::Xhttp`. The
   Xray reader maps `xhttp` → `xhttpSettings` and the three `splithttp` spellings →
   `splithttpSettings`, which is the key the pinned Xray build expects for each name.
5. **Classification keys off the transport, not the protocol.** A shared
   `transport_requires_xray()` predicate is applied to the VLESS, VMess and Trojan arms of
   `required_backend()`. Any of those protocols carrying XHTTP is routed to the auxiliary Xray
   sidecar; the protocol is irrelevant. This keeps backend choice a pure semantic decision made
   before runtime startup, as ADR-0015 requires.
6. **sing-box fails closed rather than degrading.** `add_transport_tls` in the sing-box compiler
   returns `Err("xhttp transport cannot be rendered by sing-box; it requires the Xray backend")`
   for `Transport::Xhttp`. Before this change the arm fell through to raw TCP, which would have
   produced a silently broken config. A compiler that cannot render a shape must say so.
7. **The Xray renderer emits the documented settings object.** `stream_settings` produces
   `("xhttp", "xhttpSettings", { path?, host?, mode })`, omitting `path`/`host` when they are empty
   and always emitting `mode`. Omitting rather than defaulting a blank `host` matters: an empty
   `host` in Xray means "send no Host header override", which is not the same as sending `""`.
8. **XHTTP participates in dedupe, export and round-trip.** The canonical dedupe key includes
   `path`, `host` and `mode`, so two XHTTP nodes that differ only in transfer mode are distinct
   servers and not collapsed. The exporter emits `type=xhttp` plus `path`, an optional `host` and a
   `mode` key emitted only when it is not `Auto`, so an exported link reimports to an identical spec.
9. **The TUI states the mode.** The details modal appends a `Mode` row for XHTTP and the transport
   label reads `XHTTP`, so the backend decision is visible rather than implied.
10. **The VMess fragment is split off before base64 decoding.** `parse_vmess_payload` splits at the
    first `#` before decoding, so `vmess://<base64>#<name>` no longer fails as invalid base64. When
    the decoded JSON carries no `ps`/`name`, the fragment supplies the display name.

## Consequences

On the reference subscription (`ss.txt`, 1,000 entries):

| stage | valid | rejected |
| --- | --- | --- |
| before XHTTP support | 840 | 63 |
| after XHTTP + VMess fragment | 891 | 12 |

The remaining 12 rejections are exactly the two genuinely unrecoverable classes already documented
in ADR-0022: 7 entries whose credential slot holds a channel handle rather than a UUID, and 5 Reality
links truncated after `type=tcp` with no public key anywhere in the line. No rejection remains that
has a recoverable intent.

`fixtures/import/aggregator-artifacts` gained an XHTTP node so the whole path is exercised by
`aggregator_artifacts_are_repaired_instead_of_rejected`, which now asserts the resulting
`Transport::Xhttp { path, host, mode }` value *and* that its `required_backend()` is `Xray`. The
legacy-export fixture carries an XHTTP node too, which is what proves the legacy restore adapter
routes it to Xray rather than skipping it. All fixture credentials remain synthetic.

The main risk accepted here is scope creep in the transport vocabulary: adding one typed transport
invites adding the next. This is bounded by ADR-0015 decision 10, which still governs — FinalMask
and mKCP stay unrepresentable until they, too, have typed canonical fields, parser/export/dedupe
fixtures and a validated Xray rendering. XHTTP is now in that state; the others are not.

A second, smaller risk is that `mode` participates in the dedupe key, so a provider that publishes
the same node once with an explicit `mode=auto` and once with no `mode` parameter produces one
server rather than two. That is the intended outcome: the two links describe the same node.

## References

- ADR-0015 decision 10 — the canonical-migration-first rule this ADR finally satisfies for XHTTP
- ADR-0022 decision 7 — superseded by this ADR
- `docs/iteration_reports/nekotui-rs-iteration-11-report.md` — records XHTTP/splitHTTP as remaining
  typed-canonical work

---

## Addendum — iteration 79: the typed transport did not change, its engine did

This ADR's subject is the **canonical shape** — one typed `Transport::Xhttp { path, host, mode }`,
parsed from `xhttp`/`splithttp` spellings, exported back, and rendered by an engine that speaks it.
That remains true and is what the parser/export/dedupe fixtures still pin.

Its engine half is superseded by `ADR-0212`/`ADR-0213`. Xray 26.10.31 cannot start the no-TLS VLESS
shape that most of the catalogue's XHTTP rows carry (`vless without TLS or other encryption is
prohibited`), and `sing-box-lx` can. A new XHTTP import therefore classifies as `SingBoxLx`, and the
sidecar renderer is the stock sing-box outbound builder with the XHTTP arm enabled. The Xray renderer
is still present and still correct: it is what an existing `xray` row and the coordinator's Xray
Primary use, and what the migration predicate is measured against.
