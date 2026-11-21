# Working document: iteration 79 — XHTTP has an engine, and it is the one that accepts it

> Document status: complete (all plan items verified; changes left uncommitted)
> Started: 2026-11-21 · Last updated: 2026-11-21
> This is the iteration's memory. After context compaction, re-read it in full and compare it with
> `git status`. It describes the real state of the working tree, not intentions.

## 1. Task

The maintainer's message:

1. **Re-assess the XHTTP → `sing-box-lx` move before doing it**, and proceed if it is the reliable
   choice. The answers already given stand:
   * all XHTTP nodes run on `sing-box-lx` instead of Xray;
   * non-XHTTP Xray-only nodes move where lx accepts them;
   * the badge and existing rows follow **per-row capability**, and only rows Xray cannot render are
     migrated.
2. **Assess WARP's two transports (`WGx`, `Mx`/`Mu`) on lx as well** — "maybe it is worth moving
   here too". Check the engines' sources (`~/Dev/Xray-core`, `~/Dev/sing-box-lx`) and run experiments
   on live database nodes.
3. **Mark a node with no encryption at all.** The maintainer asked for a glance that separates a node
   that encrypts from one that does not, so a user knows where to be careful: `!` at the **end of the
   table's protocol badge** for plain VLESS, a bare SOCKS proxy, a VMess/Shadowsocks outbound with
   its crypto off — regardless of which engine renders it, and "as simple as possible" in the
   renderer, the database and the development story (`ADR-0214`).

Non-goals: no commit unless asked; no second engine migration without evidence.

## 2. Initial repository state

