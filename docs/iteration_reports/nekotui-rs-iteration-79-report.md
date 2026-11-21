# Iteration 79 report: XHTTP has an engine that accepts it, and the table says what is unencrypted

**Project:** nekoray_tui4_rust · **Date:** 2026-11-21 · **Version:** 0.1.79 · **Working document:**
`docs/working/nekotui-rs-iteration-79-working.md`

## Status

**SUCCESS**

An XHTTP node now runs on `sing-box-lx`. That is the only engine in the bundle that can start the
shape most catalogues publish: stock `sing-box` has never had XHTTP, and Xray 26.10.31 refuses
VLESS without TLS with `vless without TLS or other encryption is prohibited`. On the live catalogue
that refusal covered **281 rows** that no configuration could start; after the schema-26 repair they
run on lx, and **zero** VLESS rows remain on Xray without TLS.

The engine is a **stored** property, not a render-time derivation. A new XHTTP import is classified
as `sing_box_lx` and shows `l`; an existing row keeps whatever engine it already had as long as that
engine can render its spec. The repair moves only the rows no engine can render, so the 745 working
TLS/REALITY XHTTP rows were not touched. There is no silent fallback: a row that fails its stored
engine fails with the engine's own message.

The table also answers a second question the maintainer asked for: whether a node has **any**
encryption at all. `ServerSpec::is_encrypted()` is the one predicate; schema 27 stores the derived
bit, and the badge shows `!` after the engine suffix — `VLESSlx!`, `SOCKS!` — so a plain node is
visible at a glance without the table ever reading a spec.

WARP was assessed for the same move and stays on Xray. The lx mapping is feasible and was measured
live, but for the working accounts the gain is consolidation, not reliability; moving it is a
behavioural change to a subsystem built around Xray's variant/SNI/probe machine, and it is recorded
for a dedicated iteration rather than folded in here.

## What was done

### XHTTP → `sing-box-lx` (`ADR-0212`, `ADR-0213`)

- **Classifier.** `ServerSpec::required_backend()` answers `SingBoxLx` for **every** XHTTP transport.
  The Xray-only *features* still outrank the transport: `xtls-rprx-vision-udp443` and the `unsafe`,
  `randomizednoalpn` and `hello*` ClientHello presets keep Xray, because lx cannot express them.
  Everything else that needs Xray was already on stock sing-box and lx accepts it too.
- **Renderer.** `compiler::outbound_with(spec, allow_xhttp)` is the stock sing-box outbound builder
  with the XHTTP arm enabled only for the lx path, so stock sing-box still refuses XHTTP and the
  guard that proves it is unchanged. `compiler::lx_sidecar_config(spec, port, hop)` wraps a node in a
  SOCKS listener, and `sidecar/lx.rs` is the renderer in front of it.
- **Sidecar job.** `SidecarJob::Lx` joins the seam with its own engine (`sing_box_lx`), its own
  label and its own rendering; it is admitted when its listener binds, exactly like the Xray AUX
  (`ADR-0211`), so the process that starts is not the process that gets blamed.
- **Stored backend.** `sidecar_job_for(spec, stored_backend, is_primary)` and `ensure_sidecar_for`
  take the row's `runtime_backend` with the spec, and all four call sites plus `ensure_node_sidecar`
  pass it. A Primary on lx is bridged by the same path AWG uses. `up_single` admits `Xray | Lx`.
- **Migration 26.** `apply_xhttp_backend_migration` walks `servers` and changes a backend only in two
  cases: a stored `sing_box` row the classifier now sends to lx, and a stored `xray` row that
  `!spec.xray_can_render()` (VLESS with `TlsMode::Disabled`). It is data, not schema — `0025`
  already admitted the value — and it is idempotent because it re-reads the spec and writes only
  rows that still fail their stored engine.
- **Tester.** `ServerTester` takes `sing_box_lx: Option<SidecarInfo>` and `run_lx` starts the lx
  sidecar and bridges it through `synthetic_socks_spec`, so a direct measurement and the application
  path end at the same listener.

### A sidecar that loses its port is restarted, not failed

