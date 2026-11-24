# Working document: iteration 96 — a chain that cannot leak, and a boot that keeps trying

> Document status: implementation complete, awaiting a live run
> Started: 2026-11-24 · Last updated: 2026-11-24
> This is the iteration's memory. After context compaction, re-read it in full and compare it with
> `git status`. It must describe the real state of the working tree, not intentions.

## 1. Task

Two reports against the running bundle.

| # | Task item | Acceptance criterion (verifiable) | State | Evidence |
|---|---|---|---|---|
| 1 | A third level carried by a sidecar (`VLESS-lx`, Xray, WARP) must join the chain instead of being refused | `compile_mega` emits the bridged slot; the child's sidecar carries the hop into the **parent AUX's** `mega-in`; the plan applies and traffic exits through child → parent → Primary | done (plan level) | `chain_golden::a_sidecar_backed_third_level_dials_its_sidecar_and_keeps_the_chain`, `app::tests::a_member_hops_to_its_own_level_a_child_without_a_port_is_refused` |
| 1b | The refusal message must stop appearing | `shift+<n>` on a sidecar-carried node applies; no `carried by a sidecar` error | done (the refusal is gone from the compiler) | no `carried by a sidecar` string remains outside this document |
| 2 | A boot restore whose chain carrier (Primary) is not up must not run the AUX outside the chain | With `chain` on and the Primary's sidecar failing, the restore applies **nothing**; every channel stays unapplied | done | `layer_slice::a_chain_restore_whose_carrier_is_down_applies_nothing` |
| 2b | The carrier must be retried lazily, with backoff, for a network that is unavailable for a long time | The daemon keeps retrying the boot restore (bounded cadence, no busy loop) until it succeeds or the user takes over; the first successful attempt applies the whole chain | done (decision unit-tested; the ladder itself needs a live boot) | `auto_layer::tests::only_a_carrier_failure_on_a_chain_snapshot_is_retried` |
| 2c | The failure must be legible, once | One warning line names the carrier and says the snapshot was kept and retried; no event storm | done | `finish_restore_warning` writes one `warn`; the retry traces at `debug` |

States: `not started` · `in progress` · `partial (remaining: …)` · `done` · `unclear (question: …)` · `not done (reason: …)`

## 2. Initial repository state

- Branch `main`, commit `0af948e` (iteration 95 committed; working tree clean at the start).
- One old stash exists (`1a98ca2`, iteration ~66); it is someone else's WIP and is **not** touched.
- The backend engine sources are available beside the repo: `/Users/user/Dev/sing-box`,
  `/Users/user/Dev/sing-box-lx`, `/Users/user/Dev/Xray-core`.

## 3. Code map

| File / module | Responsibility | What to change | What to verify |
|---|---|---|---|
| `crates/neko-runtime/src/singbox/compiler.rs` | plan compilation | `compile_mega` bridges a sidecar child instead of refusing | new compiler test; `chain_golden` |
| `crates/neko-runtime/src/coordinator.rs` | ports, slots, applies | `Command::ReserveMegaIn` + `RuntimeHandle::reserve_mega_in` | unit test |
| `crates/neko-control/src/app.rs` | sidecars, applies | reserve the `mega-in` map, pass the per-child hop to `load_runtime_specs` | test with a sidecar-carried child |
| `crates/neko-control/src/layer.rs` | restore transaction | fail closed when the chain carrier fails (T5½) | layer test |
| `crates/neko-control/src/auto_layer.rs` | boot restore | lazy retry with backoff after a carrier failure | pure-decision test |
| `crates/neko-domain/src/error.rs` | error codes | `ChainCarrierUnavailable` | API status test |
| `crates/neko-api/src/server.rs` | HTTP mapping | map the new code explicitly (never the `_` arm) | test |

## 4. Hypotheses and checks

| # | Hypothesis about the cause | How to check | Result | Conclusion |
|---|---|---|---|---|
| H1 | The third level is refused because `compile_mega` has no way to put the hop into a sidecar's config | read `compile_mega` + `sidecar::render` | `compile_mega` returns `Err` as soon as `sidecar_nodes` contains the child, while every sidecar renderer already accepts a `ChainHop` | confirmed |
| H2 | The sidecar hop port (`mega-in`) is chosen inside the coordinator's apply, after control has already started the sidecars | read `load_runtime_specs` → `runtime.apply` | `assign_mega_in_ports` runs in `apply`; control's `ensure_sidecar_for` runs before it | confirmed |
| H3 | A mega child is already started as a sidecar today, with the **Primary's** hop | read `load_runtime_specs` | it iterates every `desired.connections` (mega children included) and passes `aux_hop`, which names the Primary's `chain-in` | confirmed — the child would skip its parent AUX |
| H4 | The AUX connected outside the chain because the failed Primary was dropped from the plan and `chain` forced off | read `run_restore` T5½ | `plan_without_unserved` drops the failed member; `if plan.primary.is_none() { plan.chain = Off }`; the degraded plan is then applied and persisted | confirmed |
| H5 | Nothing retries the carrier after that | read the supervisors + `run_startup_restore` | `run_startup_restore` restores once; the sidecar/upstream supervisors only look at the **applied** plan, which no longer holds the Primary | confirmed |
| H6 | The degraded plan overwrites the auto observation | read `capture_auto_layer` | a non-empty degraded plan is captured and saved, so the next boot has lost the chain | confirmed — this is why the intent must survive |

