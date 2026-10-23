# Iteration 60 — a probe keeps its slot, the stale `winws` advice is gone, and a failed start no longer hides the group

**Status:** `SUCCESS` (code and unit-level verification; the maintainer's live Windows replay of the
reported sequence was **not** run in this session — see §7).
**Base:** `7439096` (iteration 59, committed and pushed). The tree started with a previous agent's
uncommitted, uncompiled changes in three files; they were reviewed, kept and completed (§2.1).
**Branch:** `feat/interface-lan-stabilize-20261023`.
**Working document:** `docs/working/nekotui-rs-iteration-60-working.md`
**Records:** `ADR-0160` (a probe keeps its AUX slot; the host engine is tried only where it exists and
only when the container cannot serve; a failed start does not hide the group). `ADR-0052`'s **Neutral**
clause is reversed by it.
**Artifact:** none rebuilt. This iteration was not packaged, because the reported path needs a live
container tier and the staged binary was not what this session could exercise; the source and tests
are the deliverable.

---

## 1. The assignment, and where it ended

| # | Task | State |
| --- | --- | --- |
| 1 | A running measurement and `+`/`shift+<n>` no longer destroy each other | **done** — a probe keeps its slot (allocated from the **top** of the pool); `+` takes the next free one from the bottom; a pinned start on the probe's exact slot is refused by name before anything is removed |
| 2 | A measurement tears down only its own instrument | **done** — `ZapretExitTarget::Probe { port }` requires the probe role; a channel on the port is never removed by the sweep |
| 3 | No stale host-engine advice on a platform with no host backend | **done** — `enable_at` requires `host_engine_backend_exists()` (Linux only); Windows/macOS show the exit's own error with the container hint |
| 4 | The armed tier cannot be switched off by a failed fallback | **done** — `Failed` no longer removes the virtual group; `z` on `Failed` still retries; transitions no longer blink the group |
| 5 | The answer to "how do I enable on AUX during a test" is in the UI | **done** — the pinned refusal's detail says `+` (next free slot) or `shift+<n>` (another named slot); `+` itself now succeeds beside a running probe |
| 6 | The iteration leaves its artefacts | **done** — working document, `ADR-0160`, amended `ADR-0052`, CHANGELOG, runbook/handbook corrections, this report |

There is no unimplemented assignment item. The limits are in §7.

---

## 2. The two defects and the one failure mode

### 2.1 Inherited work was incomplete, not wrong

The previous agent's diff (+186/−12 in three files) introduced the right primitives:

* `reusable_exit_port(existing, strategy, role)` — reuse a port only on **(strategy, engine, role)**;
* `pinned_probe_conflict(existing, port)` — refuse a pinned slot held by a **running probe**;
* `host_engine_backend_exists()` beside the `HostEngine` arms, and the fallback gate in `enable_at`;
* `ZapretExitTarget::Probe` for the sweep's teardown, and transport-only `Strategy`;
* role-aware `exit_matches`.

It did not compile: `enable_at` called `with_container_tier_hint`, which did not exist, and the
host-predicate test did not import the function it asserted. Both are fixed. The diff also had no
tests, no ADR, no CHANGELOG, no docs and — importantly — no fix for the group disappearing. That is
what this iteration added.

### 2.2 The slot collision, and why the container name made it fatal

An exit's container name is derived from its **port** (`nekotui-zapret-exit-2081`). A strategy test
starts a `Probe` exit on a free AUX port. The old automatic allocation matched on the **strategy name
only**, so `+` on the strategy being measured re-pointed/removed the probe; the channel then failed to
start (`the exit started and stopped`), and the sweep's teardown — which targeted the **port** alone —
removed whatever had taken the port back. That is the reported `nekotui-zapret-exit-2081 is removing`,
the strategy recorded unusable, and the container removed.

The fix uses the role label that already existed (`ADR-0052`) instead of inventing a second ownership
mechanism:

| Operation | Rule |
| --- | --- |
| automatic `+` | reuse only when strategy, engine **and role** match; otherwise allocate the next free slot (all listed exits' ports are reserved, so the probe's slot is skipped) |
| pinned `shift+<n>` | if a **running probe** holds that port, `Conflict` before any removal; the detail names `+` / `shift+<n>` |
| sweep teardown | `Probe { port }` — matches only `role.is_probe()` |
| `+`/share stop | `Strategy { name, engine }` — matches transport only, never the probe |
| stale exited probe on a pinned slot | not a conflict; the ordinary re-point removes and replaces it |

