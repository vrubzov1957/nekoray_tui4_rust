# nekotui-rs — iteration 41 report (the interface stops freezing on a WARP/xray connect)

**Status: DONE for the two freezes it was opened for.** Both are root-caused, fixed, measured and
guarded by tests. §8 lists what is deliberately *not* touched.

The maintainer's report, verbatim (two messages, merged):

```
- первый запуск (после перезапуска программы или после работающего иного на таком же порту,
  например праймари 2080, синг бокс) интерфейс намертво зависает на 5 секунд и затем отвисает,
  но интернета нет даже через сокс канал. потом переключаем другой warp конфиг, хоть также на
  праймари - оно отлично работает и сокс и можно включать тун и оно заработает
- связанное с первым косвенно - переключение/включение некого WGx (xray в варп группе) бывает
  зависает, реагируя не быстро и к тому же намертво блокируя обновление всего интерфейса,
  в то время как в иных группах, в частности где синг бокс обычные - отлично работает
```

and the correction that redirected the work:

```
то есть зависания даже до tun захвата - даже при включении на xray (WGx варпа) обычного socks
primary или aux зависает весь интерфейс при переключениях через раз. тун же мы вроде починили.
```

That correction matters: TUN is not involved. The freeze is on the **SOCKS connect/switch** path, on
the render thread, for a node whose plan carries a sidecar prerequisite.

## 1. What was done

1. **Root cause found by reading the dispatch, not by guessing** (`ADR-0121`). The render thread is a
   `spawn_blocking` thread and its own loop states the invariant it is supposed to keep: *"the render
   thread holds no lock, no `await` and no privileged call while one is in flight."* Four keys broke
   it — `Enter`, `+`, `shift+<n>` and `=` did `rt.block_on(client.connect_primary(id))` (and
   `toggle_aux` / `toggle_lan`) **inline**.
2. **Measured before choosing a fix** (§2). The obvious suspect — a blocking process spawn — is not
   the cost. `xray version` is 10-60 ms. The cost is the *awaited* time of the sidecar prerequisite:
   `STOP_GRACE` (2 s) + `READY_TIMEOUT` (3 s) + `PROBE_TIMEOUT` (8 s), per variant, up to a 40-second
   budget. So the fix had to move the wait, not the syscall.
3. **A runtime move is now a sixth deferred slot** (`ADR-0121`): `PendingConnect` +
   `ConnectIntent` + `request_connect` / `run_connect` / `apply_pending_connect`, polled in the same
   loop and with the same `is_finished()` discipline as the other five.
4. **The refusal the deferral newly requires** (`ADR-0121`): `request_connect` self-refuses, and
   `refuse_while_switching` checks the slot, because deferring opens an overlap window that did not
   exist while the move held the render thread.
5. **The `xray` binary is now cached like `usque`** (`ADR-0121`): the `Xray` arm of `Actor::binary()`
   re-resolved — `canonicalize` plus a blocking `xray version` spawn — on **every** `up_spec`.
6. **The start-up sweep defers to a live runtime owner** (`ADR-0122`): `live_owner_excluding` is a new
   single definition of "a live process other than the caller owns this installation", now shared with
   `OwnerLock::acquire`; the sweep skips entirely when the answer is a live owner, and also when the
   platform cannot answer at all.
7. **The sweep no longer runs on the caller's thread** (`ADR-0122`): `Actor::new` is built inside the
   actor's task, so `terminate`'s blocking `std::thread::sleep(STOP_GRACE)` no longer stalls start-up.

## 2. The measurement that decided it

The first candidate was a blocking syscall on the async path. It is not:

```
$ for i in 1 2 3 4 5; do /usr/bin/time -p dist/darwin-arm64/bin/xray version; done
real 0.06 / 0.01 / 0.01 / 0.01 / 0.01
```

60 ms cold, 10 ms warm. So the freeze is the awaited wait, itemised:

| step in `up_inner` | budget | source |
|---|---|---|
| `stop_running` — `SIGTERM`, then insist | up to 2 s | `STOP_GRACE` |
| `RunningWarp::wait_ready` — wait for the bind | up to 3 s | `READY_TIMEOUT` |
| `probe` — prove the tunnel carries traffic | up to 8 s | `PROBE_TIMEOUT` |
| per variant, all variants | up to 40 s | `UP_BUDGET` |

and **why it was intermittent**: when the sidecar is already up, `up_spec` answers out of the actor's
own map (`Ok(None) => return Ok(live.port)`) without touching a process. So the second connect to a
node is instant and the first one is not — exactly the reported "через раз".

The 5-second figure in the first report is the same arithmetic without a tunnel to build:
`STOP_GRACE` + `READY_TIMEOUT` on a start that does not come up, or `terminate`'s 2 s per orphan
during the start-up sweep.

## 3. The deferral (`ADR-0121`)

`crates/neko-tui/src/app.rs`:

```rust
enum ConnectIntent { Primary(ServerId), Aux { id: ServerId, port: Option<u16> }, Lan(ServerId) }
```

The intent is named rather than passed as a closure so the arm list stays exhaustively checkable and
so the notice can say *which* move is running. `is_warp_node` reads `ProtocolKind` off the catalogue
row, which is why the notice can say `starting the WARP sidecar, then connecting…` where a wait is
coming and `connecting…` where it is not — a user told nothing would press the key again.

