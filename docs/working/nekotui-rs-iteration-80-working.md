# Iteration 80 — a WARP row that says what it carries, and chain-off that lets go

Status: **COMPLETE** (all plan items implemented and verified; changes left uncommitted)

## Intake

The user asked for two things, in this order:

1. **A service badge for WARP rows.** The zapret group's tester already renders a per-service
   verdict (`8/9 D+Y+g+c`, uppercase = whole, lowercase = partial) and the user wants the same
   information for a WARP node — measured **through that node's own endpoint** — as a *narrow extra
   column immediately left of the main test column*. Clarified twice: (a) it is about the
   availability of Cloudflare, Google, Discord and YouTube through the endpoint, not about the
   existing `warp=on` probe; (b) it runs during the **speed** test (`s`), not the latency test, so
   latency stays fast; (c) **only inside the WARP group** — ordinary groups get no such column.
2. **Chain mode off must release the AUX channels.** Today `set_chain(false)` only drops
   `desired.chain` and leaves every AUX connection in the plan, so the AUX listeners keep running and
   now dial **directly**. The user has not settled whether that is always the desired behaviour, so
   the decision must live in a named constant whose current value releases every AUX on chain-off and
   does not let them come up independently.

## State map (before this iteration)

| Item | State | Evidence |
|---|---|---|
| zapret per-service badge (`group_badge`, `zapret_test_display`, `zapret_degree_color`) | done, TUI-only consumer | `crates/neko-tui/src/table.rs` |
| `ZapretTestDegree` in the domain | done | `crates/neko-domain/src/zapret.rs:1679` |
| probe suite reusable outside a strategy | partial — `probe_all`/`degree()` are private/tied to `ZapretStrategyId` and the cache | `crates/neko-runtime/src/zapret/tester.rs` |
| per-server service degree on the row | not done | `ServerSummary`/`ServerPatch` have no field; `servers` has no columns |
| WARP speed test | done, speed only | `AppService::probe_speed_server` (`crates/neko-control/src/app.rs`) |
| chain-off releases AUX | not done | `AppService::set_chain` drops only `desired.chain` |

## Design

### A. Service badge for a WARP row

* **Source of truth stays one.** The probe loop, the target set and the group classification are the
  zapret tester's; this iteration adds **one public entry point** rather than a second copy:
  `ZapretTester::service_suite(route, cancellation) -> Option<ZapretTestDegree>` runs a single h1
  pass over `MVP_TARGETS` on the given `ProbeRoute` and returns the degree. The h2 demotion pass,
  the cache and the `harmful` baseline are deliberately **not** part of it: they exist to separate
  "strategy is bad" from "network is bad", a question a WARP node does not ask.
* `ZapretTestReport::degree()` delegates its group classification to the extracted
  `degree_from_probes`, so the label a WARP row shows and the label a strategy row shows are built by
  the same function.
* **Where it runs:** `probe_speed_server`, after the speed sample, and only when a WARP sidecar was
  started for the measurement (`warp_port.is_some()`). Latency (`probe_latency_row`) is untouched —
  a latency sweep stays one probe per row.
* **What survives:** the degree is persisted on the `servers` row (four columns, the same shape
  `zapret_strategies` already uses: `test_answered`, `test_total`, `test_clear_groups`,
  `test_partial_groups`), because a badge that disappears on restart is a measurement the table
  cannot be read with. A failed or cancelled suite writes nothing.
* **Where it is shown:** a narrow column between `name` and `test result`, rendering **only the
  letters** (`D+Y+g+c`) — the counts are the main test column's job. The column exists **only while
  the current group carries the WARP label**; ordinary groups keep the current layout and widths.

### B. Chain-off releases AUX

* `neko_control::chain::RELEASE_AUX_ON_CHAIN_OFF: bool = true` owns the policy, with a doc comment
  saying what `false` would mean (AUX stay and run independently).
* `set_chain(false)` drops every non-primary connection when the constant is true, clears a TUN
  target that pointed at a released AUX, and recomputes `socks_enabled` from what is left.
* The decision is expressed as a pure function (`connections_after_chain_off`) so it is testable
  without a runtime.

## Progress

- [x] A1 `degree_from_probes` extracted, `service_suite` public (+ test: one pass, caller's route, `None` on cancel)
- [x] A2 domain `ServerSummary.test_degree` + `ServerPatch.test_degree` + `apply_patch`
- [x] A3 store migration 0028 + four summary columns + `patch_test_degree` (round-trip test)
- [x] A4 speed test runs the suite when a WARP sidecar was started
- [x] A5 TUI narrow `svc` column, WARP group only (`responsive_widths(width, show_badge)`)
- [x] B1 constant + pure function
- [x] B2 `set_chain` uses it; `normalize` takes the TUN down through the model (tested)
- [x] docs: `ADR-0215`, `ADR-0216`, report

## Log

- 2026-11-21: A1 landed in `zapret/tester.rs`; `degree()` now delegates to `degree_from_probes`, and
  `service_suite` is a single h1 pass with no cache, no h2 pass and no baseline. Test
  `the_service_suite_measures_once_on_the_given_route_and_reports_no_observation_when_cancelled`
  asserts the call count, the route and the cancellation result.
- 2026-11-21: A2/A3 — schema 28; `row_summary` reads four columns and maps `test_total = 0` to
  `None`; `get_server`'s spec indices moved 20→24. Store test
  `a_service_degree_round_trips_and_never_measured_stays_none`.
- 2026-11-21: A4 — `AppService::record_service_suite`, called after the speed patch and before
  `retain_warp_sidecars`, so the sidecar it measures through is still up. A failure only logs.
- 2026-11-21: A5 — `svc` column at index 7, only when `state.in_warp_group()`; letters via
  `group_badge`, `0/9` for a measured-nothing suite, nothing for unmeasured.
- 2026-11-21: B — `RELEASE_AUX_ON_CHAIN_OFF = true`, `connections_after_chain_off`, `set_chain`
  filters and recomputes `socks_enabled`, one `chain.intent_changed` line with `released`; tests pin
  both readings and the TUN composition.
- 2026-11-21: Docs — `ADR-0215`, `ADR-0216`, iteration report.

## Result

Both asks are implemented and pinned:

| Ask | Where |
|---|---|
| Services measured **through the WARP endpoint**, during `s`, WARP group only | `ZapretTester::service_suite` → `AppService::record_service_suite` → `test_degree` → `svc` column |
| Chain off releases AUX, policy in a named constant | `chain::RELEASE_AUX_ON_CHAIN_OFF` + `connections_after_chain_off` + `set_chain` |


## Open questions / assumptions

* Running the suite costs up to nine requests. It is attached to `s`, which already spends bandwidth, and
  not to a latency sweep — an assumption taken from the user's own instruction, recorded here.
* A WARP row's degree is about the **tunnel**, so it is written even when the speed sample itself
  failed; a tunnel that answers Discord but not YouTube is exactly the observation the badge exists
  for. If the suite could not run at all, the previous badge stays (no observation is not an
  observation of zero).
* Ordinary groups keep the old layout; the column is a WARP-group fact, not a table-wide one.
