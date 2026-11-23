# Iteration 88 report: the importer repairs a mislabelled link and keeps the features the engines can run

**Project:** NekoTUI Rust · **Date:** 2026-11-23 · **Version:** 0.1.88 · **Working document:**
`docs/working/nekotui-rs-iteration-88-working.md`

## Status

**SUCCESS**

A link is no longer refused over its envelope: `ss://` payloads that are VMess profiles, UUID
credentials without the VLESS query, provider-prefixed schemes and truncated VMess payloads are
repaired and parsed. Measured import coverage rises from **93.12% to 95.38%** of the 501,755-link
snapshot (+11,345 links). The features the new nodes carry — VLESS encryption, ECH, Hysteria port
hopping, Hysteria v1, HTTP proxy, Xray's TCP HTTP-header and mKCP, XHTTP `extra` — are stored and
rendered by the engine that can actually run them. The WARP variants are renamed to the protocol
names `Wg` and `Masque`, with the old `wgx`/`mx`/`mu` spellings still readable.

## What was done

1. **An `ss://` envelope carrying a VMess profile is parsed as VMess — done.** In `parse_ss`, the
   authority is percent-decoded and tried as JSON, then Base64-decoded and tried as JSON; the
   profile is recognised by address, id and port and parsed by `parse_vmess_object`. The measured
   recovery is **9,389 links**. A wrapped `ss://<profile>@host:port` takes the profile's own
   endpoint. Evidence: `parse_ss`, `decode_vmess_profile`, `repair_ss_vmess_payload`.

2. **A UUID credential is VLESS, with or without the query — done.** `repair_mislabeled_scheme`
   turns `ss://<uuid>@host` and `vmess://<uuid>@host` into `vless://` unless the query is a
   Shadowsocks plugin. Provider-prefixed schemes are repaired through the explicit
   `prefixed_scheme` base list, with the `less` → `vless` special case. Evidence: the scheme-mislabel
   warning rises by **1,554**; `ADR-0229`.

3. **VMess envelope repairs and the small normalizer repairs — done.** A query after the payload,
   percent-encoding and a trailing display token are repaired at the prefix
   (`repair_vmess_payload_envelope`). The normalizer accepts `obfs=none`/`plugin=none`, repairs a
   truncated uTLS fingerprint and a duplicated `-udp443` flow suffix, maps the transport Host to the
   TLS SNI (36,187 links) and allowlists the VMess `security` values. Evidence: `normalize.rs`,
   `ADR-0229`.

4. **Stock sing-box is the default engine — done.** `required_backend` answers in a fixed order:
   Xray-only transport, Xray-only TLS/flow, AmneziaWG, VLESS encryption, XHTTP, then stock
   sing-box. The order and the default are pinned by the static verifier. Evidence:
   `ServerSpec::required_backend`, `ADR-0230`.

5. **VLESS `encryption` is a security layer — done.** The value is stored, only
   `mlkem768x25519plus…` survives normalization, `is_encrypted()` counts it, `xray_can_render()`
   accepts it without TLS, and Vision is legal on raw TCP beside it. lx and Xray render it; stock
   sing-box refuses the field by name. Evidence: 1,048 stored layers; `ADR-0231` (amends
   `ADR-0214`, `ADR-0226`).

6. **ECH is stored and rendered — done.** The raw `ECHConfigList` (or `ech=true` without one) is one
   model field; sing-box/lx get the `ECH CONFIGS` PEM block, Xray gets `echConfigList` Base64. A
   non-TLS ECH is dropped with `warn_ech_requires_tls`; invalid values are warned about rather than
   failing the import. Evidence: `EchConfig`, `ech_configs_pem`; `ADR-0232`.

7. **Xray-only transports are typed and fail closed — done.** TCP HTTP-header is no longer mapped to
   HTTP/2; mKCP has a typed header type and seed. Xray renders both; the stock and lx builders refuse
   them by name; a no-TLS/no-encryption VLESS node with one is imported as
   `RuntimeCompatibility::Unsupported` (6,282 links) instead of becoming a config that cannot
   connect. Evidence: `Transport::{TcpHttpHeader, Mkcp}`, `ADR-0233`.

