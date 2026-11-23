# Working document: iteration 88 — the importer repairs a mislabelled link and keeps the features the engines can run

> Document status: in progress
> Started: 2026-11-23 · Last updated: 2026-11-23

## 1. Task

Implement the repairs and feature additions identified in
`tmp/protocol-coverage-2026-11/research-report.ru.md` (English original `research-report.md`), with
the product preference stated by the maintainer: **stock sing-box first, then Xray or `sing-box-lx`
only when the node's own fields require it**. A link that can be recovered by repairing its envelope
must be recovered rather than refused; a link whose protocol is not implemented by any pinned engine
is still refused by name.

| # | Item | Expected result | Status | Evidence |
|---|---|---|---|---|
| 1 | `ss://` whose Base64 payload is a VMess JSON profile | parsed as VMess (recovery probe: 9,388 of 9,551) | done | `parse_ss` |
| 2 | `ss://<uuid>@host` without the Xray query | parsed as VLESS when the credential is a UUID | done | `repair_mislabeled_scheme` |
| 3 | `vmess://` payload followed by a query, percent-encoding or a display token | payload prefix decoded and parsed | done | `parse_vmess_payload` |
| 4 | Country/channel prefix glued to a known scheme | explicit prefix table rewrites the scheme | done | `repair_mislabeled_scheme` |
| 5 | Small normalizer repairs: `obfs=none`, `plugin=none`, truncated fingerprint, duplicated flow suffix, VMess `security` allowlist, TLS `host`→SNI | accepted where the engine accepts the canonical value | done | `normalize.rs` |
| 6 | VLESS `encryption=mlkem768x25519plus…` | preserved, rendered by lx (Xray when it is already the node's engine), counted as encrypted, Vision allowed where lx allows it | done | model, parser, compiler, ADR |
| 7 | ECH | preserved, PEM for sing-box/lx, Base64 for Xray; invalid value dropped with a warning | done | model, parser, compiler, ADR |
| 8 | Hysteria2 `mport` | typed `server_ports` + `hop_interval` and rendered | done | model, parser, compiler, ADR |
| 9 | Hysteria v1 (`hysteria://`) | first-class node kind on stock sing-box | done | model, parser, compiler, ADR |
| 10 | HTTP(S) proxy links | first-class node kind on stock sing-box; cleartext HTTP wears `!` | done | model, parser, compiler, ADR |
| 11 | Xray TCP HTTP-header transport | typed transport; Xray renders it; the no-TLS no-encryption VLESS subset is imported as runtime-incompatible instead of silently becoming HTTP/2 | done | model, parser, Xray compiler, ADR |
| 12 | mKCP transport | typed transport on Xray for the shapes Xray accepts | done | model, parser, Xray compiler, ADR |
| 13 | XHTTP `extra` | preserved and rendered where `sing-box-lx` has the typed fields; otherwise the documented defaults stand | done | model, parser, lx compiler |
| 14 | ADRs, CHANGELOG, working document, report, checks | one ADR per decision that changes a contract; old ADRs amended where their rule is widened | done | §7 |
| 15 | Chained tester results | `[C]` suffix replaced by `⇉` at the end; a leading `↠` was tried and reverted because the result cell already uses `↓`/`↑` | done | `table::chain_marker` |

## 2. Initial repository state

- `HEAD` is `031c9e7`; the working tree is clean, `main` is synced.
- Iterations 85–87 shipped the event-stream resync, unusable-link classification and the group-list
  cursor. The import pipeline is `crates/neko-import`; the canonical model is
  `crates/neko-domain/src/server.rs`; the two ordinary-node renderers are
  `crates/neko-runtime/src/singbox/compiler.rs` (stock + lx) and `crates/neko-runtime/src/xray/mod.rs`.
- The research artifacts are uncommitted under `tmp/protocol-coverage-2026-11/`; they are evidence,
  not product code.

## 3. Recon

### What the corpus says, and what the model cannot say today

- `ss://` is an envelope, not a protocol: 9,551 links carry a complete VMess JSON profile. The
  parser decodes the credential slot but never asks whether the decoded object is a profile.
- `ss://<uuid>@host` is a VLESS link whose query was lost; the current repair requires a transport
  and a security key, so 1,404 links fail only on the non-UTF8 credential.
- `vmess://` payloads arrive with a query (`?`), with `%`-escapes around the payload, and with a
  display token after it. All three are envelope defects, not credential defects.
- 78 scheme spellings in the corpus are a known scheme with a provider prefix. A suffix match alone
  is wrong (`less://` is `vless://`, not `ss://`), so the repair is an explicit table.
- VLESS `encryption` is a security layer the pinned stock sing-box does not parse and
  `sing-box-lx` does. The model has no field, so 804 links are stored as plain VLESS and cannot
  connect.
- ECH is dropped although both engines accept it, with different encodings.
- Hysteria2 `mport` is dropped; Hysteria v1 and HTTP proxy links are refused although stock
  sing-box implements both.
- Xray's `tcpSettings.header.type = http` is mapped to `Transport::Http`, which stock sing-box
  renders as *HTTP/2* — a different wire protocol. The map is silent apart from a warning.

### Engine facts measured for this iteration

`sing-box 1.14.4`, `sing-box-lx 1.14.4-lx.35`, `Xray 26.10.31`, all from
`dist/darwin-arm64/bin`:

- stock `sing-box check` accepts a `hysteria` outbound with `auth_str`, `obfs`, `up_mbps`,
  `down_mbps`, `server_ports`, `hop_interval` and a TLS block;
- stock `sing-box check` accepts Hysteria2 with `server_ports` and `hop_interval`;
- stock `sing-box check` accepts an `http` outbound with Basic credentials and an optional TLS block;
- stock `sing-box check` accepts `tls.ech` with an `ECH CONFIGS` PEM block;
- `sing-box-lx check` accepts a VLESS outbound with `encryption=mlkem768x25519plus.random.0rtt.<key>`
  and rejects it without a key; stock `sing-box` rejects the field outright;
- Xray accepts VLESS `encryption` (including the no-TLS shape), ECH via `echConfigList`, a raw
  TCP transport with `header.type = http`, and a `kcp` transport with every header type in the
  corpus (`none`, `srtp`, `utp`, `wechat-video`, `dtls`, `wireguard`, `dns`);
- Xray still refuses VLESS without TLS **or another encryption layer**;
- `sing-box-lx` has no `xhttp.extra` object; its XHTTP fields are flat snake_case
  (`x_padding_bytes`, `sc_max_each_post_bytes`, `no_grpc_header`, `xmux`). The corpus `extra`
  object is richer than the fields the binary exposes, so an unrepresentable `extra` is dropped
  and the documented defaults stand.

## 4. Work plan

- [x] Step 1 — canonical model: VLESS encryption, ECH, `disable_sni`, Hysteria2 ports, Hysteria v1,
  HTTP proxy, TCP HTTP-header and mKCP transports; update every constructor.
- [x] Step 2 — parser repairs and the prefix table.
- [x] Step 3 — normalizer policy and the new protocol/transport validation.
- [x] Step 4 — export and dedupe keys.
- [x] Step 5 — stock/lx sing-box renderer and the Xray renderer.
- [x] Step 6 — store and TUI badges/colours.
- [x] Step 7 — tests for every repair and every new field.
- [x] Step 8 — ADRs, CHANGELOG, static verifier, workspace checks and the iteration report.

## 5. Decisions

- **Decision:** the importer trusts structure over the scheme label when the structure is
  unambiguous (UUID credential with query fields; Base64 JSON profile in an `ss://` envelope).
  It never guesses a credential. `ADR-0229`.
- **Decision:** a provider prefix is repaired only through an explicit table; the table is also
  what keeps `less://` from becoming `ss://`. `ADR-0229`.
- **Decision:** stock sing-box is the default engine. Xray is selected only for a feature stock
  cannot express (unsafe uTLS, Vision-over-UDP443, TCP HTTP-header, mKCP); lx only for XHTTP and
  VLESS encryption. `ADR-0230`.
- **Decision:** VLESS `encryption` is a security layer. It makes the `!` badge false and it makes
  `xtls-rprx-vision` legal on raw TCP and XHTTP, as lx documents. `ADR-0231` (amends `ADR-0214`,
  `ADR-0226`).
- **Decision:** ECH is stored as the raw `ECHConfigList` plus an "enabled without a list" bit; the
  renderer chooses PEM or Base64. An unparseable value is dropped with a warning, not a refusal.
  `ADR-0232`.
- **Decision:** Xray-only transports are typed, not emulated. A transport no pinned engine can
  run together with the node's security layer is stored as runtime-incompatible with the reason,
  never silently mapped to a different transport. `ADR-0233`.
- **Decision:** Hysteria2 port hopping is `server_ports` in the canonical model; the link's
  `a-b` range is translated to `a:b` at parse time. `ADR-0234`.
- **Decision:** Hysteria v1 and HTTP proxy are first-class node kinds, built by stock sing-box.
  `ADR-0235`.
- **Decision:** the WARP protocols are `Wg` and `Masque`. `x` is the engine suffix the badge
  composes (`WGx`, `MASQUEx`); `Mx`/`Mu` were two spellings of one MASQUE-through-Xray kind and are
  aliases now. The serialized spellings `wgx`, `mx` and `mu` remain readable, so no saved row is
  lost. `MASQUEx` is 7 cells and `MASQUEx!` is 8, inside the current 9-cell protocol column whose
  widest badge is `TROJANlx!`; the full name costs no layout change. `ADR-0236`.
- **Decision:** the chained-result mark is the one-cell `⇉` at the end of the cell. It replaces the
  four-cell `[C]` without moving into the numbers; a leading `↠` was tried and rejected because the
  cell already carries `↓`/`↑`, and a short `⇶` trial was replaced by `⇉` for its wider font
  coverage. `⇉` still has narrower coverage than `[C]`, so the comment names reverting to `[C]` if a
  terminal shows a fallback box. The stored bit and its applier are unchanged (`ADR-0133`), so no new
  ADR is needed.
- **Risk:** new model fields are dropped by older rows. A subscription must be re-imported for
  `encryption`, `ech`, `mport` and XHTTP `extra` to appear; this is stated in the report and
  CHANGELOG.
- **Risk:** `server_ports` enumerates ranges. A 35,000-port range is accepted by the engine but
  costs memory per outbound; the normalizer warns above 8,192 ports rather than refusing a valid
  link.
- **Housekeeping:** the workspace version moves to `0.1.88`. The project's scheme is
  `0.1.<iteration>`; iterations 83–87 shipped without bumping it, so this is one catch-up rather
  than five separate releases. The lock file is regenerated with the same version.
- **Must not break:** the canonical URI round-trip, dedupe identity, the `!` badge for genuinely
  unencrypted rows, the Xray fallback for unsafe uTLS and Vision-over-UDP443, and the refusal of
  SSR/MTProto/Mieru/Juicity by name.

## 6. Verification log

| Command | Result |
|---|---|
| `cargo check --workspace --all-targets --locked` | passed |
| `cargo test -p neko-import` | passed (269 tests) |
| `cargo test -p neko-domain` | passed (170 + 3) |
| `cargo test -p neko-runtime --lib` | 515 passed, 4 pre-existing `zapret::lan_relay` failures (environment, unchanged at HEAD) |
| `cargo test -p neko-store` | passed (59) |
| `cargo test -p neko-tui` | passed (405) |
| `cargo test -p neko-control` | passed (196 + 16 + 6 + 19 + 2 + 11 + 7) |
| `cargo test --workspace --locked` | same 4 pre-existing `zapret::lan_relay` failures; every other crate under the workspace passed separately |
| `cargo fmt --all -- --check` | passed |
| `rustup run 1.99.1 cargo clippy … -D warnings` | no new lints in iteration-88 code; the tree still carries pre-existing `map_unwrap_or`/`assert_is_empty` lints in `zapret`, `neko-platform` and older docs |
| `python3 scripts/verify-static.py` | 296 passed, 0 failed, 1 known build-cache warning |
| corpus probe over `nodes_unique.txt` | **478,566 / 501,755 parsed (95.38%)**, up from 467,221 (93.12%); see §7 |
| `check_report.py` | passed |

### 6.1 Corpus probe, before and after

The same scratch probe (`neko-corpus-probe`, built against `neko-import` by path) over the same
501,755-line snapshot:

| Measure | Before (HEAD) | After | Delta |
|---|---|---|---|
| Parsed / imported | 467,221 (93.12%) | 478,566 (95.38%) | **+11,345** |
| Runtime-compatible (parsed minus `Unsupported`) | 467,217 | 472,280 (94.12%) | +5,063 |
| `ss://` VMess envelope repaired | 0 | 9,389 | +9,389 |
| VMess envelope repairs (query/percent/token) | 0 | 8 | +8 |
| Scheme-mislabel repairs (UUID → VLESS, provider prefixes) | 36,204 | 37,758 | +1,554 |
| VLESS encryption stored | 0 | 1,048 | +1,048 |
| ECH stored (valid list) | 0 | 38 | +38 |
| Hysteria2/Hysteria `server_ports` | 0 | 156 | +156 |
| XHTTP `extra` stored | 0 | 1,756 | +1,756 |
| Xray-only transports imported (TCP HTTP-header + mKCP) | 0 | 7,139 | +7,139 |
| …of those marked runtime-incompatible | 0 | 6,282 | +6,282 |
| …of those runnable on Xray | 0 | 857 | +857 |
| `hysteria://` v1 nodes | 0 | 74 | +74 |
| `http(s)://` proxy nodes | 0 | 13 | +13 |

The 6,282 marked nodes are still imported for export: they are the no-TLS, no-encryption VLESS
subset with an Xray-only transport, which Xray 26 refuses and neither sing-box build implements
(`ADR-0233`). Excluding them, runnable coverage is 94.12%, still above the 93.12% baseline.

## 7. Remaining work

- Commit and push only on the maintainer's explicit request; the working tree is otherwise complete.
- Optional follow-up: re-import existing subscriptions so `encryption`, `ech`, `server_ports` and
  XHTTP `extra` appear on old rows. New imports carry them; old rows behave as before until then.
