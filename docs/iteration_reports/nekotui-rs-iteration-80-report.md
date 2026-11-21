# Iteration 80 report: a WARP row says what its tunnel carries, and chain-off lets its AUX go

**Project:** nekoray_tui4_rust · **Date:** 2026-11-21 · **Version:** 0.1.80 · **Working document:**
`docs/working/nekotui-rs-iteration-80-working.md`

## Status

**SUCCESS**

Two asks, both landed.

The WARP group now has a `svc` column between `name` and `test result` that says what a row's **own
tunnel** carried on its last speed test — `D+G+C+y`, uppercase for a service that answered every
endpoint, lowercase for one that answered partly. It is measured through the node's WARP sidecar, so
it is about the endpoint the traffic will actually leave by, and it runs during `s`, not `l`: a
latency sweep stays one probe per row. The same target set, the same probe loop and the same group
classification as the zapret strategy table are reused through one new entry point; nothing about the
strategy verdict, the cache, the h2 pass or the direct baseline comes with it. Ordinary groups get no
column and no extra work.

Turning chain mode off now releases every AUX connection instead of leaving its listener up as a
silently direct channel. The product decision lives in one constant,
`chain::RELEASE_AUX_ON_CHAIN_OFF: bool = true`, read by one pure function, so flipping it to "keep the
channels" is one edit and both readings are pinned by the same test. A TUN that exited through a
released channel comes down through the model's existing rule.

## What was done

### The service badge (`ADR-0215`)

- **One classification.** `degree_from_probes(probes, second_pass)` was extracted from
  `ZapretTestReport::degree()`, and `degree()` now delegates to it. The letter a WARP row shows and
  the letter a strategy row shows are produced by the same function, so a change to `MVP_TARGETS`'s
  groups cannot make the two disagree.
- **One entry point.** `ZapretTester::service_suite(route, cancellation) -> Option<ZapretTestDegree>`
  runs a single h1 pass on the caller's `ProbeRoute`. It deliberately has no cache (the answer is
  about a live tunnel), no h2 demotion pass (that separates "bad strategy" from "bad network", a
  question a WARP node does not ask) and no control baseline (the tunnel is the path; there is no
  direct reference). `None` means no pass happened and is written as "no observation".
- **Measured during `s`, through the row's sidecar.** `AppService::record_service_suite` is called
  from `probe_speed_server` after the speed sample is persisted and before `retain_warp_sidecars`, so
  the process it measures through is still up. It runs only when `warp_port` is `Some`, i.e. only for
  a node the speed test actually started a WARP sidecar for. `probe_latency_row` is untouched.
- **Stored on the row.** Migration `0028` adds `servers.test_answered`, `test_total`,
  `test_clear_groups`, `test_partial_groups` — the four columns `zapret_strategies` has had since
  migrations 6 and 13. `SUMMARY_COLUMNS` grew by four; `row_summary` maps `test_total = 0` to `None`
  so "never measured" is not a `0/9`, and `get_server`'s trailing indices moved 20→24. A new
  `DbHandle::patch_test_degree` writes all four together and emits/publishes one `ServerPatched`.
- **Shown only in the WARP group.** `server_table` reads `UiState::in_warp_group()` — the predicate
  the `a` key and the paste refusal already use — and inserts the `svc` cell at index 7;
  `responsive_widths(width, show_badge)` inserts the matching constraint at the same index, leaving
  every other breakpoint exactly as it was. The cell is `group_badge`'s letters in
  `zapret_degree_color`; a measured suite that answered nothing renders `0/9`, because it has no
  group to initialise and an empty cell already means "never measured".

### Chain-off releases AUX (`ADR-0216`)

- **The policy is a constant.** `chain::RELEASE_AUX_ON_CHAIN_OFF = true`, documented with what
  `false` would mean — keep the channels and let them come up independently.