8. **Hysteria port hopping is preserved — done.** `mport=a-b,port` becomes `server_ports`
   (`a:b`, `port:port`) plus `hop_interval`; zero/reversed ranges are refused, an interval that is
   only digits gains `s`, and a range over 8,192 ports is warned about. Evidence: 156 stored ranges;
   `ADR-0234`.

9. **Hysteria v1 and HTTP(S) proxy are node kinds — done.** `hysteria://` parses `auth`, `peer`,
   `obfs`/`obfsParam`, rates and ports; `http(s)://` requires an explicit port, takes Basic
   credentials and lets the scheme decide TLS. Stock sing-box renders both; a cleartext HTTP proxy
   wears `!`. Evidence: 74 Hysteria v1 and 13 HTTP proxy links; `ADR-0235`.

10. **XHTTP `extra` is preserved and reaches lx's flat fields — done.** The raw object is stored in
    the model and canonical URI; the lx renderer maps the known keys to its snake_case fields with
    the string/integer coercion its schema requires, and drops keys neither build has. Evidence:
    1,756 stored objects; `ADR-0212`, `ADR-0233`.

11. **The WARP variants are the protocols, not the badges — done.** `Wgx` → `Wg`; `Mx`/`Mu` → one
    `Masque` variant, because both were MASQUE through the same Xray sidecar. The labels are `WG`
    and `MASQUE`, and the badge composes `WGx`/`MASQUEx`. `wgx`, `mx` and `mu` remain readable
    through serde aliases and the store's protocol map; new writes are `wg`/`masque`. Evidence:
    `ADR-0236`, `neko-store::protocol_from_db`.

12. **A chained result ends with `⇉` — done.** The four-cell `[C]` suffix became the one-cell glyph,
    still at the end so it does not sit among the `↓`/`↑` speed arrows; a leading `↠` was tried first
    and reverted for exactly that reason, and a short `⇶` trial was replaced by `⇉`. A blank result is
    still never marked. The glyph has narrower font coverage than `[C]`, and the code comment names
    reverting if a terminal shows a fallback box.

