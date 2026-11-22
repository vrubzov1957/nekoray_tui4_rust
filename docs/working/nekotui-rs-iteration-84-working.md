# Working document: iteration 84 — the WARP service suite is compiled out, and every WARP session shows its live colo

> Document status: done
> Started: 2026-11-22 · Last updated: 2026-11-22 18:10
> This is the iteration's memory. After context compaction, re-read it in full and compare it with `git status`. It must describe the real state of the working tree, not intentions.

## 1. Task

| # | Task item | Acceptance criterion (verifiable) | State | Evidence |
|---|---|---|---|---|
| 1 | Hide the WARP group's per-service availability tester (`svc` / D+Y+G+C) behind a compile-time constant, disabled by default | With the constant at `false`: (a) the server table in the WARP group has no `svc` column and no badge cell; (b) a group speed test never calls `record_service_suite`, so no service probes run. Flipping the constant to `true` restores both without other edits. | done | `WARP_SERVICE_SUITE_ENABLED = false` in `crates/neko-domain/src/warp.rs`; `show_svc` gates the cell/header/width in `crates/neko-tui/src/table.rs`; `if neko_domain::WARP_SERVICE_SUITE_ENABLED { self.record_service_suite(…) }` in `crates/neko-control/src/app.rs`; `cargo test -p neko-tui --lib table::tests` and `verify-static.py` pass |
| 2 | Make the live (bold) `colo` work for every WARP node, not only the multi-port ones | A WARP row whose saved endpoint is a one-port WARP registration becomes bold while its sidecar runs, and its live code refreshes on the supervisor's 20 s trace. A plain `wireguard://` link keeps the generic liveness question. | done | `WarpSecrets::is_warp_registration` + `observe_colo` (`profile.rs`, `warp.rs`); auxiliary `cdn-cgi/trace` runs beside the generic probe (`tokio::join!`); `SetColos` records the observed code before `sync_live_sidecars`; store test `a_live_colo_replaces_the_code_a_tester_measured` and app test `only_a_tunnelled_trace_names_the_tunnels_colo` pass |

Task 2 was added by the maintainer after the first task: some WARP nodes (`*.192.10`) show a bold live colo after connecting, others (`*.97.196`) never do.

## 2. Initial repository state

- Branch: `main`, commit `c0be71c` (iteration 83 follow-up), working tree clean.
- One stash entry exists from before this iteration; it is not touched.
- The running application is `dist/darwin-arm64/nekotui` with its real database in `~/Library/Application Support/NekoTUI/catalog-v1.sqlite3`. It was inspected read-only; no process was stopped and no row was written.
- Previous iteration: 83 (group tester mark, resolver port diagnosis, `Shift+C` as a task). Its report was checked against the code and matches.

## 3. Code map

| File / module | Responsibility | What to change | What to verify |
|---|---|---|---|
| `crates/neko-domain/src/warp.rs` | WARP domain vocabulary | Add `WARP_SERVICE_SUITE_ENABLED: bool = false` with the reason | Const visible to TUI and control |
| `crates/neko-tui/src/table.rs` | Server table layout | Separate `in_warp` (colo column) from `show_svc` (service badge), gate the latter on the const; extend `responsive_widths` | WARP group still shows `colo`; `svc` absent with the const off |
| `crates/neko-control/src/app.rs` | Speed probe orchestration; supervisor | Gate `record_service_suite` on the const; keep `record_warp_colo`; publish fresh probe colos to the actor | No service suite call with the const off; live colo refreshed |
| `crates/neko-runtime/src/warp/profile.rs` | `WarpSecrets::requires_warp_probe` / `is_warp_registration` | Keep the liveness question unchanged; add an identity-based "this is a Cloudflare registration" question for the colo observation | Classification tests |
| `crates/neko-control/src/warp.rs` | WARP sidecar actor | Store a supervisor-observed colo on the live record (`SetColos`) | Actor compiles; live record updated only for existing keys |
| `scripts/verify-static.py` | Architecture invariants | Update the ADR-0215 `svc` check; add the compile-out invariant | Static verifier passes |
| `docs/adr/` | Decisions | New ADR-0223 (service suite compiled out), ADR-0224 (WARP question for one-port registrations + live colo refresh); amend ADR-0215/ADR-0154 | ADR links and statuses |
| `CHANGELOG.md`, README if needed | User-visible change | Note the removed `svc` column/requests and the colo fix | Consistent with code |

