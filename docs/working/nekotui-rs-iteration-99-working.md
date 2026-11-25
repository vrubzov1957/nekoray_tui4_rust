# Working document: iteration 99 — every runnable config reaches a backend, and the rest never enters the catalogue

> Document status: done (not committed — the maintainer restarts the packaged instance to verify)
> Started: 2026-11-25 · Last updated: 2026-11-25 18:20
> This is the iteration's memory. After context compaction, re-read it in full and compare it with `git status`. It must describe the real state of the working tree, not intentions.

## 1. Task

Reported on the live packaged instance (read-only): in the subscription group `All_Configs_Sub.txt`
(`01a0d8b1-48dd-7793-bcad-c62b150bb3bb`, revision 15,
some `vlessx` rows finished as **error** and some `vlesslx` rows were **skipped with an empty result**
(`unknown`) after a chain-mode sweep. Both outcomes are wrong unless the node itself is dead: a
config must reach the engine that can run it, and a config no engine can run must never be imported.

| # | Task item | Acceptance criterion (verifiable) | State | Evidence |
|---|---|---|---|---|
| 1 | Diagnose the 10 `vlessx` error rows and the 5 `vlesslx` skipped rows | Each row's stored spec, backend, engine command and outcome recorded | done | §4, `run2.log` / `run5-latency-socks.log` |
| 2 | Download the source subscription and compare raw line ↔ stored spec | Every difference named; no unexplained mutation | done | stored rows have TLS while the current raw lines carry `security=`; the group was imported from an older revision (revision 15, valid_count 12 636 = the scan's 12 636) |
| 3 | Engine capability matrix from the pinned sources | transport × engine table with source evidence | done | §4.1 |
| 4 | Route every runnable config to the optimal backend | `required_backend` and the renderers emit a config the engine accepts | done | lx: 5/5 `sing-box-lx check` pass; Xray: 10/10 sidecars start after the fix |
| 5 | Drop configs no backend can run at import/subscription update | import refuses with a named reason | done (already existed; re-verified) | 644 entries refused in the current file, §4.2 |
| 6 | Reproduce with the real binaries and add regression tests | test fails before the fix, passes after | done | 4 new/updated tests, §8 |
| 7 | Documentation: ADR, CHANGELOG, report | files exist; static checks pass | done | `ADR-0253`, `CHANGELOG.md`, `docs/iteration_reports/nekotui-rs-iteration-99-report.md` |

## 2. Initial repository state

- Branch `main`, commit `f80924b` (`fix: mieru — decode percent-encoded credentials and scan mierus:// candidates`).
- Working tree clean at start. One old stash (`WIP on main: 1a98ca2`, ADR-0106…0109) — untouched.
- Live packaged instance not disturbed; its DB and logs were read-only inputs.
- Backend sources: `sing-box` (`039d829d2`), `sing-box-lx` (`631919ff8`), `Xray-core` (`02cf0f60`).
- Pinned binaries in `target/nekotui-tools/bin/`: sing-box 1.14.4, sing-box-lx 1.14.4-lx.35, xray 26.10.31.

## 3. Code map

| File / module | Responsibility | What changed | What to verify |
|---|---|---|---|
| `crates/neko-runtime/src/singbox/compiler.rs` | stock/lx outbound builder, XHTTP `extra` | `xhttp_xmux` rewritten: lx's field names, ranges preserved, `cMaxLifetimeMs` dropped | `xhttp_xmux_is_rendered_in_the_spelling_lx_decodes`; `sing-box-lx check` accepts all 5 stored lx specs |
| `crates/neko-runtime/src/xray/mod.rs` | Xray outbound + stream settings | removed the `allowInsecure` refusal; the key is simply not written | `an_insecure_xray_node_renders_with_verification_on_and_without_the_removed_key`; 10 sidecars start |
| `crates/neko-runtime/src/tester.rs` | probe client, latency/speed tiers | `proxy_client` speaks `socks5h` to the test inbound instead of HTTP | `a_proxy_that_answers_502_is_not_a_reachable_node` (returned `Ok(1)` before the fix) |
| `crates/neko-import/src/protocols/uri.rs` | URI parse, scheme probe | byte-prefix scheme check instead of `raw[..9]` | `a_line_that_starts_with_a_multibyte_character_is_refused_not_panicked` (panicked before) |
| `crates/neko-domain/src/server.rs` | `RequiredBackend` | unchanged — the matrix confirmed the routing was right | — |

## 4. Hypotheses and checks

| # | Hypothesis about the cause | How to check | Result | Conclusion |
|---|---|---|---|---|
| H1 | `tcp_http_header` with no TLS is wrongly routed to Xray | read `Xray-core/infra/conf/xray.go:238-262`; scan the corpus | 644 such entries are already refused at import; the 10 reported rows have TLS | **not the cause** |
| H2 | The 10 error rows are dead servers | run the stored specs through `ServerTester` with the pinned binaries | all 10 failed in < 1 ms at the **renderer**, before any dial: `TLS certificate verification cannot be disabled on the pinned Xray` | **renderer refusal, confirmed** |
| H3 | The 5 XHTTP rows never reach the tester | render with `sidecar::lx::render`, run `sing-box-lx check` | `FATAL decode config: xmux.c_max_lifetime_ms: json: unknown field`; the app's sidecar start fails and `ExternalProcessFailed` keeps the previous verdict = `unknown` | **renderer defect, confirmed** |
| H4 | A dead node can measure as `reachable` | reproduce with the real binaries | the relaxed tier speaks HTTP to `mixed`; sing-box answers the failed upstream with a local 502, which the tier counts; all 10 Xray rows reported ~2 011 ms | **false positive, confirmed** |
| H5 | Some corpus shape has no engine at all | full import scan (§4.2) | only the already-refused plaintext `tcp`+`http` class; everything else routes to a backend that starts it | **already handled** |

### 4.1 Engine capability matrix (from the pinned sources)

| transport / feature | stock sing-box 1.14.4 | sing-box-lx 1.14.4-lx.35 | Xray 26.10.31 |
|---|---|---|---|
| `tcp` (raw) | yes | yes | yes; VLESS without TLS/encryption refused unless the address is in Xray's private set (`infra/conf/xray.go:238-262`) |
| `tcp` + `headerType=http` | **no** | **no** (`unknown transport type: tcp`) | yes — `rawSettings.header.type=http` (`infra/conf/transport_internet.go:59`) |
| `ws` / `httpupgrade` / `grpc` / `http` (h2) / `quic` | yes | yes | yes |
| `xhttp` | **no** | yes (`option/v2ray_xhttp.go`) | yes |
| `mkcp` | **no** | **no** | yes (`kcpSettings`) |
| Reality | yes | yes | yes |
| TLS `insecure` | yes | yes | **removed** (`infra/conf/transport_security.go:362`) |
| uTLS `unsafe`/`randomizednoalpn`/`hello*` | no | no | yes |

Sources: `sing-box/option/v2ray_transport.go`, the same file in
`sing-box-lx` (+ XHTTP), `Xray-core/infra/conf/*`. The routing in
`RequiredBackend` already matches this table; the two defects were in the renderers, and the third in
the measurement client.

### 4.2 Corpus scan (`/tmp/allconfigs.txt`, the group's own source)

`neko_import::preview_text` on the downloaded file: **12 636 imported / 1 292 invalid**, equal to the
live group's `valid_count = 12 636`.

| backend / transport | count |
|---|---|
| SingBox / ws | 5 707 |
| SingBox / ss | 2 737 |
| SingBox / tcp | 2 631 |
| SingBox / grpc | 810 |
| SingBox / httpupgrade | 139 |
| SingBox / hysteria2 | 90 |
| SingBox / http (h2) | 65 |
| SingBoxLx / xhttp | 426 |
| Xray / tcp_http_header | 26 |
| Xray / mkcp | 4 |
| Xray / tcp | 1 |

Invalid entries: 644 × the deliberate plaintext-`tcp`+`http` refusal, 175 bad VMess base64, 45 bad
ports, 37 bad base64 credentials, and the usual malformed minority. One **panic** surfaced here: a
line beginning with multi-byte characters made `raw[..9]` slice inside a character; fixed.

## 5. Work plan

- [x] Step 1 — read-only live diagnosis
- [x] Step 2 — engine capability matrix
- [x] Step 3 — reproduce with the real binaries
- [x] Step 4 — fix the lx renderer, the Xray option policy and the probe client
- [x] Step 5 — tests that fail before the fix
- [x] Step 6 — ADR, CHANGELOG, report, checks

## 6. Decisions, risks, must-not-break

- Decision (`ADR-0253`): a renderer writes the engine's own field spelling; an option the engine
  removed is dropped, not turned into a node refusal; the measurement client speaks SOCKS to its own
  inbound.
- Risk: dropping `allowInsecure` makes a node that genuinely needs to skip verification impossible to
  measure on Xray. That is the engine's limitation; the row reads `unavailable`, not `error`.
- Must not break: chain mode (WARP/AWG/Xray hops) — the lx and Xray configs still carry `detour` /
  `dialerProxy` to `chain-hop`; the import refusal for unrenderable configs; the live DB.
- Not done on purpose: no bundle rebuild and no commit; the maintainer restarts the packaged instance.

## 7. Open questions

- None blocking. The live application is the next verification step.

## 8. Verification log

| Date and time | Command | Result | Notes |
|---|---|---|---|
| 2026-11-25 16:50 | `sqlite3 -readonly …` on the live DB | passed | 10 `xray`/`error`, 5 `sing_box_lx`/`unknown`, 4 `sing_box` healthy |
| 2026-11-25 16:55 | `curl … All_Configs_Sub.txt` | passed | 16 636 lines, 3.9 MB |
| 2026-11-25 17:00 | `ServerTester` on the 15 stored specs (pinned binaries) | reproduced | 10 × renderer refusal in < 1 ms; 5 × lx `unknown field "c_max_lifetime_ms"` |
| 2026-11-25 17:10 | `sing-box-lx check` on the rendered specs | passed after fix | 5/5 exit 0 |
| 2026-11-25 17:20 | corpus scan | passed | 12 636 / 1 292, table §4.2 |
| 2026-11-25 17:40 | `ServerTester` latency through a local SOCKS hop | passed after fix | all 15 probed; dead nodes now `available=false`, none skipped or `error` |
| 2026-11-25 18:05 | `cargo test --workspace` | see report | — |
| 2026-11-25 18:05 | `cargo clippy --workspace --all-targets` | see report | — |
| 2026-11-25 18:05 | `python3 scripts/verify-static.py` | see report | — |

## 9. Step log

- 16:55 — live DB and raw subscription inspected.
- 17:00 — both defects reproduced with the pinned binaries; the 502 false positive found.
- 17:10 — `xhttp_xmux` rewritten, Xray refusal removed, probe moved to SOCKS.
- 17:30 — regression tests written and proven to fail before the fix.
- 17:40 — import panic fixed; full-corpus scan.
- 18:10 — ADR, CHANGELOG and report written.
- 18:20 — checks run; nothing committed.