- **A live report:** a stored-Xray XHTTP node read `error` on its first chained latency test while
  most of its neighbours passed, and a later test of the same node worked. The file log showed the
  sidecar `starting` with no `up` line and no engine output at all, which is the signature of
  `PortBusy`: the port is chosen with `bind(0)` and released, and a 32-wide sweep reserves its own
  loopback ports in that window. `up_single` now retries a start that lost its port on a fresh one
  (three attempts, each at `debug`); every other failure — a rejected config, a missing binary, a
  start that exits — is reported exactly as before and is not retried. The retry's policy is one
  function with a unit test, so a future change cannot make it swallow a real failure.

### The `!` mark (`ADR-0214`)

- **One predicate.** `ServerSpec::is_encrypted()` answers the wire question, not the authentication
  question. Unencrypted: VLESS without TLS/REALITY, SOCKS always (its username/password is cleartext
  auth), VMess with `security = none`/`zero` and no TLS, Shadowsocks with method `none`, and a
  TLS-less Trojan/Hysteria2/TUIC/Naive/AnyTLS. Never marked: WireGuard/AmneziaWG (Noise), MASQUE
  (TLS), Shadowsocks AEAD, VMess default crypto, anything with TLS.
- **One stored bit.** Schema 27 adds `servers.unencrypted` and `apply_encryption_flag_migration`
  backfills it from `spec_json` in Rust. `StoredServer::from_draft` derives it, the insert/update
  statements and the two WARP upserts carry it, and `SUMMARY_COLUMNS` grows by one integer. The list
  query still never selects `spec_json`, so the 100k-row contract is unchanged.
- **One badge rule.** `protocol_badge` appends `!` after the engine suffix and the protocol column
  is two cells wider (7 → 9) so the widest badge, `TROJANlx!`, is not truncated. The lx suffix is
  `lx` rather than `l`, and it is read from the **stored** backend: a row migration 26 moved reads
  `lx`; a row Xray can still render keeps `x`. `WGx` and `Mx` are not protocols but the pairs
  **WireGuard-over-Xray** and **MASQUE-over-Xray** (plus the read-only legacy `Mu`), so they are
  never suffixed: a legacy WARP row stored as `xray` does not print `WGxx`, and no WARP row claims
  an lx path the build does not have.
- **A fixed off-by-one.** `get_server` reads the spec and the three trailing columns after the
  summary; the new column moved every index by one, which the chain-slice suite caught as
  `Invalid column type Integer at index: 19, name: unencrypted`.

## Changed and new files

| File | Change |
|---|---|
| `crates/neko-domain/src/server.rs` | XHTTP → `SingBoxLx`; `xray_can_render()`, `is_encrypted()`, `ServerSummary.unencrypted`; tests for each arm |
| `crates/neko-runtime/src/singbox/compiler.rs` | `outbound_with(spec, allow_xhttp)`, XHTTP arm, `lx_sidecar_config` |
| `crates/neko-runtime/src/sidecar/lx.rs` | **new** — the lx ordinary-node renderer and its tests |
| `crates/neko-runtime/src/sidecar/mod.rs` | `SidecarJob::Lx`: engine, label, render, listener admission |
| `crates/neko-runtime/src/tester.rs` | `sing_box_lx`, `run_lx`, engine chosen from the stored backend |
| `crates/neko-runtime/src/coordinator.rs` | `RuntimeManager::spawn` takes the lx sidecar info |
| `crates/neko-control/src/app.rs` | stored-backend plumbing through `ensure_sidecar_for`/`ensure_node_sidecar`; `up_single` admits `Xray | Lx` |
| `crates/neko-control/src/warp.rs` | job selection by stored backend, lx bridge for a Primary, retry of a sidecar start that lost its port |
| `crates/neko-store/src/migrations.rs` | schema 26 data repair + schema 27 backfill and their test |
| `crates/neko-store/migrations/0026_xhttp_backend_repair.sql` | **new** — records the data step |
| `crates/neko-store/migrations/0027_server_unencrypted.sql` | **new** — the derived bit |
| `crates/neko-store/src/actor.rs` | `unencrypted` in `SUMMARY_COLUMNS`, `row_summary`, insert/update; spec indices shifted |
| `crates/neko-store/src/catalog.rs`, `src/warp.rs` | derive and persist `unencrypted` |
| `crates/neko-tui/src/table.rs` | `lx` suffix and `!` in `protocol_badge`, WARP-label exemption, column width 9, tests |
| `crates/neko-import/src/lib.rs`, `protocols/uri.rs` | import expectations for the new classifier |
| `crates/neko-control/tests/*.rs` | fixtures follow the new summary field and migration state |
| `scripts/verify-static.py` | lx ordinary-node check, parsed schema version, `check_unencrypted_mark` |
| `docs/adr/ADR-0212-*.md`, `ADR-0213-*.md`, `ADR-0214-*.md`, `ADR-0023-*.md` | decisions and the XHTTP addendum |
| `docs/working/nekotui-rs-iteration-79-working.md` | this iteration's memory |
| `CHANGELOG.md`, `README.md`, `Cargo.toml` | entry, badge description, version 0.1.79 |