13. **Every repair and every new field is tested — done.** Parser tests cover each envelope repair,
    the prefix table, encryption/ECH/ports/transports and the HTTP proxy. Domain tests cover the
    classifier, the encryption predicate, the serialized wire form and the legacy `mx`/`mu` aliases.
    Renderer tests cover VLESS encryption, ECH PEM/Base64, Hysteria v1, HTTP proxy, XHTTP `extra`,
    TCP HTTP-header and mKCP fail-closed. The store test pins every protocol spelling pair; the TUI
    test pins `42ms ⇉` and `testing… ⇉`.

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-domain/src/server.rs` | modified | New protocols/specs (`Hysteria`, `Http`), `VlessSpec.encryption`, `EchConfig`, `disable_sni`, `HysteriaSpec`, `HttpProxySpec`, `Transport::{TcpHttpHeader, Mkcp}`, XHTTP `extra`; `Wg`/`Masque` rename with `wgx`/`mx`/`mu` aliases; classifier and encryption predicate. |
| `crates/neko-import/src/protocols/uri.rs` | modified | `ss://` VMess profile detection, UUID → VLESS, prefix table, VMess envelope repairs, encryption/ECH/ports/transports, Hysteria v1 and HTTP proxy parsing. |
| `crates/neko-import/src/normalize.rs` | modified | Encryption validation, ECH TLS rule, host→SNI, Xray-only-transport unsupported marking, flow rule widened for the encryption layer, port/hop validation, `obfs`/`plugin` `none`, fingerprint/flow repairs. |
| `crates/neko-import/src/{canonical,export,detector,structured,wgconf,lib}.rs` | modified | Canonical URI and dedupe for the new fields; XHTTP `extra` in structured import; export arms for the new protocols; comments and refusal text aligned with `Wg`/`Masque`. |
| `crates/neko-runtime/src/singbox/compiler.rs` | modified | Hysteria v1, HTTP proxy, ECH PEM, Hysteria2 ports, VLESS encryption on lx only, XHTTP flat fields, Xray-only transports fail closed; runtime tests. |
| `crates/neko-runtime/src/xray/mod.rs` | modified | VLESS encryption, ECH `echConfigList`, TCP HTTP-header, mKCP, `Mx`/`Mu` collapse; runtime tests. |
| `crates/neko-runtime/src/{sidecar/lx,sidecar/mod}.rs` | modified | `Transport` matches extended for the new variants. |
| `crates/neko-store/src/{actor,migrations,warp}.rs` | modified | Protocol map writes `masque` and reads `masque`/`mx`/`mu` (and `wg`/`wgx`); the pair is tested. |
| `crates/neko-tui/src/{table,server_details,app,state,theme,layer_view,modal}.rs` | modified | Badge composition for `WGx`/`MASQUEx`, details rows for the new protocols/transports, WARP-family colour and predicate, test data. The chained-result mark is `⇉`; the `[C]` and leading-`↠` experiments are documented in `chain_marker`. |
| `crates/neko-control/src/{app,chain,import_registry,warp,layer}.rs` and tests | modified | WARP-kind matches collapsed, comments and fixtures moved to `Masque`; no behaviour change to the control plane. |
| `fixtures/import/xray-json/input.txt` | modified | The fixture used a Vision flow over WebSocket, which no engine accepts; it is now a valid raw-TCP REALITY shape (a pre-existing test defect at HEAD). |
| `Cargo.toml`, `Cargo.lock` | modified | Workspace version `0.1.82` → `0.1.88`, following the `0.1.<iteration>` scheme; iterations 83–87 had not bumped it. |
| `docs/adr/ADR-0229…ADR-0236` | new | One ADR per widened contract: structure over label, engine order, VLESS encryption, ECH, typed Xray transports, Hysteria ports, Hysteria v1/HTTP proxy, `WG`/`MASQUE` naming. |
| `docs/adr/ADR-0203`, `ADR-0214`, `ADR-0226` | modified | The MASQUE naming note points at `ADR-0236`; the `!` predicate and the Vision flow rule record the encryption layer as a second/third valid protection. |
| `docs/working/nekotui-rs-iteration-88-working.md` | new | The iteration's memory: recon, plan, decisions, verification log and the before/after corpus table. |
| `docs/iteration_reports/nekotui-rs-iteration-88-report.md` | new | This report. |
| `CHANGELOG.md` | modified | Iteration 88 entries, including the re-import requirement for the new fields. |
| `scripts/verify-static.py` | modified | New iteration-88 invariants; existing markers realigned with `Wg`/`Masque` and the widened flow rule. |

## Key decisions

- **Structure beats the label, but the credential is never guessed.** A VMess profile is recognised
  by the fields VMess requires; a UUID is a UUID. A repaired link is an ordinary row, with a stable
  warning code. `ADR-0229`.
- **Stock sing-box first.** Xray only for unsafe uTLS, Vision-over-UDP443, TCP HTTP-header and mKCP;
  lx only for XHTTP and VLESS encryption. A node with two reasons goes to the engine that renders
  both. `ADR-0230`.
- **A field is stored where it changes the wire, not where a renderer happens to read it.** VLESS
  encryption affects the `!` badge and the flow rule, so it is a domain fact; ECH is bytes plus an
  enabled bit, and the engine chooses the envelope. `ADR-0231`, `ADR-0232`.
- **A transport no engine can run is fail-closed, never emulated.** The no-TLS VLESS subset with an
  Xray-only transport is preserved for export and marked unsupported with the reason. `ADR-0233`.
- **`server_ports` is the canonical port-hopping shape.** The link's `a-b` is translated at parse
  time; the renderers do not re-parse provider syntax. `ADR-0234`.
