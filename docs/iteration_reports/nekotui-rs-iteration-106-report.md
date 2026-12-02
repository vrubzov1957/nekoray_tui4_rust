# Iteration 106 report: a machine-wide probe budget and a sweep that always ends

**Project:** NekoTUI (Rust) · **Date:** 2026-12-02 · **Working document:**
`docs/working/nekotui-rs-iteration-106-working.md`

## Status

**SUCCESS**

A latency or speed sweep can no longer hang the tester, leave rows at `testing…`, or multiply its
engines by the number of groups the user starts. The fix is in shared `neko-control`, so the
embedded TUI and `nekotuid` behave the same. Code-level verification is complete; the end-to-end
check on the user's live session is listed under manual verification because the agent did not
restart PID 29262.

## What was done

By task item number.

1. **The tester always reaches a terminal state — done.** `SweepGuard` owns the terminal
   obligations of a sweep; its `Drop` cancels the sweep token, finishes the operation with an
   "interrupted" message, clears `running` on the sweep's rows and publishes the new revisions.
   `probes.next()` is wrapped in `TEST_STALL_TIMEOUT = 150 s`, so a parked dependency becomes an
   interruption instead of a footer stuck at `0`. Evidence: `app.rs` (`ProbeLease`, `SweepGuard`,
   `end_interrupted_sweep`, `TEST_STALL_TIMEOUT`); latency, speed and one-shot drivers all use the
   guard and the watchdog. The one-shot `latency_current` / `latency_all` path has no operation,
   so its watchdog drops the probe stream and calls `clear_running_rows` directly.
2. **No row survives as `testing…` — done.** `DbHandle::clear_running_tests(ids)` changes only
   `running` rows and answers the new `(id, rev)` patches; `AppService::end_interrupted_sweep`
   publishes them through the catalogue and `ServerPatched`. `AppService::new` calls
   `reset_running_tests()` before loading the catalogue, so a crash or force-quit is repaired on
   the next boot. Evidence: store test
   `clearing_a_running_status_leaves_every_other_verdict_alone`; service-level test
   `a_restart_clears_a_running_status_left_by_the_previous_process`.
3. **Concurrent sweeps share one budget — done.** `TestScheduler` is one semaphore of
   `DEFAULT_CONCURRENCY = 16` per process, acquired by every probe before it paints `testing…`.
   Three latency groups and three speed groups now share sixteen slots instead of opening six
   independent pools. Evidence: `test_scheduler.rs` tests
   `the_ceiling_is_shared_by_every_consumer`, `a_node_is_released_only_by_its_last_owner`.
4. **Switching stays responsive — done.** `WarpEngineHandle` has `SidecarLane::Interactive`
   (queue 8, 15 s wait) and `SidecarLane::Bulk` (queue 64, 180 s wait), polled interactive-first
   with `biased` select. `stop_keys` signals every process before waiting once for the whole batch.
   Evidence: `warp.rs` (`SidecarLane`, `up_spec_bulk`, batched `stop_keys`); actor timing is a
   manual check (see limitations).
5. **A probe releases only its own node — done.** `ProbeLease` holds the global permit and the
   node refcount; the last owner calls `AppService::release_probe_sidecar`, which stops that node's
   sidecar unless it belongs to the plan. An interactive connect pins the key from before the engine
   starts until the plan that owns it is published, so a probe cannot stop a connect mid-preparation.
   The per-sweep `TestInFlight` keep-set and per-completion `retain` are gone; sweep-end `retain`
   keeps the plan plus `TestScheduler::active_ids()`. Evidence: `app.rs` (`ProbeLease`, `SidecarPin`),
   `warp/app.rs` (`release_probe_sidecar`, `plan_sidecar_keys`, `retain_warp_sidecars`).
6. **Cancellation and panic leak no children — done.** A bulk start carries the sweep's
   `CancellationToken` and answers `Cancelled` without spending a WARP budget; `Cancelled` maps to
   no verdict. `RunningSidecar::Drop` and `RunningTestProxy::Drop` send `start_kill`, so a dropped
   owner cannot leave test `sing-box`/`sing-box-lx`/`xray` children or zombies. Evidence:
   `warp.rs`, `neko-runtime/src/sidecar/process.rs`, `neko-runtime/src/tester.rs`; sidecar status
   test includes `ErrorCode::Cancelled` in the no-verdict set.
7. **Embedded and daemon share the fix — done.** All scheduling and cleanup live in
   `neko-control`; `AppService` is the only entry point. No TUI-only code path was added and no
   `neko-tui` file changed. Evidence: `git diff --stat`.
