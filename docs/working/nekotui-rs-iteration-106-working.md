# Working document: iteration 106 — tester and sidecar scheduling under concurrent sweeps

> Document status: in progress
> Started: 2026-12-02 · Last updated: 2026-12-02 03:02
> This is the iteration's memory. After context compaction, re-read it in full and compare it with `git status`. It must describe the real state of the working tree, not intentions.

## 1. Task

| # | Task item | Acceptance criterion (verifiable) | State | Evidence |
|---|---|---|---|---|
| 1 | Fix the tester hanging with no progress | A latency/speed sweep always reaches a terminal operation state; a probe that exceeds its own budget cannot hold the sweep forever; the footer counter moves or the operation finishes | done | `SweepGuard`, `TEST_STALL_TIMEOUT`, unit tests in `neko-control` |
| 2 | Fix rows stuck at `testing…` | No `test_status='running'` survives a completed, cancelled or interrupted sweep; a restart clears statuses left by an earlier process | done | `clear_running_tests` / `reset_running_tests`; store test |
| 3 | Make concurrent group sweeps safe | Starting several latency/speed scopes at once does not multiply the probe count without a global cap; no `Too many open files` in the parent | done | `TestScheduler` (16); three tests |
| 4 | Keep switching responsive during a sweep | A Primary/AUX switch does not queue behind the whole test backlog; sidecars are started and stopped without a per-process 2 s serial tail | done | `SidecarLane`, `stop_keys` batch; manual check pending |
| 5 | Release test engines correctly | A finished probe stops only its own node's sidecar, never another sweep's in-flight engine or a plan node | done | `release_probe_sidecar`, `retain` keeps global `active_ids` |
| 6 | No resource leaks on cancel/panic | Cancelling or panicking a sweep leaves no test `sing-box`/`sing-box-lx`/`xray` child and no zombie | done | `Drop` kill on both process owners; cancellation of bulk starts |
| 7 | Works in embedded and daemon mode | The fix lives in `neko-control`, shared by the embedded TUI and `nekotuid`; no TUI-only path | done | `AppService::new`, `Inner`, no TUI edits |

## 2. Initial repository state

- Branch: `main`, commit `08a3171` (`feat: reach API hosts over DoH/DoT and no-SNI`).
- `git status`: clean; one stash entry (`stash@{0}`, WIP warp/ADR-0106…0109) left untouched.
- Live application at diagnosis time: PID 29262, `dist/darwin-arm64/nekotui`, embedded mode, launched by `just run-package` at 21:39 local.
- Working docs stop at iteration 99; this iteration continues the numbering the user asked for (106).

## 3. Code map

| File / module | Responsibility | What to change | What to verify |
|---|---|---|---|
| `crates/neko-control/src/app.rs` | sweep drivers (`start_latency_rows`, `start_speed_rows`, one-shot `latency_rows`), `TestInFlight`, `AppService::new` | global probe budget, per-node lease, cancellation/panic cleanup, stall timeout, startup reset | tests + manual |
| `crates/neko-control/src/warp.rs` | sidecar actor: one serial queue, `up_spec`, `retain`, `stop_keys`, `up_inner` | priority lanes, parallel batch stop | tests + manual |
| `crates/neko-control/src/warp/app.rs` | `ensure_sidecar_for`, per-probe release, `retain_warp_sidecars` | test lane, per-node release, keep plan ∪ global in-flight | tests |
| `crates/neko-runtime/src/tester.rs` | per-server test proxy | kill child on `Drop` | unit/manual |
| `crates/neko-runtime/src/sidecar/process.rs` | `RunningSidecar` lifecycle | kill on `Drop`; batch stop helpers | tests |
| `crates/neko-store/src/actor.rs` | persisted test status | clear `running` rows (by ids / all) | store tests |
| `crates/neko-control/src/operation_registry.rs` | operation snapshots | terminal state on every sweep exit (via app cleanup) | tests |

## 4. Hypotheses and checks