- **Protocol names are full words in the badge budget.** `MASQUEx!` is 8 cells and the protocol
  column is 9 (`TROJANlx!` is the widest), so the full name fits without a layout change; `Mx`
  would save five cells at the cost of a label a user has to decode. `ADR-0236`.
- **Old spellings are aliases, not migrations.** `wgx`, `mx` and `mu` are read forever; new writes
  are `wg` and `masque`. No stored row is lost or rewritten. `ADR-0236`.

**Deviation from the project guideline:** none. No commit or push was made; the working tree is
left for the maintainer's review.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo check --workspace --all-targets --locked` | passed | no errors |
| `cargo test -p neko-import` | passed | 269 tests |
| `cargo test -p neko-domain` | passed | 170 + 3 tests |
| `cargo test -p neko-store` | passed | 59 tests |
| `cargo test -p neko-tui` | passed | 405 tests |
| `cargo test -p neko-control` | passed | 196 + 16 + 6 + 19 + 2 + 11 + 7 tests |
| `cargo test -p neko-runtime --lib` | 515 passed, 4 failed | the four `zapret::lan_relay` failures are pre-existing in this environment (loopback publisher), unrelated to the import pipeline |
| `cargo test --workspace --locked` | same 4 failures | every other crate was run separately and passed |
| `cargo fmt --all -- --check` | passed | formatting clean |
| `rustup run 1.99.1 cargo clippy … -D warnings` | no new lints in iteration-88 code | the tree still carries pre-existing `map_unwrap_or`/`assert_is_empty` lints in `zapret`, `neko-platform` and older docs; none is in the changed paths' new code |
| `python3 scripts/verify-static.py` | passed | 296 checks, 0 failed, 1 known build-cache warning |
| corpus probe over `nodes_unique.txt` | passed | 478,566 / 501,755 parsed (95.38%), up from 467,221 (93.12%) |
| `python3 ~/.config/opencode/skills/iterative-development/scripts/check_report.py docs/iteration_reports/nekotui-rs-iteration-88-report.md` | passed | report complete, no contradictions |

### Corpus measurement, before and after

Same snapshot (`nodes_unique.txt`, 501,755 unique links), same scratch probe built against
`neko-import` by path:

| Measure | Before (HEAD) | After |
|---|---|---|
| Parsed / imported | 467,221 (93.12%) | **478,566 (95.38%)** |
| Runtime-compatible (parsed minus `Unsupported`) | 467,217 | **472,280 (94.12%)** |
| `ss://` VMess envelope repaired | 0 | 9,389 |
| VMess envelope repairs (query/percent/token) | 0 | 8 |
| Scheme-mislabel repairs (UUID → VLESS, prefixes) | 36,204 | 37,758 |
| VLESS encryption stored | 0 | 1,048 |
| ECH stored (valid list) | 0 | 38 |
| Hysteria2/Hysteria `server_ports` | 0 | 156 |
| XHTTP `extra` stored | 0 | 1,756 |
| Xray-only transports imported (TCP HTTP-header + mKCP) | 0 | 7,139 |
| …of those marked runtime-incompatible | 0 | 6,282 |
| …of those runnable on Xray | 0 | 857 |
| `hysteria://` v1 nodes | 0 | 74 |
| `http(s)://` proxy nodes | 0 | 13 |

The 6,282 marked nodes are still imported for export: they are no-TLS, no-encryption VLESS nodes
with an Xray-only transport, which Xray 26 refuses and neither sing-box build implements
(`ADR-0233`). Excluding them, runnable coverage is **94.12%**, still above the 93.12% baseline.

**Pre-existing errors** (exist at HEAD):
- The four `zapret::lan_relay` runtime tests fail on this machine (loopback publisher); they do not
  touch the import pipeline and were failing before the iteration.
- Clippy finds pre-existing style lints outside the iteration's new code; none was introduced here.

**Fixed errors and their regression tests** (test failed before the fix):
- `ss://` payloads carrying a VMess profile were decoded as a Shadowsocks credential and failed as
  non-UTF-8 — `an_ss_envelope_carrying_a_vmess_profile_is_parsed_as_vmess`.