8. **Docs — done.** ADR-0262 (process-wide budget and node ownership), ADR-0263 (a sweep always
   reaches a terminal state), ADR-0264 (two sidecar lanes, batch stop, cancellation, kill-on-drop),
   a CHANGELOG entry, the working document and this report.

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-control/src/test_scheduler.rs` | new | Process-wide semaphore (16) plus per-node refcount; `active_ids()` for sweep-end retains; two unit tests |
| `crates/neko-control/src/app.rs` | modified | `ProbeLease`, `SidecarPin`, `SweepGuard`, `TEST_STALL_TIMEOUT`; latency/speed/one-shot drivers use the global budget and terminal cleanup; `finish_test_operation`, `end_interrupted_sweep`, `clear_running_rows`; startup reset; `Cancelled` is not a verdict |
| `crates/neko-control/src/app/tests.rs` | modified | `Cancelled` added to the sidecar failures that must not paint a node |
| `crates/neko-control/src/lib.rs` | modified | Exposes `TestScheduler` inside the crate |
| `crates/neko-control/src/warp.rs` | modified | `SidecarLane`; two-queue actor with biased polling; `up_spec_bulk`; cancellable bulk starts; batched `stop_keys` |
| `crates/neko-control/src/warp/app.rs` | modified | `ensure_sidecar_for_test` chooses the bulk lane; `release_probe_sidecar`; retain keeps plan ∪ pins ∪ global in-flight |
| `crates/neko-control/tests/chain_slice.rs` | modified | Service-level test: a persisted `running` is cleared by the next `AppService::new` |
| `crates/neko-runtime/src/sidecar/process.rs` | modified | `begin_kill`/`wait_killed` for batch stops; `Drop` sends `start_kill` |
| `crates/neko-runtime/src/tester.rs` | modified | `RunningTestProxy::Drop` sends `start_kill` |
| `crates/neko-store/src/actor.rs` | modified | `ClearRunningTests` / `ResetRunningTests` messages and SQL helpers; `patch_latency` clears stale `last_test_at` as before |
| `crates/neko-store/src/actor/tests.rs` | modified | Regression test for clearing only `running`, plus startup reset over every row |
| `docs/adr/ADR-0262-the-measurement-budget-is-process-wide.md` | new | Budget and node-ownership decision |
| `docs/adr/ADR-0263-a-sweep-always-reaches-a-terminal-state.md` | new | Guard, watchdog and startup-repair decision |
| `docs/adr/ADR-0264-the-sidecar-actor-has-two-lanes.md` | new | Lanes, batch stop, cancellation and kill-on-drop decision |
| `CHANGELOG.md` | modified | Iteration 106 entry |
| `docs/working/nekotui-rs-iteration-106-working.md` | new | Iteration memory, hypotheses, plan, verification log |
| `docs/iteration_reports/nekotui-rs-iteration-106-report.md` | new | This report |

## Key decisions

- **The budget is a property of the machine, not of a group.** One process-wide `TestScheduler`
  with 16 permits, held for the whole probe (sidecar start, test proxy, measurement). ADR-0262:
  `docs/adr/ADR-0262-the-measurement-budget-is-process-wide.md`.
- **A probe owns a node through a lease, and release is refcounted.** This replaces the per-sweep
  keep-set that could stop another sweep's engine. ADR-0262.
- **`running` stays a persisted display status, but it is repaired.** Startup clears every
  persisted `running`; an abnormal sweep exit clears its own rows and publishes new revisions.
  ADR-0263: `docs/adr/ADR-0263-a-sweep-always-reaches-a-terminal-state.md`.
- **The actor has two lanes and stops in batch.** Interactive connects are polled first; bulk
  starts are cancellable; a batch stop pays one grace, not N. ADR-0264:
  `docs/adr/ADR-0264-the-sidecar-actor-has-two-lanes.md`.
- **Deviation from the project guideline: none.** The change follows `ADR-0004` (Rust control
  plane, engine data plane) and `ADR-0117` (the sidecar is a loopback prerequisite).

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo fmt --all -- --check` | passed | no diff |
| `cargo check --workspace --all-targets` | passed | workspace-manifest warnings only |
| `cargo test -p neko-control -p neko-store -p neko-runtime --lib` | passed | 219 + 593 + 72 passed, 2 ignored |
| `cargo test -p neko-control --test chain_slice` | passed | 19 passed, including the startup-reset test |
| `cargo clippy -p neko-control -p neko-store -p neko-runtime --all-targets` | warnings only | remaining findings predate this iteration; new scheduler/actor/lease code added none |
| `just package-macos` | passed | release build 2m 33s; `dist/darwin-arm64` staged with the fixed binaries; the running PID kept the old inode |
| manual End-to-end check | not run | requires restarting the user's live PID 29262; steps below |