- **The decision is a pure function.** `connections_after_chain_off` keeps only the Primary when the
  constant is true, and returns the plan untouched otherwise. The Primary is kept in both readings:
  chain mode is about the AUX channels, and dropping the user's chosen connection would be a second
  action.
- **`set_chain(false)` filters, logs and re-derives.** It replaces the connection list through the
  function, recomputes `socks_enabled = !connections.is_empty()` (required by `normalize`'s refusal of
  SOCKS-on with no connections), and emits one `chain.intent_changed` line carrying `enabled`,
  `generation` and `released`. The line moved **after** the branch, so a pre-flight refusal or a port
  failure logs nothing: the intent did not change.
- **The TUN follows through the model.** `DesiredRuntime::normalize` already takes the TUN down when
  no non-Primary member holds `tun_aux_port`; a test composes the release with it so the reliance is
  visible rather than implied.

## Changed and new files

| File | Change |
|---|---|
| `crates/neko-runtime/src/zapret/tester.rs` | `degree_from_probes`, `ZapretTester::service_suite`, the suite test |
| `crates/neko-runtime/src/zapret/mod.rs` | re-export `degree_from_probes` |
| `crates/neko-domain/src/server.rs` | `ServerSummary.test_degree`, `apply_patch` clone-from |
| `crates/neko-domain/src/event.rs` | `ServerPatch.test_degree` (`Option<Option<ZapretTestDegree>>`) |
| `crates/neko-store/migrations/0028_server_test_degree.sql` | **new** — four additive columns |
| `crates/neko-store/src/migrations.rs` | registration, `CURRENT_SCHEMA_VERSION = 28`, the test's v25 state drops the new columns |
| `crates/neko-store/src/actor.rs` | `SUMMARY_COLUMNS`, `row_test_degree`, `get_server` indices, `PatchTestDegree`, `patch_test_degree`, round-trip test |
| `crates/neko-store/src/catalog.rs` | new summary field on import |
| `crates/neko-control/src/zapret.rs` | `ZapretService::service_suite` |
| `crates/neko-control/src/app.rs` | `record_service_suite`; `set_chain(false)` release + one log line |
| `crates/neko-control/src/chain.rs` | `RELEASE_AUX_ON_CHAIN_OFF`, `connections_after_chain_off`, three tests |
| `crates/neko-tui/src/table.rs` | `svc` column, `service_badge_display`, `responsive_widths(width, show_badge)`, two tests |
| `crates/neko-tui/src/{app,state,modal,server_details}.rs` | test fixtures carry `test_degree: None` |
| `scripts/verify-static.py` | four checks: shared classifier, stored degree, group gate, chain-off constant |
| `docs/adr/ADR-0215-*.md`, `ADR-0216-*.md` | decisions |
| `docs/working/nekotui-rs-iteration-80-working.md` | this iteration's memory |
| `CHANGELOG.md`, `README.md`, `Cargo.toml` | entry, `svc` description, version 0.1.80 |

## Key decisions

1. **One classification, two consumers.** The WARP badge is not a second summary implementation; the
   group rule was extracted and both callers read it.
2. **The suite is not a strategy test.** No `ZapretStrategyId`, no cache, no h2 pass, no baseline.
   Those exist to judge a strategy against a network; a WARP node asks what its endpoint carries.
3. **Speed, not latency.** The extra nine requests are attached to the test the user invokes when
   throughput matters, and a latency sweep keeps its cost.
4. **Stored, not derived.** A badge that disappears on restart cannot be read, and deriving it at
   render time would put a network call in a repaint. `test_total = 0` keeps "never measured"
   distinct from a measured `0/9`.
5. **A failed suite writes nothing.** The speed verdict is the measurement the user asked for; an
   auxiliary badge must not replace it with an error.
6. **WARP group only.** The column is a fact about the group the user is standing on, and an ordinary
   group's layout is unchanged.
7. **Chain-off is a product decision in a constant.** `RELEASE_AUX_ON_CHAIN_OFF` owns it; the pure
   function is what the tests pin, so the two readings cannot drift from the doc comment.