`release_aux_exit` (the runtime's AUX path) already refused a running probe; its detail now carries
the same keys, because it is one fact with two entry points.

**Follow-up after the maintainer's live replay.** The role fix removed the destructive collision, but
the probe still took the **first** free slot (`2081`) — exactly the slot `+` chooses next — so a test
could still refuse a perfectly ordinary `shift+1` while fourteen slots were free. The small fix keeps
one pool and changes the **direction**: `+` allocates from the bottom (`allocate_exit_port`), a probe
from the top (`allocate_probe_exit_port` → `ports::allocate_reserved_down`). With the default block the
probe sits on `2095`, and the two writers meet only when the pool is nearly full. A separate range
outside the AUX block was considered and deferred; it would need its own rules against the TUN bridge,
the chain window and a configured base, which is more surface than this defect justifies.

### 2.3 The stale `winws` text

`enable_at` treated **every** exit failure as "the container tier cannot serve" and tried the
deprecated host engine. On Windows `HostEngine::new` is the refusing placeholder (bootstrap step Z5),
so the user got `winws is not installed … fetch it with 'just zapret-dev-setup'`, followed by the
container hint that contradicted it.

Two gates now:

1. **Platform.** `neko_runtime::zapret::host_engine_backend_exists()` is `cfg!(target_os = "linux")`,
   next to the two `HostEngine` arms. A test builds `HostEngine::new` and asserts the predicate and the
   constructor agree, so they cannot drift. On Windows/macOS the exit's own error is the answer,
   carried with `with_container_tier_hint` appended to the detail.
2. **Failure scope.** `host_fallback_applicable(code)` admits only failures where the container
   placement could not serve: `UnsupportedEnvironment`, `ExternalProcessFailed`, `Timeout`,
   `NotFound` (missing image among others), and the strategy/compile refusals
   (`ZapretCapabilityUnsupported`, `ZapretIncompatibleField`, `ZapretLuaUnknownFunction`,
   `ZapretAssetMissing`). `Conflict`, `PortBusy`, `InvalidArgument`, `Cancelled` and the store's errors
   stop at the exit. This is a **positive** list: a new code does not silently gain a host retry.

The second gate matters beyond the report: on Linux the old code would answer a refused pinned slot
by starting `nfqws` over the user's live tier, on a slot the refusal had just protected.

### 2.4 Why the group disappeared — the failure, not the sweep

This was already fixed in `ADR-0052` at the "sweep calls `disable`" level; the remaining cause is the
fallback's **failure snapshot**:

1. `Command::ZapretApply` publishes the resulting plane on the watch **including a failure**
   (`coordinator.rs`), so the snapshot becomes `Failed`.
2. The control layer bridges it as `Event::ZapretEngineChanged`; the TUI writes it into
   `state.zapret` verbatim.
3. `UiState::zapret_enabled` does not include `Failed`, so `zapret_entry_present` (which read it) made
   the virtual entry leave the walk — the group vanished with no keystroke behind it.
4. The blink on `Starting`/`Stopping` was the same predicate: it did not consult
   `zapret_plane_held` either.
5. The second disappearance was the loop: `z` armed, the still-running sweep's next step failed again,
   and the failure replaced `Armed`.

The TUI now separates the questions:

| Predicate | Question | `Failed` |
| --- | --- | --- |
| `zapret_entry_present` | is there a virtual group? | **yes** (`zapret_enabled() \|\| zapret_plane_held() \|\| Failed`) |
| `zapret_enabled` | is there a tier to stop? | no |
| `zapret_plane_held` | is a packet filter loaded? | no |
| `zapret_toggle_stops` | does `z` stop or arm? | no — `z` **arms (retries)** |

So a failed start is a result, not an off switch: the group stays, the view the failure came from
stays current, and `z` is the retry. Only `Idle` and an explicit disable remove the group. The header
still paints `Off` for `Failed` (nothing is steering), which is the honest reading and keeps the
existing `z` semantics intact.

---

## 3. Changed and new files

| Path | What changed and why |
| --- | --- |
| `crates/neko-control/src/zapret.rs` | inherited `reusable_exit_port` / `pinned_probe_conflict` / role-aware targets kept; **new** `host_fallback_applicable`; `enable_at` guard uses it; **new** `with_container_tier_hint` (the inherited diff referenced it but it did not exist); actionable detail in the pin refusal; **new** `allocate_probe_exit_port` (top-down search); four unit tests |
| `crates/neko-control/src/app.rs` | `release_aux_exit`'s probe refusal carries the same `+` / `shift+<n>` detail, and says the probe sits at the top of the pool |
| `crates/neko-runtime/src/ports.rs` | **new** `allocate_reserved_down`, the probe's half of the pool search; test `the_downward_search_takes_the_highest_free_port` |
| `crates/neko-runtime/src/zapret/host.rs` | inherited `host_engine_backend_exists`; test import fixed; `#[must_use]` |
| `crates/neko-runtime/src/zapret/mod.rs` | inherited re-export |
| `crates/neko-tui/src/state.rs` | `zapret_entry_present` now includes `Failed` and held transitions; test `a_failed_start_keeps_the_group_without_claiming_the_tier_is_on` |
| `crates/neko-tui/src/app.rs` | reconcile comment brought in line; behaviour comes from the predicate |
| `docs/adr/ADR-0160-…` | **new** — the decision and its consequences |
| `docs/adr/ADR-0052-…` | the accepted probe/channel collision is reversed, pointing at `ADR-0160` |
| `docs/architecture/zapret-container-router-handbook.md` | §1.3 and §7.0 no longer present the fallback as unconditional, and say where it exists |
| `docs/zapret-dev-runbook.md` | banner now states explicitly that Windows has no host engine and `winws.exe` must not be fetched |
| `CHANGELOG.md` | iteration 60 block |
| `docs/working/nekotui-rs-iteration-60-working.md` | the living document |
| `docs/iteration_reports/nekotui-rs-iteration-60-report.md` | this report |

**Not changed:** the key table, the container image, the schema, the `+`/`shift+<n>` bindings, and the
engine snapshot persistence. A `Failed` snapshot is still recorded and shown in the `m` window; only
its effect on group presence changed.

---

## 4. Important decisions

`ADR-0160` records them in full. The short version:

1. **A probe's slot belongs to its measurement.** The role label is the ownership mark; the
   port-derived container name is why name-based matching could not tell the two writers apart.
2. **A user's `+` is never blocked by a running test.** It takes the next free slot from the bottom;
   the probe sits at the top of the same pool. Only an explicit `shift+<n>` naming the probe's exact
   slot is refused, and the refusal says which keys work.
3. **The deprecated host engine is tried only where it exists** — Linux — **and only when the
   container cannot serve.** A refused call is not a placement failure.
4. **A failed start does not turn the tier off.** The group stays reachable; `z` retries; the header
   does not claim traffic.
5. **Presence and stop are separate predicates.** Presence is "on, in transition, or failed"; stop is
   "on or in transition". Keeping `Failed` out of the stop predicate is what makes `z` a retry rather
   than an off switch.

---

## 5. Checks

All commands were run from the repository root on Windows.

| Command | Result |
| --- | --- |
| `git status --short --untracked-files=all` (at the start) | 3 modified files from the previous agent, no untracked |
| `cargo fmt --all -- --check` | **pass** |
| `cargo check -p neko-control -p neko-tui -p neko-runtime --all-targets` | **pass** after fixing the two inherited gaps |
| `cargo check --workspace --all-targets` | **pass** |
| `cargo test --workspace` | **pass** — every suite green (13/159/16/6/19/9/6/123/201/105/**455**/330/…, 0 failed) |
| targeted new tests | **pass** — `a_probe_target_and_a_strategy_target_name_different_objects`, `an_automatic_start_reuses_a_slot_only_for_the_same_strategy_engine_and_role`, `only_a_running_probe_refuses_a_pinned_slot`, `only_a_placement_failure_is_a_case_for_the_deprecated_host_engine`, `a_failed_start_keeps_the_group_without_claiming_the_tier_is_on`, `the_predicate_agrees_with_the_constructor`, `the_downward_search_takes_the_highest_free_port` |
| `cargo clippy -p neko-control -p neko-runtime -p neko-tui --lib --tests` | **exit 0**; no warning is introduced by this iteration's lines. The inherited `host_engine_backend_exists` missing `#[must_use]` was fixed. Pre-existing warnings in `zapret.rs` (match simplifications, doc backticks, `clone` on `Copy`, a field assignment) remain and are not from this change |
| `cargo clippy … -- -D warnings` | **not a clean gate in this tree** — fails on 20 pre-existing `neko-domain` `doc_markdown` warnings before the touched crates are reached |
| `python scripts/verify-static.py` | **pass** — 234 passed, 0 failed, 1 standing warning about repository build caches |

No test failed at any point of the final state. The static verifier's warning is the standing one,
not a regression.

---

## 6. Manual verification (not run here)

The reported sequence needs a live container tier and the TUI on Windows; this session has neither a
Docker daemon nor the staged GUI. The code paths are unit-tested. The maintainer's first replay
confirmed the group and error-text fixes and produced the top-of-pool follow-up below; the remaining
end-to-end check is short:

1. Open `Zapret`, press `l` on a row and let the sweep run. `docker ps` should show the probe on the
   **top** AUX slot (`2095` with the default base), not `2081`.
2. While it runs, press `+` on a strategy row. Expected: the exit starts on the **lowest free** AUX
   slot (`2081`) beside the probe; the sweep keeps running; no `2081 is removing`.
3. While it runs, press `shift+1`. Expected: it succeeds on `2081`, because the probe is at the top.
   Pressing `shift+15` (the probe's exact slot) is the one case that is refused — with
   `AUX slot 2095 is measuring <strategy>` and the `+` / `shift+<n>` guidance; nothing is removed and
   the strategy is not marked unusable.
4. Force a failed start on Windows (for example, stop the Docker daemon or use a strategy that the
   exit cannot run). Expected: the exit's own error with the container hint; **no** `winws.exe`,
   `Z5` or `just zapret-dev-setup`; the `Zapret` group stays visible and `z` retries.
5. On Linux, repeat a pinned conflict and confirm no `nfqws` host engine is started in response.

---

## 7. Limits and what was not done

* **The top-of-pool follow-up was not replayed live in this session.** The maintainer's first replay
  confirmed the group and error-text fixes; this small change is code-path plus unit tests, and the
  `2095`/`2081` expectation in §6 is the remaining check. No live TUI or container runtime was
  available here.
* **A test still occupies one AUX slot — the top one.** With the default block the probe is on `2095`,
  so `shift+15` is refused while a test runs; `+` and `shift+1..14` are free. A separate range outside
  the block was considered and deferred (ADR-0160's follow-up): it would need its own collision rules
  against the TUN bridge, the chain window and the configured base.
* **A stale exited probe is reused where it lies.** A probe left by a crash on a low slot (for example
  `2081`) is picked up by the next measurement instead of being moved to the top; that keeps the
  container count honest, and the sweep removes it when the new test finishes. A clean teardown always
  takes the top.
* **`Failed` remains a visible engine status.** The group stays reachable, but the header paints `Off`
  and the `m` window still shows the failure. That is deliberate (`z` must retry), but a user who
  reads only the header sees "off" while the group is present. The report states it rather than
  hiding it.
* **A strategy whose token cannot survive the container's command-line file is not retried on the
  host path.** `InvalidArgument` is also the code for a bad pinned port and an ambiguous selector, so
  the fallback must not take over; the error names the strategy.
* **No packaging.** `dist/` was not rebuilt; nothing in this iteration changes the released binary's
  behaviour until the next `just package-windows`.
* **`cargo clippy -D warnings` is still not a clean gate** because of pre-existing warnings in
  `neko-domain` and `neko-import`. The touched files add none.

---

## 8. What matters for the next iteration

1. **Do not add a second role match.** Any new exit read/write must go through
   `reusable_exit_port`/`exit_matches`/`pinned_probe_conflict`, or the port-name collision comes back.
2. **The fallback is opt-in by error code.** A new `ErrorCode` must be added to
   `host_fallback_applicable` deliberately, with a test, or it will not retry on a host engine.
3. **Group presence is not the same question as "is the tier on".** `zapret_entry_present` may be
   true for `Failed`; `zapret_toggle_stops` must stay narrower. Adding `Failed` to `zapret_enabled`
   would silently turn `z` into "stop" on a dead tier.
4. **A failure snapshot is published by the coordinator on purpose.** Fix the reader, not the
   publisher: `last_error` is the only place the user can see why the start failed.
5. **The stale-engine text lives in `HostEngine`'s placeholder and in any doc that still tells a user
   to fetch `winws`.** The platform predicate is the one gate; the runbook banner is the doc guard.
6. **The allocation direction is part of the contract.** A channel searches the AUX block upward
   (`allocate_exit_port`); a probe searches it downward (`allocate_probe_exit_port`). A new exit kind
   must choose a direction deliberately, or the test/probe collision returns at `2081`.
7. Next free ADR number: **0161**.