## 4. Hypotheses and checks

| # | Hypothesis about the cause | How to check | Result | Conclusion |
|---|---|---|---|---|
| H1 | The `svc` column and the service requests are exactly two call sites: `service_badge_display` in `server_table`, and `record_service_suite` in `probe_speed_server` | `rg service_suite\|service_badge\|show_badge` | the table badge, the width insertion, and the post-speed call; the details panel does not show the degree | confirmed |
| H2 | A WARP node stops getting a live colo when `requires_warp_probe` is false, because admission and the supervisor then use `upstream::probe`, which carries no colo | read `WarpSecrets::requires_warp_probe`, `up_inner`, `probe_live_sidecars`, `live_ports` | `up_inner` stores `report.colo` only in the WARP-probe branch; the generic branch stores `None` | confirmed |
| H3 | The two reported rows differ in the stored `endpoint_ports`, not in the tunnel itself | read-only SQL on `servers` for `162.159.192.10` and `188.114.97.196`, then inspect `spec_json.account.endpoint_ports` / `device_id` | `192.10` has `[2408,500,1701,4500]` (length 4), `97.196` has `[854]` (length 1); both have a non-empty Cloudflare device id and access token | confirmed: the port-length discriminator classifies the second as a plain WireGuard link |
| H4 | A one-port WARP registration is a real case, not the hypothetical ADR-0154 guarded against | compare the stored accounts and the admission logs | the `97.196` log admits `wg:188.114.97.196:854`; the `192.10` row fell back to `wg:8.39.125.126:943`, which is why its live code was visible | confirmed |
| H5 | The supervisor's 20 s trace reads a new colo and discards it, so the overlay only ever shows the admission code | read `probe_live_sidecars`: it keeps `(carrying, verdict)` and then re-reads `live_ports` | `report.colo` is dropped; `sync_live_sidecars` re-reads `Live.colo` from admission | confirmed (the refresh ADR-0219 promises is not implemented) |
| H6 | Using the account identity instead of the port count keeps a plain WireGuard link on the generic question | read the `wireguard://` parser and the `.conf` importer | a plain link sets `device_id` and `access_token` empty and one port; an imported `.conf` sets them empty and no ports (already WARP-probed); a registered device carries a non-empty device id | confirmed |

## 5. Work plan

- [x] Step 1 — add the compile-time constant and its documentation.
- [x] Step 2 — gate the `svc` cell/column on the constant, keep `colo`; update table tests.
- [x] Step 3 — gate the speed-test service suite call; keep the colo probe.
- [x] Step 4 — keep liveness unchanged, add `is_warp_registration` and `observe_colo`, and add classification tests (`ADR-0224`).
- [x] Step 5 — add the actor `SetColos` batch and make the supervisor refresh the live colo; add the pure "only a tunnelled trace's colo counts" test and the store test that a live code replaces a tester's code.
- [x] Step 6 — update `verify-static.py`, ADRs, CHANGELOG, README, working doc.
- [x] Step 7 — run formatting, workspace check, affected tests, full TUI/store/control tests, `verify-static.py`; write the report.
- [x] Step 8 — manual verification steps written for the running app; the app was stopped by the maintainer before the store test, so no live session was started by this iteration (see the report).

## 6. Decisions, risks, must-not-break