8. **The release derives SOCKS from what is left.** Releasing every channel must also publish "no
   listener", or `normalize` refuses the plan.

## Verification

- **The suite's own test** asserts one request per endpoint, all on the caller's `socks` route, all
  h1, and `None` plus zero requests for a cancelled token.
- **The store round-trip** seeds a row, asserts `test_degree == None`, writes `4/9` with one clear
  and one partial group, and reads the same degree back through the summary query that the table
  uses.
- **The migration test** presents the v25 state by deleting versions ≥26 and dropping the columns
  `0027`/`0028` add, then runs both steps — which is also what proves `0028` is additive and
  re-runnable on that state.
- **The chain tests** pin both readings of the constant (Primary-only vs all), the AUX-only plan
  (empty vs untouched), and the composition with `normalize` that takes a TUN down with its released
  channel.
- **The table tests** pin `D+G+C+y`, `0/9`, empty-for-unmeasured, and that `svc` is inserted (9 → 10
  constraints) at index 7 only when asked for.
- **Workspace tests:** all suites pass; the only failures are the four known `zapret::lan_relay`
  tests that bind `127.0.0.2`, which this machine refuses (`Can't assign requested address`,
  os error 49), exactly as recorded in iteration 79.
- **Static checks:** `python3 scripts/verify-static.py` → 276 passed, 0 failed, one known hygiene
  warning about build caches. The four new checks pin the shared classifier, the stored degree, the
  WARP-group gate and the chain-off constant.
- **Clippy:** no new lints from the changed files; the warnings reported are the pre-existing
  `doc_markdown`, `assert_is_empty` and `similar_names` items in untouched test code.

## Commands

```bash
cargo fmt --all
cargo check --workspace --all-targets
cargo test --workspace --no-fail-fast
cargo test -p neko-runtime --lib the_service_suite
cargo test -p neko-store --lib a_service_degree
cargo test -p neko-control --lib chain::
cargo test -p neko-tui --lib table::tests
cargo clippy -p neko-runtime -p neko-domain -p neko-store -p neko-control -p neko-tui --all-targets
python3 scripts/verify-static.py
```

## Not done and limitations

None.

### Limits of what the result can say

These are consequences of the design and of the scope the maintainer set, not unfinished work.

| Item | Reason | Evidence |
|---|---|---|
| The badge is a sample, not a guarantee | It reports the last speed test's tunnel; a colo can change between connections | `ADR-0215` decision 4 |
| Through WARP only "TLS reply / no reply" is observable | A SOCKS `CONNECT` is answered by the local WireGuard stack, so a middlebox refusal is not visible as a distinct outcome | WARP investigation, recorded in the lab report |
| The suite has no cache | Deliberate: the answer is about a live endpoint and a second connection can land on another colo | `ADR-0215` decision 2 |
| A WARP row in a manual group gets no badge | The column is gated on the group label, per the ask | `set_chain`/TUI decision 5 |
| A speed test of a WARP node costs up to nine extra handshakes | The price of the badge; it is on `s`, not on `l` | `ADR-0215` |

## Notes for the next iteration

- **The colo is the actionable fact.** The badge will show a WARP row that answers Google but not
  YouTube; the next step that makes that actionable is a per-row endpoint/`/24` suggestion, not a
  second badge. The lab measurements (`warp-youtube-filtering-2026-11-21`) are the input.
- **`test_total` is the "measured" marker.** Any future consumer must read `Option`, not the counts,
  or a new row will render as `0/9`.
- **Flipping `RELEASE_AUX_ON_CHAIN_OFF` is a one-line change** but not a no-op: the log's `released`
  field and the TUN composition both follow it, which is why they are tested together.
- **The four `zapret::lan_relay` failures are still environmental** and untouched.
- **The clippy baseline is still not green** for untouched files; this iteration added no new lints.
