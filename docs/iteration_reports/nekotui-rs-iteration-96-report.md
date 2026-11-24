# Iteration 96 report: a chain that cannot leak, and a boot that keeps trying

**Project:** NekoTUI · **Date:** 2026-11-24 · **Working document:** `docs/working/nekotui-rs-iteration-96-working.md`

## Status

**PARTIAL** — both defects are fixed and covered by tests, and the transactional halves are verified
offline. The remaining evidence is the live run only: a third level on the maintainer's `VLESS-lx` node
(the plan shape is pinned by tests, the traffic path needs their servers) and one real offline boot
(the retry ladder is unit-tested, the boot itself is not reproducible here).

## What was done

1. **A third level carried by a sidecar joins the chain instead of being refused** — **done**.
   `VLESS-lx`/Xray/WARP nodes are carried by a loopback SOCKS sidecar, and the sidecar is what dials
   the node. The chain is kept by putting the hop **inside the sidecar's config**, which needs the
   parent AUX's internal `mega-in` port before the sidecar is rendered. The control layer now asks the
   coordinator to reserve that map (`RuntimeHandle::reserve_mega_in`, `Command::ReserveMegaIn`) at the
   top of `apply_runtime`, and the apply that follows sees the same numbers in the actor's memory.
   `load_runtime_specs` gives each member its own hop — Primary none, AUX the Primary's `chain-in`,
   third level its **parent AUX's** `mega-in` — and a chained child without one is failed rather than
   started un-hopped. `compile_mega` accepts the bridged child: a SOCKS dial to the sidecar, no
   `detour`, no `chain-hop`. Evidence:
   `chain_golden::a_sidecar_backed_third_level_dials_its_sidecar_and_keeps_the_chain`,
   `app::tests::a_member_hops_to_its_own_level_a_child_without_a_port_is_refused`.
2. **The refusal message is gone** — **done**. The compiler no longer produces `the third-level node
   on port 3081 is carried by a sidecar; its hop into the parent AUX is not wired yet`; no occurrence
   remains outside the documentation of the change. The second-press "connected" impression was the
   intent the failed apply kept (`CD-02`) being removed by the same key; with the refusal gone the
   first press applies.