## 5. Work plan

- [x] Step 1 — reserve `mega-in` before sidecars: `Command::ReserveMegaIn`, `RuntimeHandle::reserve_mega_in`
- [x] Step 2 — per-child hop in `load_runtime_specs` (parent's `mega-in`, session credentials, applied epoch)
- [~] Step 3 — `compile_mega` bridges a sidecar child (socks outbound, no `detour`, no `chain-hop` needed)
  — done; the **live** run with a real `VLESS-lx` third level is the remaining evidence and needs the
  maintainer's nodes
- [x] Step 4 — fail closed on a chain-carrier failure in the restore (new error code)
- [x] Step 5 — lazy retry with backoff for the boot restore; stop on success or user action
- [~] Step 6 — tests: compiler, layer and the pure retry decision are covered; the coordinator's
  reserve command is a thin wrapper over the already-tested allocator and has no actor-level test
- [x] Step 7 — docs: ADR-0248, ADR-0249, CHANGELOG, this document, report

Markers: `[ ]` not started · `[~]` partial (state what remains) · `[x]` done

## 6. Decisions and assumptions

- **Bug 1 is completed, not worked around.** The refusal was a placeholder; every sidecar renderer
  already takes a `ChainHop`, so the missing piece is only *who knows the port first*. The control
  layer asks the coordinator to reserve the `mega-in` map before it starts any sidecar; the
  subsequent apply sees the same map in the actor's memory and cannot drift (one writer, and control
  serialises its applies).
- **A chain never runs degraded.** If the carrier cannot be started, the correct state is "nothing
  applied", not "everything except the carrier". The user's own words: an AUX must not connect
  outside the chain. This is the same fail-closed rule chain mode already uses on the gesture path.
- **The retry is lazy and its cost is bounded by the existing start-up budget.** One attempt is one
  `ensure_node_sidecar` + probe per member; the ladder grows to a steady five minutes, so a machine
  that is offline for hours costs one attempt per five minutes and nothing else.
- **The retry stops when the user takes over.** Any applied plan (`desired.is_some()`), a missing
  auto row, or a changed row ends it; a restore that fails for a reason other than the carrier is
  not retried.
- **The observation must survive a failed boot.** Nothing is applied, so nothing non-empty is
  captured; the row keeps the chain for the next attempt and for the next boot.
- **The record for bug 1 is `ADR-0248`** (it supersedes `ADR-0240` decision 5), **and for bug 2 it is
  `ADR-0249`** (it amends `ADR-0166`). Both are accepted in this iteration.
- **The retry compares the observation with `same_state`, not `==`.** The capture rewrites
  `saved_at_ms`, so a strict comparison would end the loop on the first capture that disagreed only
  about the clock.

## 7. Verification log

| Date | Command | Result | Notes |
|---|---|---|---|
| 2026-11-24 | `git status` at start | clean at `0af948e` | — |
| 2026-11-24 | `cargo test -p neko-runtime --test chain_golden` | 15 passed | the refusal test became a bridging test |
| 2026-11-24 | `cargo test -p neko-control --lib` | 205 passed, 1 ignored | +2 unit tests (`member_hop`, retry decision) |
| 2026-11-24 | `cargo test -p neko-control --tests` | 24 layer, 18 chain, 6 LAN, 2 recovery, 11 WARP, 7 Zapret; `mega_live` ignored | the carrier test is the 24th layer test |
| 2026-11-24 | `cargo test -p neko-runtime --lib` | 544 passed, 4 failed | the pre-existing `zapret::lan_relay` failures (`127.0.0.2`, os error 49) |
| 2026-11-24 | `cargo test --workspace --no-fail-fast` | all green except those four | — |
| 2026-11-24 | `cargo fmt --all -- --check` | passed | — |
| 2026-11-24 | `cargo clippy … --all-targets` | no new findings | the base's warnings remain |
| 2026-11-24 | `python3 scripts/verify-static.py` | 308 passed, 0 failed, 1 warned | build caches, pre-existing |