- A no-query `ss://<uuid>@host` was refused — `an_ss_label_with_a_uuid_credential_is_a_vless_link_even_without_a_query`.
- TCP HTTP-header was mapped to HTTP/2 — `a_tcp_http_header_is_raw_tcp_with_an_http_header_not_h2`
  and the fail-closed renderer tests.
- Legacy `mx`/`mu` rows would be rejected by the new name — `a_legacy_mx_or_mu_spec_still_reads_as_masque`
  and `the_warp_protocol_spellings_round_trip`.

## Commands

```bash
cargo check --workspace --all-targets --locked
cargo test -p neko-import
cargo test -p neko-domain
cargo test -p neko-store
cargo test -p neko-tui
cargo test -p neko-control
cargo test -p neko-runtime --lib
cargo fmt --all -- --check
python3 scripts/verify-static.py
python3 ~/.config/opencode/skills/iterative-development/scripts/check_report.py \
  docs/iteration_reports/nekotui-rs-iteration-88-report.md
```

**Manual verification:**
1. Import the corpus or a real subscription and open the import report: the `ss://` VMess block is
   counted as VMess, not as skipped Shadowsocks.
2. Open a MASQUE WARP row: its badge reads `MASQUEx`; open a WG row and it reads `WGx`.
3. Start a VMESS MASQUE registration written by an older build: it lists, tests and connects
   unchanged, and a new registration is stored as `masque`.
4. Check a VLESS link with `encryption=mlkem768x25519plus…`: the `!` is absent and the row says
   `VLESSlx`.
5. Check an ECH node: the details/config render as an ECH block for sing-box/lx and Base64 for Xray.
6. Connect a Hysteria2 node with `mport`: the outbound carries `server_ports` and `hop_interval`.
7. Connect an Xray TCP HTTP-header node: the config uses `rawSettings.header.type = http`, not H2.
8. Connect a Hysteria v1 or HTTP proxy node: stock sing-box starts it, and a cleartext HTTP proxy
   wears `!`.

## Not done and limitations

none

## Notes for the next iteration

- **A re-import is required for the new fields on old rows.** `encryption`, `ech`,
  `server_ports`/`hop_interval` and XHTTP `extra` are new model fields. Rows imported before this
  iteration behave as before until their subscription is refreshed; this is stated in the CHANGELOG.
- **The 6,282 runtime-incompatible nodes are imported but not runnable.** They are the no-TLS,
  no-encryption VLESS subset with an Xray-only transport; they are preserved for export and marked
  with the reason. A future engine that implements the transport or relaxes the VLESS rule would
  make them runnable, and the marker is where that change is visible.
- **Most ECH values in the corpus are invalid.** 38 stored lists out of 752 raw `ech` keys; the rest
  are dropped with `warn_ech_invalid`. `ech=true` without a list remains valid.
- **No live reachability claim.** The snapshot is ~2.5 months old at the time of the iteration; the
  support claims rest on the pinned engines' offline validators, as the research report states.
- **The chained-result mark is `⇉` at the end.** It replaced `[C]` (one cell instead of four) after a
  leading `↠` was tried and reverted: the same cell already carries `↓`/`↑`, so a third arrow read as
  a line of dashes. A short `⇶` trial was replaced by `⇉` for its wider font coverage. `⇉` is still
  narrower than `[C]`; `table::chain_marker` names reverting to `[C]` if a terminal shows a fallback
  box. The stored bit is untouched (`ADR-0133`); no old document was rewritten for this.
- The `repair_vmess_payload_envelope` count is small (8) because most of the 571 links the research
  measured as "VMess envelope defects" overlap the `ss://` block or already parsed; the recovery is
  counted once, under the envelope that actually failed.
- `MASQUEx!` leaves one cell unused in the protocol column. If a future protocol needs 10 cells,
  that is the column to widen, and the badge test already names the widest shape.
- The `Mu` chain-block variant in `neko-domain/src/chain.rs` is a historical chain-support reason,
  not a node label; it was left in place because the chain table's vocabulary is its own.