| # | Hypothesis about the cause | How to check | Result | Conclusion |
|---|---|---|---|---|
| H1 | Per-sweep `buffer_unordered(32)` has no global cap; 3 scopes create ~96 probes, two processes each, and exhaust the process descriptor table | Read `LATENCY_TEST_PARALLELISM`, `SPEED_TEST_PARALLELISM`; count engines during the incident; `lsof`; user saw `os error 24` at 23:10:01 | 3 scopes × 32 = 96 probes; each starts a sidecar plus a test proxy; parent reached EMFILE while starting an xray sidecar | confirmed |
| H2 | A cancelled/panicked sweep returns early, dropping probe futures without stopping children or finishing the operation | Code: `if cancellation.is_cancelled() { return; }` in both sweep loops; `RunningTestProxy` has no `Drop`; `RunningSidecar::Drop` does not kill | Live: 32 test proxies, 22 lx sidecars, one zombie, 52 rows `running`. Later the same process resumed and drained to 4 rows / 4 proxies, so the sweep was blocked, not permanently dead; the early-return leak is still present by code inspection | confirmed for the leak; the observed stall was the actor backlog, not a dead task |
| H3 | One serialized actor with a 180 s queue wait and an O(N) stop loop starves interactive connects | Read `stop_keys` (sequential `stop().await`, 2 s grace each), `send_waiting` (180 s) | A batch stop of 32 engines can hold the actor for ~64 s; a connect waits behind it | confirmed |
| H4 | Each sweep's `retain` keep-set contains only its own in-flight ids, so it stops another sweep's engines | Read `release_test_sidecars` + `TestInFlight` (created per sweep) | Cross-sweep stop is possible by construction | confirmed |
| H5 | Stale `running` is never repaired | DB query after the hang: 52 rows `running`; no reset in `AppService::new` | 49–52 rows depending on the moment; all had no `last_test_at` | confirmed |
| H6 | The hang is a deadlock in the DB actor | `sample 29262`: `nekotui-db-actor` waits on its condvar; tokio workers mostly idle | not a DB deadlock; the sweep task is no longer driving | rejected |

## 5. Work plan

- [x] Step 1 — global `TestScheduler`: one process-wide semaphore + per-node refcount, unit tests.
- [x] Step 2 — `ProbeLease` around each probe; stop only the finished node's sidecar; remove per-sweep `TestInFlight` release.
- [x] Step 3 — cancellation/panic-safe sweep guard: finish the operation, clear `running`, retain plan ∪ global in-flight.
- [x] Step 4 — stall watchdog on `probes.next()` so a wedged probe ends the sweep instead of hanging it.
- [x] Step 5 — store: `clear_running_tests(ids)` and `reset_running_tests()`; call the latter at startup.
- [x] Step 6 — sidecar actor: priority lane for interactive starts, larger bulk queue, parallel batch stop, cancelled bulk starts.
- [x] Step 7 — kill children on `Drop` for test proxies and sidecars.
- [x] Step 8 — ADR + CHANGELOG + verification + report.

## 6. Decisions, risks, must-not-break

- Decision: one global probe budget of 16 in `neko-control`, not a per-sweep knob. Rationale: the descriptor/process budget is a property of the machine, not of a group. ADR-0262.
- Decision: a probe releases **its own** node key; the sweep end retains plan ∪ pins ∪ global in-flight. This replaces the O(N) `retain` per completion. ADR-0262.
- Decision: an interactive connect pins its sidecar from before the engine starts until the plan is published, so a finishing probe cannot stop it inside that window. ADR-0262.
- Decision: `running` remains a persisted display status, but it is repaired on startup and after every abnormal sweep exit. ADR-0263.
- Decision: the sidecar actor has an interactive lane and a bulk lane, a batch stop, and a cancellable bulk start. ADR-0264.
- Decision: a dropped `RunningSidecar`/`RunningTestProxy` sends `SIGKILL`; tokio's orphan queue reaps it. ADR-0264.
- Risk: a user may run latency and speed on the same group; clearing `running` at one sweep's exit can briefly reset a row the other sweep is measuring. The other probe re-marks it; the verdict is unaffected.
- Must not break: `TestBusy` per scope; the WARP sidecar `UpSpec` reuse contract; the plan's sidecars must never be released by a test; the operation footer (ADR-0244/0256 behaviour).
- Must not break: `stash@{0}` and all uncommitted work of the user; read-only diagnosis of PID 29262.

## 7. Open questions

- Question: exact soft `RLIMIT_NOFILE` of the live process? → cautious option: do not rely on it; the global budget keeps the parent well under 256 descriptors even for a launchd-style limit. No `libc` dependency added.
- Question: should the daemon restart in-flight tests after a crash? → no; a measurement is not a durable task. Startup clears the stale display only.

## 8. Verification log