## Key decisions

1. **A new import is classified by the spec; an existing row is rendered by its stored engine.**
   Three questions, three answers (`ADR-0213`): the classifier for new nodes, `runtime_backend` for
   existing ones, and a repair only when no engine can render the stored spec.
2. **The repair moves only what cannot run.** 281 rows gain a working engine; 745 working rows keep
   Xray and their `x` badge. A bulk move would be a behavioural change with no measured defect.
3. **"Xray cannot render it" is one measured predicate.** `xray_can_render()` is false only for
   VLESS with TLS disabled, reproduced with `xray run -test` on 26.10.31; the same config on VMess
   validates. It is a spec-level question because the refusal is the engine's, not the transport's.
4. **No render-time fallback.** A silent Xray→lx switch would make the badge and the log disagree
   with the database. A repair is a versioned database operation.
5. **The `!` mark is stored, not read from the spec.** `SUMMARY_COLUMNS` must not carry `spec_json`
   (100k budget), and the table renders summaries; the bit is derived once on write and once in the
   backfill, with `is_encrypted()` as the single classifier.
6. **The mark means "no encryption", not "no TLS".** SOCKS authentication is cleartext and does not
   remove the mark; Mask/Noise/AEAD tunnels are encrypted by construction and never carry it.
7. **WARP stays on Xray in this iteration.** `WarpDecoy.chain[i]` maps to lx's `i{N}`, `jc/jmin/jmax`
   map directly, and MASQUE needs SEC1 + a base64-DER public key; live results matched Xray on the
   working accounts. The gain is consolidation, and the WARP variant machine is built around Xray.

## Verification

- **The engine refusal, measured twice:** `xray run -test` rejects a minimal no-TLS VLESS outbound
  (`vless without TLS or other encryption is prohibited`) and accepts the same config on VMess.
- **lx accepts the moved class end to end:** no-TLS h2c answered `204` in 0.51 s, TLS `stream-one`
  `204` in 0.22 s, REALITY on chrome/firefox/safari `204` ×3, all against a local Xray 26 server.
- **The product path works:** the product's own `sidecar::lx::render` on a no-TLS XHTTP node,
  started, bridged and measured **available in 244 ms** with no error; the same node through a local
  `chain-in` answered `204`.
- **The live copy is repaired correctly:** a fresh copy of the 1 729-row catalogue migrated from
  schema 24 to 27 in one open — `sing_box` 572, `sing_box_lx` 281, `xray` 876, **zero** VLESS-no-TLS
  left on Xray, and `unencrypted = 1` on **312** rows (all VLESS: the 281 moved to lx and 31 non-XHTTP
  rows now on stock sing-box). The iteration-79 copy was also measured at 0.24 s for the step and a
  second run wrote nothing.
- **The migration test covers five shapes and their `!` bit:** broken→lx, TLS stays xray, stale
  no-TLS TCP→sing-box, stale sing-box→lx, `vision-udp443` stays xray; idempotent on a second run.