- **Decision:** the switch is a `pub const bool` in `neko-domain`, default `false`, not a Cargo feature and not a runtime config key. The user asked for a compile-time constant so a future build can turn the mode on. ADR-0223.
- **Decision:** persistence and the summary read of the degree stay in place. Only the display and the network request are gated; a future `true` needs no migration and no store change. ADR-0223.
- **Decision:** a WARP registration is recognised by its stored account identity (non-empty device id/access token), not by the number of endpoint ports. A plain `wireguard://` link keeps the generic liveness question. ADR-0224.
- **Decision:** the supervisor writes the fresh colo to the actor's live record in one batch, then the existing `sync_live_sidecars` publishes it. No new network request; the WARP trace was already paid for. ADR-0224.
- **Risk:** a hypothetical plain WireGuard link that carries a device id would now be asked the WARP question. The importer never produces one; a registered WARP node is exactly the case that must be asked.
- **Risk:** the service-degree columns remain in the summary query. They are four small integers/short strings, already bounded by `DB-perf`; removing them would break the future mode and require a migration.
- **Must not break:** the `colo` column in the WARP group; `record_warp_colo` during speed tests; liveness of plain WireGuard/AmneziaWG sidecars; the zapret strategy degree (same `ZapretTestDegree` type, different row).
- **Must not break:** the const-off build must not emit a dead-code warning storm; the gated calls stay syntactically reachable.

## 7. Open questions

- Question: should the flag be a Cargo feature instead of a constant? → cautious option: follow the explicit request and use a constant; a feature can wrap it later without changing call sites.
- Question: should the already-persisted degrees be cleared? → cautious option: no. They are measurements, not a claim the interface still makes; hiding the column is reversible and non-destructive.

## 8. Verification log

| Date and time | Command | Result | Notes |
|---|---|---|---|
| 2026-11-22 17:46 | read-only SQL on the live `catalog-v1.sqlite3` | passed | WARP rows and `spec_json` inspected; no writes, no secret copied into this document |
| 2026-11-22 18:00 | `cargo test -p neko-store --lib a_live_colo_replaces_the_code_a_tester_measured` | passed | 1 test; a persisted tester code `ARN` is replaced by a live `DME` and the revision increases |
| 2026-11-22 18:02 | `cargo test -p neko-control --lib only_a_tunnelled_trace_names_the_tunnels_colo` | passed | 1 test; `warp=off`/`unreachable` never name the tunnel |
| 2026-11-22 18:03 | `cargo test -p neko-tui --lib` | passed | 403 tests |
| 2026-11-22 18:03 | `cargo test -p neko-control --lib` | passed | 193 tests, 1 ignored |
| 2026-11-22 18:03 | `cargo test -p neko-domain -p neko-store --lib` | passed | 58 tests |
| 2026-11-22 18:03 | `cargo test -p neko-runtime --lib warp::profile` | passed | 20 tests; `requires_warp_probe` unchanged, `is_warp_registration` new |
| 2026-11-22 18:05 | `cargo check --workspace --all-targets` | passed | no errors |
| 2026-11-22 18:06 | `cargo fmt --all --check` | passed | — |
| 2026-11-22 18:08 | `python3 scripts/verify-static.py` | passed | 282 checks, 0 failed, 1 known build-cache warning |
| 2026-11-22 18:09 | `cargo test -p neko-runtime --lib` | failed (pre-existing) | 504 passed; 4 `zapret::lan_relay` tests fail with `AddrNotAvailable` (same on the base commit, machine has no routable LAN address to bind) |

## 9. Step log

- 2026-11-22 17:46 — recon complete: H1–H6 confirmed; live DB read-only. Next: implement the constant and the gating (steps 1–3).
- 2026-11-22 17:55 — first implementation flipped `requires_warp_probe` for a one-port registration, then the live DB and `ADR-0108` showed port 854 measured `warp=off`; reverted to a separate `observe_colo` observation so liveness stays generic.
- 2026-11-22 18:00 — added the store test proving a live code replaces a tester's code and bumps the revision; the maintainer had stopped the app, so the test used a temporary database.
- 2026-11-22 18:09 — all affected tests, workspace check and static verifier pass; report written.
