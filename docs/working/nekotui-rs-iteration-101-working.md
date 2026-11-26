# Working document: iteration 101 — the TUN excludes the endpoint the tunnel really dials

> Document status: done
> Started: 2026-11-26 · Last updated: 2026-11-26 23:59
> This is the iteration's memory. After context compaction, re-read it in full and compare it with `git status`. It must describe the real state of the working tree, not intentions.

## 1. Task

| # | Task item | Acceptance criterion (verifiable) | State | Evidence |
|---|---|---|---|---|
| 1 | TUN loses all connectivity while a WARP node is Primary | With TUN on, no new connection through the machine works while the WARP sidecar is healthy; the sidecar restarts every probe interval. Root cause found and fixed; a regression test fails on the base commit and passes after. | done (code + tests; live toggle left for the packaged build) | diagnosis §4 H1; `only_a_wireguard_attempt_answers_a_live_endpoint`; `load_runtime_specs` |
| 2 | Closing the terminal leaves `nekotui` alive at one core | Closing the terminal of an embedded run leaves no process and no spinning thread; the reader thread exits on console hangup and the main loop takes the SafePoint shutdown. | done (code + primitive test + isolated pty check) | `stdin_hung_up`, `a_pipe_reads_as_hung_up_only_after_its_writer_is_dropped`, bounded `ConsoleInput::drop`, isolated pty exit in 0.31 s |
| 3 | Subscription `valid_count` is written when a subscription is added, not only on `U` | A multi-node URL/file import creates the subscription group with `valid_count` equal to the parsed nodes after dedup/rejection; the same number survives JSON export/import. | done | `an_add_records_the_count_it_offered_and_a_restore_keeps_it`; `a_subscription_count_survives_export_and_an_old_document_still_loads` |
| 4 | README: the 50 000+ node measurements | A short, factual section states the machine, the 70 000-node group, the ~100 000-node database, import 3–4 s, group switch 1–2 s, stable isolated test batches, and the conservative 100 000/group + a few hundred thousand total projection with "not measured above". | done | `README.md` → «📈 Масштаб: измерено, а не обещано» |

States: `not started` · `in progress` · `partial (remaining: …)` · `done` · `unclear (question: …)` · `not done (reason: …)`

## 2. Initial repository state

- Branch `main`, commit `12a53b6` (iteration 100), working tree clean, one stash entry from an older author (left untouched).
- Iteration 100 report: `docs/iteration_reports/nekotui-rs-iteration-100-report.md`.
- The packaged instance is running from `dist/darwin-arm64` (PID 81006 at start); it was inspected read-only and is not to be disturbed.
- `repo_recon.py`: Rust workspace, `just` recipes, ADR set through `ADR-0255`.

## 3. Code map

| File / module | Responsibility | What to change | What to verify |
|---|---|---|---|
| `crates/neko-control/src/app.rs` (`load_runtime_specs`) | Collects the plan's specs and the tunnel endpoints the TUN must not capture | Ask the WARP actor for each live sidecar's actual `via` endpoint and add it to the list | live TUN with WARP Primary keeps working; exclusion contains the `wg:` endpoint |
| `crates/neko-control/src/warp.rs` (`LiveSidecar`) | The actor's live record: port, `via` label, colo | `wireguard_endpoint()` parses the `wg:<ip>:<port>` label | unit test for `wg:`, `h2`/`h3`, garbage |
| `crates/neko-tui/src/console.rs` | Console reader thread owning the input mode | `hung_up()` asks the platform; `Drop` joins with a bound | reader exits or is detached; no spinning after exit |
| `crates/neko-platform/src/terminal.rs` | Platform console helpers | `stdin_hung_up()` (safe `rustix::event::poll`, Unix only, tty only) | unit test on a pipe with a closed write end |
| `crates/neko-tui/src/app.rs` | The event loop and the safe-point shutdown | Treat a disconnected console as a termination request | closing the terminal exits the process; backend transitions still work |
| `crates/neko-store/src/actor.rs` (`apply_source_import`, `restore_config`) | Subscription rows and their counters | Write `valid_count` on source import; carry it through restore | store tests |
| `crates/neko-control/src/backup.rs` | `ConfigBackupV1` | Carry `valid_count` on the subscription, `serde(default)` | export/import round-trip test |
| `README.md` | Product claims | Add the measured scale section | numbers match this document |

## 4. Hypotheses and checks

