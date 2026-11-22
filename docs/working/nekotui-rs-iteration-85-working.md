# Working document: iteration 85 — the interface stays attached, and an unusable VLESS flow is refused at import

> Document status: done
> Started: 2026-11-22 · Last updated: 2026-11-22 21:20
> This is the iteration's memory. After context compaction, re-read it in full and compare it with `git status`. It must describe the real state of the working tree, not intentions.

## 1. Task

| # | Task item | Acceptance criterion (verifiable) | State | Evidence |
|---|---|---|---|---|
| 1 | Find why, in chain mode, `l`/`s` reports "started" but no row turns yellow and no result appears, while the database changes; and why `U` says "requested" but the catalogue only changes after a group switch | The cause is named in code, and it explains both symptoms with one mechanism | done | The embedded event forwarder ended on `broadcast::RecvError::Lagged` (a recoverable slow-consumer error) exactly as if the hub had closed; see §4 and `ADR-0225` |
| 2 | Keep the embedded event stream alive across a lag and make the interface catch up | A lag produces one `ResyncRequired` and the subscription continues; the screen reloads from the backend | done | `crates/neko-api/src/client.rs::forward_embedded_events`; test `an_embedded_event_lag_resyncs_instead_of_ending_the_stream` |
| 3 | Pin the invariant and document the decision | Static verifier fails if the `Lagged` arm or the resync is removed; ADR and CHANGELOG record it | done | `scripts/verify-static.py`, `docs/adr/ADR-0225-...`, `CHANGELOG.md` |
| 4 | A VLESS `flow` on a transport it cannot use is refused at import, not stored as a row that can never connect | `xtls-rprx-vision` and `xtls-rprx-vision-udp443` are accepted only on `tcp` with TLS or REALITY; every other combination makes `finish_draft` fail and the import count it as skipped | done | `validate_vless_flow_transport` in `crates/neko-import/src/normalize.rs`; three tests; `ADR-0226` |
| 5 | Audit the `!` mark across every protocol and combination, with no false positives | Every stored `unencrypted` bit equals `ServerSpec::is_encrypted()`; each protocol's TLS/cipher cases are covered by tests; a plugin that supplies TLS is not marked | done | Live 4,521-row audit (0 mismatches); `plugin_provides_tls`; expanded `only_a_node_with_no_encryption_is_marked`; amended `ADR-0214` |

## 2. Initial repository state

- Branch `main`, commit `2c439ac` (iteration 84), working tree clean.
- The maintainer was running the packaged build (`scripts/run-package.sh`) against the real database.
- The reported symptoms were reproduced against that running build by reading the live database:
  a chain-mode test at 17:38Z wrote statuses and results, while the screen kept the previous frame.
- Previous iteration: 84 (the WARP service suite compiled out and the live colo). Its report was
  checked against the code and matches.

## 3. Code map

| File / module | Responsibility | What to change | What to verify |
|---|---|---|---|
| `crates/neko-api/src/client.rs` | `Client::events` bridges the embedded hub or the remote SSE stream into one channel | Handle `broadcast::RecvError::Lagged` by sending `ResyncRequired` and continuing | Unit test with a capacity-1 ring |
| `crates/neko-api/src/server.rs` | The remote SSE arm | Reference only: it already resyncs on `Lagged` | Read and compare |
| `crates/neko-tui/src/app.rs` | `ResyncRequired` rebuilds `UiState` from a fresh bootstrap | Reference only: the handler already exists | Read |
| `crates/neko-control/src/event_hub.rs` | The broadcast ring and replay | No change; the bug is the consumer's treatment of `Lagged` | Read |
| `crates/neko-import/src/normalize.rs` | VLESS import validation | Refuse a `flow` unless the transport is TCP with TLS or REALITY | Three tests; `ADR-0226` |
| `scripts/verify-static.py` | Architecture invariants | Pin the helper, the `Lagged` arm and the reason | Static verifier passes |

## 4. Hypotheses and checks

| # | Hypothesis about the cause | How to check | Result | Conclusion |
|---|---|---|---|---|
| H1 | The tester did not run at all | Compare the live database's `last_test_at`/`test_status` with the screen's claim | The database was updated during the test; the screen was stale | rejected |
| H2 | The operation registry refused the new test as busy | Read `OperationRegistry::begin` and the TUI's `active_test_operation` | A fresh token is created per begin; the footer showed a new operation id | rejected |
| H3 | The UI never received the post-start events | Read `Client::events` for the embedded arm and `EventHub`'s capacity | `while let Ok(env) = sub.recv().await` ends on `Lagged`; the broadcast ring is 512 and a sweep emits two row events per node | confirmed |
| H4 | The remote path has the same defect | Read `neko-api/src/server.rs::events` | The SSE arm already turns `Lagged` into `ResyncRequired` and continues | rejected for remote; the embedded arm was the outlier |
| H5 | Only row events are lost, and a group switch is the only recovery | Read `Event::ServerPatched`, `Event::CatalogInvalidated`, `Event::OperationFinished` handlers | All three arrive through the same dead stream; a group switch asks the API directly | confirmed |
| H6 | `flow=xtls-rprx-vision` is valid on a non-TCP transport, so the error is elsewhere | Read `sing-box-lx` (`protocol/vless/encryption/lx_vision.go`, `protocol/vless/outbound.go`), `sagernet/sing-vmess` (`vless/client.go`) and `xray-core` (`proxy/vless/outbound/outbound.go`) | lx registers only its own `*CommonConn`; stock sing-box registers TLS/uTLS; Xray returns `XTLS only supports TLS and REALITY directly for now` | rejected: the combination cannot connect |
| H7 | The invalid combination is visible to `sing-box check` | Render one node and run both pinned binaries with `check` | Both exit 0: the config parses, the failure is at dial time | confirmed: the importer is the earliest honest refusal |