| Date and time | Command | Result | Notes |
|---|---|---|---|
| 2026-12-02 02:17 | `sample 29262` | passed | 26–32 test proxies, runtime idle, DB actor waiting |
| 2026-12-02 02:18 | `sqlite3 -readonly … "select test_status,count(*) …"` | passed | 52 rows `running` |
| 2026-12-02 02:19 | `pgrep -f 'sing-box run -c …/tests/'` | passed | 32 live test proxies, no new starts for 3 min |
| 2026-12-02 02:44 | `cargo fmt --all -- --check` | passed | no diff |
| 2026-12-02 02:44 | `cargo check --workspace --all-targets` | passed | finished with pre-existing workspace-manifest warnings only |
| 2026-12-02 02:45 | `cargo test -p neko-control -p neko-store -p neko-runtime --lib` | passed | 219 + 593 + 72 passed, 2 ignored |
| 2026-12-02 02:45 | `cargo test -p neko-control --test chain_slice` | passed | 19 passed, including the new startup-reset test |
| 2026-12-02 02:47 | `cargo clippy -p neko-control -p neko-store -p neko-runtime --all-targets` | warnings only | remaining findings predate the iteration; the new scheduler/actor/lease code added none |
| 2026-12-02 02:50 | `just package-macos` (first attempt) | failed | disk full: `target/debug/incremental` held 15 GB; removed that cache, workspace check green |
| 2026-12-02 02:55 | `just package-macos` (second attempt) | failed | bytecode write race after the disk was freed; no source error |
| 2026-12-02 03:02 | `just package-macos` | passed | release build in 2m 33s; `dist/darwin-arm64` staged with the fixed `nekotui`/`nekotuid` |
| 2026-12-02 03:02 | `cargo test -p neko-control -p neko-store -p neko-runtime --lib` | passed | 219 + 593 + 72 passed, after the `SidecarPin` change |
| 2026-12-02 03:02 | `cargo test -p neko-control --test chain_slice` | passed | 19 passed, including startup reset |

## 9. Step log

- 2026-12-02 02:30 — recon and live diagnosis of PID 29262; hypotheses H1–H6 recorded; working document created. Next: Step 1.
- 2026-12-02 02:35 — Step 1: added `test_scheduler.rs` (global semaphore, per-node refcount, `active_ids`) and held it in `Inner`; unit tests `the_ceiling_is_shared_by_every_consumer` and `a_node_is_released_only_by_its_last_owner` pass.
- 2026-12-02 02:38 — Steps 2–4: `ProbeLease` replaces the per-sweep keep-set; latency, speed and one-shot drivers acquire the lease and wrap `probes.next()` in the 150 s watchdog; `SweepGuard` + `end_interrupted_sweep` finish the operation, clear `running`, and retain plan ∪ global in-flight.
- 2026-12-02 02:41 — Step 5: `clear_running_tests(ids)` and `reset_running_tests()` in the store; `AppService::new` calls the latter; store regression test passes.
- 2026-12-02 02:45 — Step 6: `WarpEngineHandle` split into `Interactive`/`Bulk` lanes with biased select; `stop_keys` batches kills with one grace; bulk starts carry the sweep token and answer `Cancelled`.
- 2026-12-02 02:48 — Step 7: `RunningSidecar::Drop` and `RunningTestProxy::Drop` send `start_kill`; `Cancelled` maps to no verdict.
- 2026-12-02 02:44 — Step 8 (docs): ADR-0262/0263/0264, CHANGELOG entry, this log updated; new service-level startup-reset test added to `chain_slice.rs`.
- 2026-12-02 02:52 — Review of the per-probe release found a connect window: `connect_primary`/`toggle_aux_locked` start the sidecar **before** `desired` names it, so a finishing probe could stop it. Added `SidecarPin` (refcounted, RAII) and included pins in `plan_sidecar_keys`; both connect paths hold the pin across plan publication. No early release for a connect.
- 2026-12-02 02:56 — One-shot `latency_current`/`latency_all` now drop the probe stream before clearing `running` rows when its watchdog fires; `clear_running_rows` is shared with `end_interrupted_sweep`.
- 2026-12-02 02:58 — Package builds hit a full disk (`target/debug/incremental` was 15 GB); removed that cache, workspace check green again.
- 2026-12-02 03:02 — `just package-macos` passed (2m 33s) and staged `dist/darwin-arm64`. The release binary contains the budget, guard, lane, kill-on-drop and `SidecarPin` changes. End-to-end manual checks remain for the user because the live PID 29262 is not restarted by the agent.