**What did not change is the point.** The maintainer's constraint, verbatim: *"просто важно не
поломать логику работы (замены что на что меняется, какие порты освобождаются … в sing-box
процессах все отлично и логически отлажено)"*. Nothing in `AppService` was touched for this fix: the
same call runs, in the same order, against the same state, and the backend still decides what replaces
what and which port is released. Only the thread the wait happens on moves. A failed connect still
reaches `show_error` through the same path `perform_action`'s `Err` used, so the text a user sees does
not depend on which side of the deferral it came from.

The one genuinely new behaviour is the **refusal**, and it is a correctness requirement: a move ends
by `replace_runtime`, so a second one issued before the first lands would be applied against the
snapshot the first is about to replace, and the loser of the race would paint a runtime that is not
running. Before this change that race could not happen.

## 4. The sweep guard (`ADR-0122`)

The live tree on this machine proved the defect directly:

```
warp/sidecars/01a11c2f-d920-72c2-aa9b-75689b8bfcd2/run.pid  ->  23591<TAB>Fri Oct  9 05:59:08 2026
runtime-owner.json  ->  {"pid": 21718, "process_start_id": "Fri Oct  9 05:57:58 2026",
                         "owner": "embedded_tui", "schema": 1, ...}
```

Sidecar 23591 is alive and belongs to process 21718. Any second `AppService` would match the pid
file's identity and `terminate` it — which is precisely "no internet even over SOCKS", because the
plan keeps dialling a loopback port nobody listens on. The config that "fixes it" is simply one whose
node the sweep did not recognise.

The decision is now a value, not a `match` buried in a constructor:

```rust
enum StartupReconcile { Sweep, DeferToLiveOwner { pid: u32 }, DeferUnanswered }
```

`Err(_)` maps to `DeferUnanswered`, and that is logic rather than caution: the sweep's whole purpose
is to kill a process it can **prove** is ours, and "we could not ask" is not proof.

## 5. Files

| file | change |
|---|---|
| `crates/neko-tui/src/app.rs` | `PendingConnect`, `PendingWork::connect` + `connect_in_flight()`, `ConnectIntent` + `ConnectIntent::server`, `is_warp_node`, `request_connect`, `run_connect`, `apply_pending_connect`; loop poll; `refuse_while_switching`; four dispatch sites |
| `crates/neko-tui/src/state.rs` | `UiCatalog::row(id)` — the read half of `row_mut` |
| `crates/neko-control/src/warp.rs` | `StartupReconcile` + `startup_reconcile`; `Actor::new` guard; actor built inside the task; `xray` binary cache; test module |
| `crates/neko-platform/src/owner_lock.rs` | `live_owner_excluding`, shared with `OwnerLock::acquire`; test module |
| `crates/neko-platform/src/lib.rs` | re-export |
| `docs/adr/ADR-0121-…`, `docs/adr/ADR-0122-…` | the two decisions |
| `CHANGELOG.md` | `Unreleased — iteration 41` |

## 6. Checks

| gate | result |
|---|---|
| `cargo fmt --all -- --check` | clean |
| `cargo check --workspace --all-targets --locked` | clean |
| `cargo check --workspace --all-targets --all-features --locked` | clean |
| `cargo check -p neko-control --no-default-features --all-targets --locked` | clean (the `cfg(not(feature = "warp"))` arm) |
| `cargo test --workspace --locked --no-fail-fast` | baseline **1132 / 4 / 2** → **1140 / 6 / 2** |
| clippy (`all` + `pedantic -D warnings`), message **set** diff | 395 warning lines on both sides, no real warning differs |
| `scripts/verify-static.py` | **186 passed, 0 failed, 1 warned** (the known `dist/` artefact) |

**The test delta is exactly accounted for.** 10 tests added (5 `owner_lock`, 3 `warp.rs`, 2
`app.rs`); 8 pass. The 2 that fail here —
`owner_lock::tests::a_live_foreign_process_is_reported` and `a_recycled_pid_is_no_foreign_owner` —
fail with `ps failed: Operation not permitted (os error 1)`: this sandbox refuses `/bin/ps`, and
`ProcessIdentity::inspect` shells out to it on macOS. That is the same class as the 4 failures the
suite already carried (2 × `neko-platform::identity`, 2 × `neko-runtime::warp::engine`), and both of
the new ones are the load-bearing arms of the guard, so they are shipped rather than dropped.

One unrelated flake was observed and confirmed: `warp::engine::tests::a_sidecar_that_dies_is_observed_and_swept`
failed once with `PortBusy` on port 54175 — the inherent race in `ephemeral_loopback_port()` between
the probe and the bind, under parallel tests. It passes 3/3 in isolation and `neko-runtime` is
untouched by this iteration.

## 7. What the fix does not claim

* It does **not** make a slow tunnel fast. Bringing a WARP sidecar up still takes as long as the
  tunnel takes; what changed is that the interface keeps taking input and repainting while it does.
* It does **not** change port allocation, replacement order, or release: no `AppService` or
  `neko-runtime` code was modified for `ADR-0121`.

## 8. Carried forward, untouched

* Iteration 39: `just run-package` on a DB copy (R2); the iteration-39 report/archive (R3); README
  WARP section (D4).
* The wider ask's second vertical: **zapret2 engine support** — not started.
* `plan_test_route` still reuses an exit by `(strategy, engine)`, not unique across `NEKOTUI_HOME`s
  (known, not fixed; scrub with `docker rm -f $(docker ps -aq --filter "name=nekotui-zapret-exit-")`).