- Branch `main` at `6fe9026` ("feat: iteration 78 — AmneziaWG has an engine, and an Xray AUX has a
  chain"), version `0.1.78`, working tree clean.
- The live database copy from iteration 78 is `tmp/iter78/db.sqlite3` (273 MB, 1 729 servers, schema
  25). It is the only copy with `spec_json`; `~/.local/share/nekotui/nekotui.db` is a **pre-`spec_json`
  legacy database** (1 026 XHTTP rows there too, but no specs) and is read-only for census only.
- Engines on the stand: `target/nekotui-tools/bin/{sing-box,sing-box-lx,xray}`; lx is
  `1.14.4-lx.35`, Xray `26.10.31`, sing-box `1.14.4`.

## 3. Re-assessment: how much does XHTTP → lx help

### The population, measured on the live copy

| Stored engine | Transport | TLS mode | Rows |
|---|---|---|---:|
| `xray` | `xhttp` | TLS | 447 |
| `xray` | `xhttp` | REALITY | 271 |
| `xray` | `xhttp` | **disabled** | **281** |
| `xray` | `xhttp` (VMess) | TLS / disabled | 22 / 3 |
| `xray` | other | — | 133 |

- **1 026** XHTTP rows are stored on Xray. Xray 26.10.31 **cannot start** the 281 VLESS rows without
  TLS: `vless without TLS or other encryption is prohibited…` (reproduced on the pinned binary with a
  minimal config, `tmp/iter79/x1.json`). Those 281 rows are the whole `vless|xhttp|disabled` class.
- `sing-box-lx check` accepts the same outbound. Live end-to-end against an **Xray 26.10.31 XHTTP
  server** (the reference implementation):
  * h2c (no TLS): `204` in `0.51 s` through a local Xray VLESS/XHTTP inbound;
  * TLS + XHTTP (`stream-one`): `204` in `0.22 s`;
  * REALITY + XHTTP (`chrome`, `firefox`, `safari`): `204` on all three.
  The same three server configs are exactly what the failing rows point at.
- The Xray-refused class is not a transport preference: it is an engine refusal. On Xray those rows
  have **no possible configuration**; on lx they have the ordinary one.
- The remaining 745 XHTTP rows already work on Xray. Moving them is a behaviour change without a
  measured defect, so the per-row rule keeps them.

**Conclusion: yes, the move is worth it, and it is a strict improvement for 281 rows.** It is not a
rewrite of the working XHTTP population: stored `xray` rows Xray can still render keep Xray.

### What "all XHTTP → lx" means in practice

- `required_backend()` returns `SingBoxLx` for every XHTTP transport, so a **new import** lands on lx
  and shows the `l` badge.
- `sidecar_job_for` reads the **stored** backend, so an existing `xray` row keeps Xray and its `x`
  badge until a migration says otherwise.
- The migration flips only what Xray refuses (the 281 no-TLS VLESS rows) and any stale row whose
  stored engine cannot render its own spec. Nothing else changes engine.

## 4. Re-assessment: WARP on lx

### Source findings

- lx `wireguard` **endpoint** carries `private_key`, `address`, `mtu`, `peers[].reserved`,
  `peers[].pre_shared_key`, `peers[].persistent_keepalive_interval`, and the full AWG set
  `jc/jmin/jmax`, `s1…s4`, `h1…h4`, `i1…i5` (`option/wireguard.go`, `option/wireguard_awg.go`). The
  WARP decoy (`WarpDecoy`) is an AmneziaWG I-chain plus junk: `chain[i]` → `i{N}`, `jc`/`jmin`/`jmax`
  stay as they are. The current Xray renderer sends the same bytes as `finalmask.udp[noise]`.
- lx `masque` outbound carries `private_key` (SEC1, which is what registration writes), `public_key`
  (base64 **DER**, while the account stores PEM — the PEM body is already that base64), `ip`,
  `ipv6`, `mtu`, `profile: cloudflare`, `vhttp: h3|h2|auto`, `tls.server_name`. It pins the
  endpoint key exactly as Xray's `masqueSettings.warp` does (`transport/masque/profile.go`).
- Xray's source (`~/Dev/Xray-core`) confirms the two fields our account already holds: `privateKey`
  is PKCS#8 **or** SEC1 (`parseWarpPrivateKey`), `publicKey` is PEM **or** base64 DER
  (`decodeWarpKey`), and `publicKey` is the **endpoint pin**, not the client key.

### Live experiment (live DB copy, `tmp/iter79/warp_probe.py`)

Rendered each stored WARP row twice — once for Xray (the current renderer's shape) and once for lx —
and fetched `https://www.gstatic.com/generate_204` through each SOCKS listener.

| Node | Transport | Xray | lx |
|---|---|---|---|
| wgx #0–#4 | WireGuard + decoy | 000 | 000 (accounts dead on both) |
| wgx #5 | WireGuard + decoy | 204 | 204 |
| wgx #6 | WireGuard + decoy | 000 | **204** |
| wgx #7 | WireGuard + decoy | 204 | 204 |
| mx #8 (SNI `yandex.ru`) | MASQUE h3 | 204 | 000 (`PROTOCOL_VIOLATION`) |
| mx #8 | MASQUE h2 | 204 | 204 |
| mu #9 | MASQUE h3 | 204 | 204 |
| mu #9 | MASQUE h2 | 204 | 204 |

- lx's `i1…i5`/`jc` and `reserved` produce a working WARP WireGuard tunnel on every live account
  that Xray can also carry, plus one Xray could not in this run.
- lx's `vhttp: auto` is designed exactly for the h3 `PROTOCOL_VIOLATION` seen on #8: it falls back to
  h2 within 3 s and remembers the working mode. A fixed `h3` (what the experiment forced) is not the
  production shape.
- **Assessment: feasible and not worse**, but the reliability gain for the working rows is zero; the
  gain is consolidation (one tunnel engine, native decoy, idle-suspend) and one row in this sample.
  That is a separate behavioural change to a subsystem measured around Xray's variant/SNI/probe
  machine (`ADR-0154`). It is **not folded into iteration 79**; the evidence and the mapping are
  recorded here and in the report as the starting point for a dedicated iteration.

## 5. Work plan

| # | Item | Acceptance criterion | State |
|---|---|---|---|
| X1 | Classifier | `required_backend()` = `SingBoxLx` for every XHTTP transport; Xray remains for vision-udp443 and the three lx-absent fingerprints | [x] — `neko-domain/src/server.rs` + tests |
| X2 | lx node renderer | reuse the sing-box outbound builder with XHTTP enabled; `sidecar::lx::render` produces a SOCKS-listener config | [x] — `compiler::lx_sidecar_config`, `sidecar/lx.rs` |
| X3 | Sidecar job | `SidecarJob::Lx`; engine `sing_box_lx`; admitted on its listener like the Xray AUX | [x] — `sidecar/mod.rs`, `warp::up_single` |
| X4 | Stored backend | `sidecar_job_for`/`ensure_sidecar_for` read the stored `required_backend`; a compatibility row keeps Xray | [x] — all four callers, `ADR-0213` |
| X5 | Migration | schema 26 data step flips only Xray-unrenderable rows and stale `sing_box`+lx rows; idempotent | [x] — `0026_*.sql`, `apply_xhttp_backend_migration`; live: 281 moved, 745 kept |
| X6 | Tester | chooses lx for a `SingBoxLx` spec when no sidecar port is supplied | [x] — `run_lx`, `ServerTester::new(sing_box_lx)` |
| X7 | Live proof | the 281-row class renders, starts and measures on lx; TLS/REALITY parity stays on Xray | [x] — 244 ms through the product path, chain 204 |
| X8 | Docs/gates | ADR-0213, ADR-0212 accepted, ADR-0023 addendum, ADR-0214, CHANGELOG, README, report, static checks | [x] — version 0.1.79; 271 static checks |
| W1 | WARP assessment | source review + live comparison of `WGx`/`Mx`/`Mu` on both engines | [x] — §4; not implemented |
| E1 | Encryption predicate | `ServerSpec::is_encrypted()` is the one answer; VLESS-no-TLS, SOCKS, VMess `none`/`zero`, SS `none`, TLS-less Trojan/Hy2/TUIC/Naive/AnyTLS are unencrypted | [x] — `neko-domain/src/server.rs` + 1 test covering every arm |
| E2 | Derived bit | schema 27 `servers.unencrypted`, backfilled from `spec_json` in Rust; every spec-writing path keeps it in step; `SUMMARY_COLUMNS` grows by one integer | [x] — `0027_*.sql`, `apply_encryption_flag_migration`, insert/update + WARP upserts |
| E3 | Badge | lx suffix is `lx` (not `l`), Xray stays `x`; `!` last (`VLESSlx!`, `SOCKS!`); `WGx`/`Mx`/`Mu` stay the WireGuard/MASQUE-over-Xray pairs and are never suffixed; protocol column 7 → 9 | [x] — `table::protocol_badge` + two tests; 100k contract unchanged |

## 6. Decisions, risks, must-not-break

- **Decision:** the engine is a stored property. The classifier answers for new imports; the stored
  `runtime_backend` answers for existing rows (`ADR-0213`).
- **Decision:** only rows Xray refuses move. 281 rows gain a working engine; 745 working rows do not
  change.
- **Decision:** WARP stays on Xray in 79; the lx mapping and live evidence are recorded for its own
  iteration.
- **Decision:** the `!` mark is a **stored derived bit**, not a spec read in the table. The list
  query must not carry `spec_json` (it is excluded for the 100k budget), so `is_encrypted()` runs once
  when a spec is written and once in the schema-27 backfill (`ADR-0214`). Authentication is not
  encryption: a SOCKS username/password still earns the mark.
- **Risk:** `sing-box-lx` becomes load-bearing for new XHTTP traffic. It is a pinned fork already in
  the bundle; the compatibility row keeps every working existing row on the reference engine.
- **Must not break:** stock sing-box still refuses XHTTP (the compiler's guard stays, only the lx
  path may bypass it); Xray-required `vision-udp443`/`unsafe` rows still get the Xray sidecar; AWG and
  WARP jobs are unchanged.

## 7. Open questions

- None blocking. `allowInsecure`/legacy HTTP were named in the user's question, but the current
  classifier does not send either to Xray; both already run on stock sing-box, which accepts them.
  Nothing to move, and the report says so.

## 8. Verification log

| Date and time | Command | Result | Notes |
|---|---|---|---|
| 2026-11-21 | `xray run -test -c tmp/iter79/x1.json` (VLESS, no TLS) | failed as predicted | `vless without TLS or other encryption is prohibited` |
| 2026-11-21 | `xray run -test -c tmp/iter79/x2.json` (VMess, XHTTP, no TLS) | accepted | the refusal is VLESS-specific |
| 2026-11-21 | `sing-box-lx check -c tmp/iter79/lx1.json` | accepted | one of the 281-row shapes |
| 2026-11-21 | lx → local Xray VLESS/XHTTP h2c server → `gstatic` | `204`, 0.51 s | end-to-end, no TLS |
| 2026-11-21 | lx → local Xray VLESS/XHTTP TLS server → `gstatic` | `204`, 0.22 s | `stream-one` |
| 2026-11-21 | lx → local Xray REALITY/XHTTP server, 3 fingerprints | `204` ×3 | chrome/firefox/safari |
| 2026-11-21 | WARP comparison, 10 live rows, both engines | see §4 | `tmp/iter79/warp_probe.py` |
| 2026-11-21 | `cargo test -p neko-store --lib migration_26…` | passed | the five shapes: broken→lx, TLS→xray, stale→sing-box, stale sing_box→lx, udp443→xray; idempotent |
| 2026-11-21 | migration on `tmp/iter79/db-mig.sqlite3` (live copy) | passed | `xray` 1 157→876, xray+XHTTP 1 026→745, lx 0→281, VLESS-no-TLS on xray 0; version 26 |
| 2026-11-21 | product path: local Xray 26 no-TLS XHTTP server → `sidecar::lx::render` → lx → tester | passed | `available`, 244 ms, no error; `lx check` accepts the rendered config |
| 2026-11-21 | lx sidecar with `detour` → stock sing-box `chain-in` → XHTTP node | passed | `204`, 0.22 s |
| 2026-11-21 | `cargo test -p neko-domain --lib only_a_node_with_no_encryption_is_marked` | passed | plain VLESS, VMess auto/`none`+TLS, SS `none`, SOCKS auth, WGx/`Mx`/`Mu` |
| 2026-11-21 | migration on the live copy (`tmp/iter79/db-schema27.sqlite3`, 1 729 rows, schema 24 → 27) | passed | backends `sing_box` 572 / `sing_box_lx` 281 / `xray` 876; `unencrypted` 1 = **312**, all VLESS (281 lx + 31 stock); zero VLESS-no-TLS left on Xray |
| 2026-11-21 | `cargo test -p neko-control --lib warp` | passed | a lost port is retried while attempts remain, every other failure is not |
| 2026-11-21 | `cargo test --workspace` | 4 known failures | only `zapret::lan_relay` (`127.0.0.2: Can't assign requested address`); the `ports::tests::a_reserved_port_is_skipped` parallel flake appeared once and passes alone |
| 2026-11-21 | `python3 scripts/verify-static.py` | passed | 271 checks, 0 failed (adds the ADR-0214 trio and the WARP-pair badge rule) |

## 9. Step log

- 2026-11-21 — census on the live copy; Xray/lx capability experiments; WARP source review and live
  comparison.
- 2026-11-21 — classifier, lx renderer, sidecar job, stored-backend plumbing, schema 26 repair,
  tester path, tests, live proof, docs and static checks.
- 2026-11-21 — the `!` mark (predicate, schema 27, badge, tests, ADR-0214); `get_server`'s trailing
  column indices follow the summary's new length.
- 2026-11-21 — live report: a stored-Xray XHTTP node read `error` on its first chained latency test
  and passed a later one. The logs show its sidecar `starting` with no `up` line and no engine
  stderr: the port was taken between the sweep's `bind(0)` and the sidecar's own bind (`PortBusy`).
  `up_single` now retries that one case on a fresh port; the sweep's own test-proxy path already
  retried readiness. Next: iteration report.
- 2026-11-21 — live report: chain-mode sweeps filled the log with `chain-in` per-connection lines.
  A `warn` level for chained plans was tried and reverted at the maintainer's request: the panel
  went quiet and looked broken, so the Primary/AUX slots keep the rich `info` log. Next: iteration
  report.