- **Domain tests cover every `is_encrypted` arm**, including VMess `none` with and without TLS, and
  a SOCKS row with credentials that must still be marked.
- **A lost port is retried and nothing else is:** `only_a_lost_port_is_retried_and_only_while_attempts_remain`
  covers `PortBusy` at every attempt plus four non-port failures that must not retry.
- **The badge tests pin the mapping:** `VLESSx`, `VLESSlx`, `VLESS`, `SOCKS!`, `VLESSlx!`, `AWGlx`,
  `TROJANlx!`, and `WGx`/`Mx`/`Mu` remaining the WireGuard/MASQUE-over-Xray pairs.
- **Static checks pass:** 271 checks, 0 failed, plus the one known hygiene warning about build caches.
- **The workspace test suite has only the four known failures:** `zapret::lan_relay` binds
  `127.0.0.2`, which this machine refuses (`Can't assign requested address`, os error 49).

## Commands

```bash
cargo fmt --all
cargo check --workspace --all-targets
cargo test --workspace
cargo test -p neko-store --lib migration_26_moves_only_the_rows_xray_cannot_render
python3 scripts/verify-static.py
xray run -test -c tmp/iter79/x1.json
sing-box-lx check -c tmp/iter79/lx1.json
python3 ~/.config/opencode/skills/iterative-development/scripts/check_report.py \
  docs/iteration_reports/nekotui-rs-iteration-79-report.md
```

## Not done and limitations

None.

### Limits of what the result can say

These are consequences of the design and of the scope the maintainer set, not unfinished work.

| Item | Reason | Evidence |
|---|---|---|
| WARP (`WGx`, `Mx`/`Mu`) still runs on Xray | Was an **assessment** request, not an implementation one; the gain for working rows is consolidation, and the WARP variant/SNI/probe machine is built around Xray | Working document §4; `ADR-0154` |
| The lx WARP mapping is written down but not compiled | `i1…i5`/`jc`, `peers[].reserved`, MASQUE SEC1 + base64-DER and `vhttp` are recorded for the dedicated iteration | Working document §4 |
| `!` does not distinguish "weak" from "none" | The ask was one glance at "no encryption at all"; grading ciphers would need a second policy and a second meaning in one cell | `ADR-0214` |
| A node whose stale engine cannot render it and was written after migration 26 still fails | No render-time fallback is deliberate; the failure names the engine | `ADR-0213` decision 5 |
| WARP lx MASQUE hit `PROTOCOL_VIOLATION` on one endpoint | h3-only endpoint vs auto negotiation; `vhttp:auto` is the recorded answer for the dedicated iteration | Working document §4 |

## Notes for the next iteration

- **Chain-mode logs are verbose on purpose.** A sweep dials `chain-in` twice per measured node and
  `find_process` logs a lookup for each, so four `INFO` lines per probe is expected. Raising the
  plan's level to `warn` was tried and reverted: the panel went quiet and looked like a dead
  runtime, and the maintainer asked for the rich log back. If the volume becomes a problem again,
  the lever is the **panel's** demotion (`is_runtime_chatter`, which keeps the file log intact), not
  the engine's level.
- **A WARP-on-lx iteration now has its evidence.** The decoy mapping, the key material and the live
  table are in the working document; the open questions are `vhttp:auto` on the h3 endpoint, the
  idle-suspend behaviour lx would give the WARP rows, and whether the variant/SNI/probe machine can
  be shared or must stay per-engine.
- **The four `zapret::lan_relay` failures are environmental and unchanged.** They bind `127.0.0.2`
  and the OS refuses it; the file was not touched here.
- **The clippy baseline is still not green** on the pinned toolchain for untouched files; this
  iteration's files report no new lints. A dedicated cleanup iteration should take it.
- **The `!` predicate is the extension point.** A new protocol adds one match arm to
  `is_encrypted()`; nothing in the store, the migration or the badge needs to know.
- **A no-TLS VLESS row is now the one shape whose engine is decided by a refusal, not a preference.**
  If the pinned Xray ever accepts it, `xray_can_render()` is the one function to revisit, and its
  next migration is written against the new measurement.