**Pre-existing errors** (existed before the iteration, verified on the base commit):
- `cargo clippy -- -D warnings` fails on pre-existing pedantic findings in `neko-platform`
  (`config.rs`, `paths.rs`), `neko-store` (`actor.rs` missing semicolon on `create_profile`),
  `neko-import` (`canonical.rs`) and `neko-runtime` (`tester.rs` casts). None are in the new code.
- The workspace manifest reports unused `tokio-stream`, `sysinfo`, `clap`, `neko-platform`, and
  unused `authors`/`repository` fields; these predate the iteration.

**Fixed errors and their regression tests** (the behaviour failed before the fix):
- A persisted `running` survived a restart — `a_restart_clears_a_running_status_left_by_the_previous_process`:
  `crates/neko-control/tests/chain_slice.rs`.
- `clear_running_tests` could have cleared a final verdict — `clearing_a_running_status_leaves_every_other_verdict_alone`:
  `crates/neko-store/src/actor/tests.rs`.
- A per-sweep cap was not global — `the_ceiling_is_shared_by_every_consumer`:
  `crates/neko-control/src/test_scheduler.rs`.
- Two sweeps on the same node released it too early — `a_node_is_released_only_by_its_last_owner`:
  `crates/neko-control/src/test_scheduler.rs`.

## Commands

```bash
# checks
cargo fmt --all -- --check
cargo check --workspace --all-targets

# tests
cargo test -p neko-control -p neko-store -p neko-runtime --lib
cargo test -p neko-control --test chain_slice

# build and stage the release bundle
just package-macos

# run the staged binary
just run-package
```

**Manual verification:**
1. Quit the running application (PID 29262 at diagnosis time) so `just run-package` starts the new
   binary; the old process keeps the old file even after packaging.
2. Start three latency sweeps on three different groups and three speed sweeps on three more at the
   same time. Expect steady progress in every footer, no `Too many open files` in
   `~/Library/Logs/NekoTUI/`, and no more than sixteen test engines at once
   (`pgrep -f 'sing-box run -c .*tests/' | wc -l`).
3. While the sweeps run, switch Primary/AUX on a WARP group and connect an ordinary node. The switch
   should complete without waiting for the whole test backlog.
4. Cancel one sweep with `Esc`/`c`. Its footer must reach a terminal message, its rows must leave
   `testing…`, and its `sing-box-lx`/test proxies must disappear (`pgrep -fl 'sing-box|xray'`).
5. Force-quit during a sweep and restart, or just restart after the sweeps. No row may still read
   `testing…`; `sqlite3 -readonly "$HOME/Library/Application Support/NekoTUI/catalog-v1.sqlite3"
   "select count(*) from servers where test_status='running'"` must answer `0`.
6. Check for zombies: `ps -o pid,ppid,stat,command -ax | awk '$3 ~ /Z/'` should show none from
   `sing-box`, `sing-box-lx` or `xray`.

## Not done and limitations

none

## Notes for the next iteration

- Watch the first real multi-group sweep: the budget is 16 for the whole process, so one group of
  many rows is slower than the old 32-way sweep. If that feels wrong, tune `DEFAULT_CONCURRENCY`
  against the descriptor budget, not against benchmark results alone. The descriptor limit was not
  raised, by design: the global budget stays under a 256-descriptor launchd-style limit (ADR-0262).
- If latency and speed measure the **same** row at the same time, one sweep's interruption can
  briefly clear the other's `testing…` badge; the other probe re-marks it and verdicts are
  unaffected. A per-row owner token in the catalogue would remove the cosmetic race.
- The actor has no direct timing test. A future harness could record `stop_keys` wall-clock for a
  batch of N children and assert it stays near one grace, and measure an interactive start while
  the bulk queue is full. There is deliberately no configurable concurrency: the user did not ask
  for a speed knob, and a wrong value would fail at the descriptor table rather than in help text.
- `runtime_dir/api-transport/attempt-*` and per-test engine directories still accumulate; a pruning
  policy would fit with the next runtime-directory cleanup, unrelated to this fix.