3. **A boot restore whose chain carrier is down applies nothing** — **done**. In `run_restore` T5½, a
   failure of the **Primary** on a chain snapshot now ends the transaction with the new
   `ErrorCode::ChainCarrierUnavailable`, keeps the snapshot, restores the zapret exits it stopped and
   writes one `warn` line. Previously it dropped the Primary, forced `chain = off`, applied the AUX
   channels directly, persisted that plan and let the observation capture it — a different topology
   on disk. A failed AUX or third-level member is still skipped: only the carrier decides the
   topology. Evidence: `layer_slice::a_chain_restore_whose_carrier_is_down_applies_nothing` (with the
   Primary's engine made unavailable, `applied.connections` is empty and `applied.chain` is `None`).
4. **The carrier is retried lazily, with backoff** — **done**. `spawn_startup_restore` watches the
   transaction it began; on a carrier failure it spawns `retry_restore_until_up`: a
   `10, 20, 30, 60, 120, 180, 300`-second ladder and then a steady five minutes, each attempt a whole
   restore transaction from the same row. The loop stops on success, on any applied plan
   (`desired.is_some()` — the user or a later operation owns the runtime), on a missing or changed
   observation (`same_state`, which ignores the capture clock), or on a failure for any other reason.
   No total cap: an outage longer than a constant is exactly the case the report describes. Evidence:
   `auto_layer::tests::only_a_carrier_failure_on_a_chain_snapshot_is_retried`.
5. **The failure is legible, once** — **done**. The transaction writes one `warn` line ("the chain's
   primary did not come up; the snapshot was kept and nothing was applied outside the chain") and one
   `info` trace when the retry loop starts; each later attempt is `debug`, and a successful restore is
   `info`.

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-runtime/src/coordinator.rs` | modified | `Command::ReserveMegaIn` and `RuntimeHandle::reserve_mega_in`: the `mega-in` map is chosen before sidecars start, with the allocator's own memory |
| `crates/neko-runtime/src/singbox/compiler.rs` | modified | `compile_mega` bridges a sidecar child (no `detour`, no `chain-hop`); the refusal is gone |
| `crates/neko-runtime/tests/chain_golden.rs` | modified | the refusal test became a bridging test |
| `crates/neko-control/src/app.rs` | modified | `apply_runtime` reserves the map; `load_runtime_specs` takes it; `member_sidecar_hop`/`member_hop` decide the three roles |
| `crates/neko-control/src/layer.rs` | modified | T5½ fails closed on a carrier failure; per-member hop; `finish_restore_warning` |
| `crates/neko-control/src/auto_layer.rs` | modified | the lazy retry ladder, `watch_restore` returns the terminal snapshot, the pure retry decision |
| `crates/neko-control/tests/layer_slice.rs` | modified | a WARP spec, `service_with`, `insert_spec`, the carrier test |
| `crates/neko-domain/src/error.rs` | modified | `ChainCarrierUnavailable` |
| `crates/neko-api/src/server.rs` | modified | the new code maps to `409` with an explicit branch and a test |
| `docs/adr/ADR-0248-…-sidecar-backed-third-level…md` | new | the decision for the third level |
| `docs/adr/ADR-0249-…-chain-without-its-carrier…md` | new | the decision for the boot restore |
| `docs/adr/ADR-0240-…`, `docs/adr/ADR-0166-…` | modified | point at the two new records |
| `CHANGELOG.md`, `Cargo.toml`, `Cargo.lock` | modified | iteration 96 entries, version `0.1.96` |
| `docs/working/nekotui-rs-iteration-96-working.md` | new | this iteration's memory |
| `docs/iteration_reports/nekotui-rs-iteration-96-report.md` | new | this report |

## Key decisions

- **The hop belongs in the sidecar, not on the child's bridge.** A sidecar is the process that dials
  the node; a `detour` on the child's loopback dial would send the loopback connection through the
  chain and let the sidecar dial the node directly — the leak the chain track exists to prevent.
  ADR-0248.
- **The port is reserved, not derived.** The control layer asks the coordinator for the map the apply
  will use; one allocator, one memory, and the compiler refuses a child without a port. ADR-0248.
- **A chain without its carrier is not a degraded chain.** Applying the AUX members would run them
  outside the chain, which is a different topology and the exact outcome chain mode prevents. The
  restore applies nothing. ADR-0249.
- **The retry is lazy, unbounded in total, and owned by the daemon.** A boot is when nobody is
  watching and when the network may be absent; one attempt per five minutes costs almost nothing, and
  a constant cap would abandon exactly the outage the report describes. ADR-0249.
- **The retry ends when the user acts.** Any applied plan, a missing observation or a changed one ends
  the loop; the user's action wins over the boot's memory.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo test --workspace --no-fail-fast` | passed except the four known `zapret::lan_relay` failures | 544 runtime lib tests, 205 control lib, 24 layer, 18 chain, 6 LAN, 2 recovery, 11 WARP, 7 Zapret, 468 TUI, 69 store, 219 domain, 273 api, 141 platform, 19 import, 16/10/5/21 bins; `mega_live` ignored |
| `cargo test -p neko-runtime --test chain_golden` | passed | 15 tests; the bridging test replaces the refusal test |
| `cargo test -p neko-control --lib` | passed | 205 tests, 1 ignored |
| `cargo test -p neko-control --tests` | passed | `layer_slice` 24 (was 23) |
| `cargo fmt --all -- --check` | passed | — |
| `cargo clippy -p neko-domain -p neko-control -p neko-api -p neko-runtime -p neko-tui --all-targets` | no new findings | the base's warnings remain |
| `python3 scripts/verify-static.py` | passed | 308 passed, 0 failed, 1 warned (build caches, pre-existing) |
| Live three-level run on a `VLESS-lx` third level | not run | needs the maintainer's nodes; the plan shape is pinned by tests |
| Live offline boot | not run | needs a machine that boots without a network; the decision is unit-tested |

**Pre-existing errors** (not regressions):
- Four `zapret::lan_relay` tests bind `127.0.0.2`, which this machine refuses with `os error 49`
  (`AddrNotAvailable`): `a_forwarder_carries_a_connection_to_the_loopback_port`,
  `dropping_a_forwarder_frees_the_port`, and the two publisher tests.
- `verify-static.py` keeps its one pre-existing warning about generated build caches.

**Fixed errors and their regression tests** (the behaviour failed before the fix):
- A third level on a sidecar was refused — `a_sidecar_backed_third_level_dials_its_sidecar_and_keeps_the_chain`,
  `a_member_hops_to_its_own_level_a_child_without_a_port_is_refused`.
- A boot restore ran the AUX outside the chain when the Primary did not come up —
  `a_chain_restore_whose_carrier_is_down_applies_nothing`.
- Nothing retried the carrier — `only_a_carrier_failure_on_a_chain_snapshot_is_retried`.

## Commands

```bash
# build
just package-macos

# tests
cargo test --workspace --no-fail-fast
cargo test -p neko-runtime --test chain_golden
cargo test -p neko-control --lib
cargo test -p neko-control --tests
cargo fmt --all -- --check
cargo clippy -p neko-domain -p neko-control -p neko-api -p neko-runtime -p neko-tui --all-targets
python3 scripts/verify-static.py

# run
just run-package
```

**Manual verification:**
1. Build the bundle (`just package-macos`) and run it (`just run-package`).
2. Connect the WARP Primary, connect an AUX, arm the mega mode (`shift+m` on the AUX) and press
   `shift+1` on the `VLESS-lx` row. The plan must apply — no `carried by a sidecar` error — and the row
   must show the third-level chain.
3. `curl -x socks5h://127.0.0.1:3081 https://2ip.io` must answer with the address of the **Primary's**
   exit, and the AUX's and Primary's own ports must keep their own exits.
4. Drop the provider (or boot with the cable out) with the chain snapshot saved, and start the daemon.
   Nothing must connect: no green header, nothing on the AUX port. When the network returns, the chain
   must come up by itself within five minutes at most.
5. In the log: one `warn` line "the chain's primary did not come up; the snapshot was kept and nothing
   was applied outside the chain", then `debug` retry traces, then `info` on success.

## Not done and limitations

| Item | Reason | Evidence |
|---|---|---|
| Live run of a sidecar-carried third level | Needs the maintainer's WARP Primary, AUX and `VLESS-lx` nodes; the plan shape is pinned offline | `chain_golden` bridging test |
| Live offline boot with the new retry | Needs a boot with no network; the state machine is unit-tested | `auto_layer` retry test |
| An actor-level test of `reserve_mega_in` | It is a thin wrapper over `assign_mega_in_ports`, which already has allocator tests; spawning the actor in a unit test needs the engine rig | `coordinator.rs` allocator tests |

## Notes for the next iteration

- **The `mega-in` reservation and the apply must stay one allocator.** A future caller that applies
  without reserving is caught by the compiler (a child without a port is refused), so the failure is
  closed — but the ordering is a contract worth a comment wherever a new apply path is added.
- **A mid-session carrier loss is a different question.** The upstream supervisor re-applies the plan
  when the Primary stops answering; if that apply keeps failing (the network is gone), the applied
  plan stays up but carries nothing. Whether it should also fall back to "applied nothing" is not
  decided here; the boot path is.
- **The retry has no ceiling on total attempts, on purpose.** If support ever needs one, the honest
  form is a user-visible stop ("gave up after N hours" with the retry key), not a silent constant.