| # | Hypothesis about the cause | How to check | Result | Conclusion |
|---|---|---|---|---|
| H1 | The TUN excludes the deterministic `WgWarpSpec.tunnel` but the sidecar dials a different anycast endpoint chosen by the attempt sweep, so the WireGuard UDP enters the TUN and the tunnel dies (`ADR-0120`) | Read `tun-25.json` and the live sidecar config side by side; query the TUN's clash API for the xray flow | TUN excludes `162.159.192.3/32`; xray dials `8.34.146.44:1074`; clash shows `udp … 8.34.146.44:1074 … direct` matched by `process_path`. Once the Primary TUN was on, direct TLS and both SOCKS ports failed; the sidecar restarted about once a minute. | confirmed |
| H1a | The reported minute of outage is the sweep's own recovery: while the TUN is up every pool draw is captured and fails its probe, so only an excluded address (the node's own endpoint, a bad draw often enough) can be admitted; after that the tunnel holds | `attempts_for` order (own, then pool, `last_ok` promoted), the fact that the probe rejects a captured attempt, and the observed recovery at ~1 min | consistent with every observation; recorded in `ADR-0256` | confirmed by code + observation |
| H2 | The 100 % CPU after a closed terminal is the console reader spinning inside crossterm on tty EOF (`read` returns `Ok(0)` and the inner loop retries), while `ConsoleInput::drop` joins it | Read crossterm 0.29 `event/source/unix/mio.rs` | The inner `read` loop breaks only on `WouldBlock`/`Interrupted`; `Ok(0)` loops forever. `Drop` sets the stop flag and joins, so a shutdown hangs with one core busy. | confirmed by source |
| H3 | `valid_count` is only written by `replace_subscription` (refresh) and is absent from `ConfigBackupV1` | Grep and read `apply_source_import`, `restore_config`, `backup.rs` | Only `replace_subscription` wrote it; `apply_source_import` inserted the subscription without it; export/restore carried no field. | confirmed |

## 5. Work plan

- [x] Step 1 — WARP live endpoint in the TUN exclusions + tests
- [x] Step 2 — terminal hangup: safe poll, reader stop, main-loop shutdown, bounded join
- [x] Step 3 — `valid_count` on add and in the JSON backup
- [x] Step 4 — README scale section
- [x] Step 5 — ADRs, CHANGELOG, report, full verification

## 6. Decisions, risks, must-not-break

- Decision: exclude the **actual** live WARP endpoint in addition to the deterministic `tunnel` (`ADR-0256`). The deterministic one stays because it is the address a sweep tries first.
- Decision: the whole endpoint pool is **not** excluded. Its 13 `/24`s include ordinary Cloudflare ranges; excluding them would leak that traffic outside the tunnel.
- Decision: console hangup is detected with a zero-timeout `poll` on stdin (safe `rustix`), only when stdin is a tty — when it is redirected crossterm reads `/dev/tty` and the signal path plus the bounded join cover it.
- Risk: a sidecar restarted later in the same apply (chain epoch) may choose a different endpoint; with the TUN up its probe fails and the sweep falls through to an excluded address, so it is a slow start, not a dead tunnel; the next apply re-excludes the new winner.
- Must not break: a plan without WARP renders byte-for-byte the same TUN config; AUX-only and primary TUN both work; daemon mode must not be stopped by a closed terminal.

## 7. Open questions

- None blocking. Pinning a winning endpoint in the node's stored spec would close the residual limitation but is a product decision about user data, not taken here.

## 8. Verification log

| Date and time | Command | Result | Notes |
|---|---|---|---|
| 2026-11-26 22:50 | `route -n get 8.34.146.44`, `tun-25.json`, clash `/connections` | diagnosis | TUN captured the WARP transport |
| 2026-11-26 23:55 | `cargo check -p neko-control` | passed | live endpoint code compiles |
| 2026-11-27 00:20 | `cargo test -p neko-platform terminal::` | 2 passed | pipe hangup primitive |
| 2026-11-27 00:25 | `cargo test -p neko-store an_add_records`, `source_import_creates` | passed | add + re-import counters |
| 2026-11-27 00:30 | `cargo test -p neko-control --lib a_subscription_count_survives`, `only_a_wireguard_attempt` | passed | export field + `via` parser |
| 2026-11-27 00:35 | `python3 scripts/verify-static.py` | 308 passed, 0 failed, 1 warned | |
| 2026-11-27 00:36 | `python3 scripts/check_structure.py` | 0 errors, 50 warnings | all pre-existing |
| 2026-11-27 00:55 | `cargo test --workspace --no-fail-fast` | 2 129 passed, 4 failed | the 4 are the pre-existing `zapret::lan_relay`/`127.0.0.2` failures |
| 2026-11-27 00:58 | `cargo clippy -p neko-platform -p neko-store -p neko-control -p neko-tui --all-targets` | passed, warnings only | no new warning in the touched code |
| 2026-11-27 01:15 | isolated pty: `target/debug/nekotui --embedded --no-effects --safe`, pty master closed | left in 0.31 s, no leftover | alive 4 s before; no `SIGHUP`; exit 1 is the write to the gone console |
| 2026-11-27 01:20 | `cargo metadata` after the version bump | `Cargo.lock` at `0.1.101` | `nekotui --version` → `nekotui 0.1.101` |

## 9. Step log

- 2026-11-26 23:05 — Working document opened after live diagnosis. Next: the WARP endpoint fix.
- 2026-11-26 23:30 — `LiveSidecar::wireguard_endpoint` + collection in `load_runtime_specs`.
- 2026-11-27 00:15 — `stdin_hung_up`, console `hung_up`, bounded `Drop`, safe-point termination in the render loop.
- 2026-11-27 00:25 — `valid_count` on add and in the backup document.
- 2026-11-27 00:35 — README scale section, ADR-0256, CHANGELOG.
- 2026-11-27 01:10 — Version `0.1.98` → `0.1.101` (workspace + lock), iteration report.
- 2026-11-27 01:15 — Isolated pty close confirms the console fix; the packaged instance was not touched.