## 5. Work plan

- [x] Step 1 — reproduce the stale screen against the live database (read-only) and confirm the test wrote rows.
- [x] Step 2 — read the event bridge, the hub and the TUI's event drain; name the failing arm.
- [x] Step 3 — handle `Lagged` in the embedded forwarder with a `ResyncRequired` and keep the subscription.
- [x] Step 4 — add the regression test with a deliberately tiny broadcast ring.
- [x] Step 5 — pin the invariant in `verify-static.py`, write `ADR-0225`, CHANGELOG, working doc and report.
- [x] Step 6 — run formatting, workspace check, `neko-api` tests, the affected TUI/control tests and the static verifier.
- [x] Step 7 — check the three engine sources for `flow` on non-TCP transports; refuse it at import (`ADR-0226`) with three tests.
- [x] Step 8 — audit the `!` mark: compare every stored bit to the predicate, enumerate the combinations per protocol, add the Shadowsocks TLS-plugin exception, and pin it in the tests and verifier.

## 6. Decisions, risks, must-not-break

- **Decision:** a lag is a resync, not a close. `ADR-0225`.
- **Decision:** a VLESS flow is only valid on raw TCP with TLS/REALITY, and a link that carries it
  elsewhere is refused at import. `ADR-0226`.
- **Decision:** the ring capacity is not raised. A finite ring can always be outrun; the correct
  behaviour is independent of capacity.
- **Decision:** the `!` mark keeps answering "any encryption at all", so a Shadowsocks-`none` row
  behind `v2ray-plugin;tls` is encrypted and unmarked, while `obfs-local` and `tls=false` do not
  change the answer. The plugin exception lives in the predicate, not in the renderer. `ADR-0214`.
- **Risk:** a resync rebuilds `UiState` from the bootstrap, which resets the sort order and cursor to
  their bootstrap values. That is a one-frame cost after an event burst, not a data loss, and it is
  the same behaviour the remote arm already has on a replay gap.
- **Must not break:** the remote SSE arm's reconnect and `ResyncRequired`; the TUI's direct
  `upsert_operation` after a keypress; the event hub's replay ring for daemons.
- **Must not break:** a normal (non-lagging) stream must forward events unchanged and in order.

## 7. Open questions

- Question: should the interface also detect a sequence gap when the stream is healthy? → cautious
  option: no. The hub assigns and the client consumes one stream; a gap is already reported as
  `Lagged` by the transport, and a second detector would be a second answer.
- Question: should the ring be larger for the remote arm? → out of scope; the daemon's replay ring
  already covers reconnections.

## 8. Verification log

| Date and time | Command | Result | Notes |
|---|---|---|---|
| 2026-11-22 20:50 | read-only SQL on the live `catalog-v1.sqlite3` | passed | The group had 72 rows after a refresh; the database's `last_test_at` advanced while the screen was stale |
| 2026-11-22 20:56 | `cargo test -p neko-api --lib an_embedded_event_lag_resyncs` | passed | 1 test; fails on the old `while let Ok` loop |
| 2026-11-22 20:56 | `cargo test -p neko-api --lib` | passed | 17 tests |
| 2026-11-22 20:56 | `cargo check --workspace --all-targets` | passed | no errors |
| 2026-11-22 21:00 | `cargo fmt --all --check` | passed | — |
| 2026-11-22 21:01 | `cargo test -p neko-tui --lib` | passed | 403 tests |
| 2026-11-22 21:01 | `cargo test -p neko-control --lib` | passed | 193 tests, 1 ignored |
| 2026-11-22 21:02 | `python3 scripts/verify-static.py` | passed | 283 checks, 0 failed, 1 known build-cache warning |
| 2026-11-22 21:14 | read `sing-box-lx`, `sing-box`/`sing-vmess` and `xray-core` sources | passed | Vision needs the TLS conn itself; no transport wrapper is registered |
| 2026-11-22 21:16 | `sing-box check` / `sing-box-lx check` on a rendered `http`+vision config | passed (exit 0) | The config parses; the rejection happens at dial time |
| 2026-11-22 21:18 | `cargo test -p neko-import --lib normalize::tests` | passed | 18 tests, including three for the flow rule |
| 2026-11-22 21:26 | read-only audit of all 4,521 live rows against `is_encrypted()` | passed | 0 mismatches: VLESS without TLS 751, SOCKS 15, every other row encrypted |
| 2026-11-22 21:28 | enumerate live combinations per protocol (TLS mode, transport, cipher, plugin) | passed | No Shadowsocks `none` or plugin rows are stored; VMess `none` rows carry TLS; HY2/TUIC/Naive/AnyTLS are all TLS |
| 2026-11-22 21:32 | `cargo test -p neko-domain --lib` | passed | 169 tests, including the expanded mark matrix and the plugin cases |
| 2026-11-22 21:33 | `cargo check --workspace --all-targets` | passed | no errors |
| 2026-11-22 21:34 | `python3 scripts/verify-static.py` | passed | 284 checks, 0 failed, 1 known build-cache warning |

## 9. Step log

- 2026-11-22 20:45 — started from the maintainer's report; observed a chain test writing rows while
  the screen kept the previous frame.
- 2026-11-22 20:52 — found the embedded forwarder's `while let Ok` and the `Lagged` variant; the SSE
  arm already handled it.
- 2026-11-22 20:56 — implemented `forward_embedded_events` and its regression test.
- 2026-11-22 21:00 — ADR, working doc, report and static invariant written; verification logged.
