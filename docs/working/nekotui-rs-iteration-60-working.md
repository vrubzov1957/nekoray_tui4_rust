# Iteration 60 — a running measurement and a channel stop fighting over one AUX slot, and the stale `winws` advice goes

Living document for iteration 60. Started from `HEAD` `7439096` (iteration 59, committed and pushed:
"one reader owns the console, and a LAN-shared exit reaches the network"). The working tree was **not**
clean: a previous agent had left changes in three files (see §2.1), so this iteration continues that
work and finishes it.

> **Numbering.** Completed reports end at **59**, so this work is **60**. The previous agent's changes
> already cite `ADR-0160`, which does not exist yet — it is written in this iteration. Next free ADR
> number after that is **0161**.

## 1. The assignment

The maintainer's report, verbatim in substance (Windows, container exit tier, Docker Desktop through
WSL2):

1. A strategy test (`l` in the `Zapret` view; the endpoint sweep YouTube/Discord/Google/Cloudflare)
   runs and works.
2. Question: what key enables a strategy **on an AUX slot** while that test is running?
3. Starting a strategy on AUX while the test runs fails, with this message:
   `the Windows raw-tier engine ('winws.exe') arrives in bootstrap step Z5 … winws is not installed at
   …\dist\windows-amd64\bin\winws.exe; fetch it with 'just zapret-dev-setup' … a zapret exit is a
   container, so it needs no engine on this host`.
   The exit was reported as `nekotui-zapret-exit-2081 is removing`; the strategy was recorded
   **unusable** and skipped; the container was removed.
4. The whole `Zapret` group disappears visually, as if `z` had been pressed.
5. The group appears for a second and disappears again.
6. Pressing `z` once more makes the group appear normally.
7. Without a test running, everything enables correctly. The suspicion is a conflict between the
   exit/channel start and the running test flow.
8. The `winws` notice is stale and wrong: the product moved fully to Linux-container zapret exits,
   including on Windows. It must not be shown there.

If this cannot be fixed cleanly without a large redesign, the report must say so honestly and describe
the observation precisely.

| # | Task | Done when |
| --- | --- | --- |
| 1 | A running measurement and `+`/`shift+<n>` no longer destroy each other | a test probe on slot N survives a channel start; a pinned start on a slot held by a running probe is refused by name and changes nothing; an auto-allocated channel takes the next free slot |
| 2 | A measurement tears down only its own instrument | the sweep's teardown cannot remove a channel that took the port back (role + port match) |
| 3 | No stale host-engine advice on a platform with no host backend | Windows/macOS never attempt the deprecated host engine; the `winws`/`Z5`/`just zapret-dev-setup` text cannot reach a user there; the container exit's own error is what is shown |
| 4 | The armed tier cannot be switched off by a failed *fallback* | a failed start leaves the tier in the state the user established; the virtual group does not vanish because an unrelated host attempt reported `Failed`; pressing `z` after a failure still means "retry", not "off" unless the tier is really engaged |
| 5 | The answer to "how do I enable on AUX" is in the UI | the refusal / notice names `+` and `shift+<n>`, and the docs say the same |
| 6 | The iteration leaves its artefacts | working doc, `ADR-0160`, CHANGELOG, docs that disagree with the code, report |

## 2. Starting state

### 2.1 Uncommitted work inherited from the previous agent

`git status --short` at the start:

```
 M crates/neko-control/src/zapret.rs
 M crates/neko-runtime/src/zapret/host.rs
 M crates/neko-runtime/src/zapret/mod.rs
```

`git diff --stat`: 3 files, +186/−12. It is one coherent change, and it is **kept** (reviewed against
the code, not trusted):

| Hunk | What it does | Verdict |
| --- | --- | --- |
| `zapret.rs`: new `reusable_exit_port(existing, strategy, role)` | an automatic `exit up` reuses a port only when **(strategy, engine, role)** all match, instead of strategy alone | correct; the old match could hand a channel the probe's port, and a probe the channel's |
| `zapret.rs`: new `pinned_probe_conflict(existing, port)` | a **pinned** slot held by a **running probe** is refused with `Conflict` before anything is removed | correct; mirrors the refusal `AppService::release_aux_exit` already makes |
| `zapret.rs`: `enable_at` fallback gated by `neko_runtime::zapret::host_engine_backend_exists()` | no deprecated host-engine attempt where the backend is the refusing placeholder | correct; this is what removes the `winws`/Z5 text on Windows |
| `zapret.rs`: `exit_down(&ZapretExitTarget::Probe { port })` after a measurement | the sweep tears down only a **probe** on that port, never a channel that took the port back | correct; replaces the port-only target |
| `zapret.rs`: `exit_matches` — `Port` matches any role, `Probe` requires probe, `Strategy` requires transport | the three names now mean three different objects | correct; `Strategy` is what `+`/share use, so a probe can no longer be stopped by a `+` toggle |
| `host.rs`: `pub const fn host_engine_backend_exists() -> bool { cfg!(target_os = "linux") }` + a test that it agrees with `HostEngine::new` | one platform fact beside the constructors it describes | correct; test is valuable |
| `mod.rs`: re-export | plumbing | correct |

**Missing from the inherited work** (this is what remains):

* no `ADR-0160`;
* no CHANGELOG entry, no working document (this file), no report;
* no unit tests for `reusable_exit_port`, `pinned_probe_conflict`, the new `exit_matches` semantics, or
  the fallback gate;
* the inherited change does **not** explain or fix the group vanishing (§2.3);
* `enable_at` still falls back on **any** exit error on Linux, including a `Conflict`/`PortBusy` that is
  not "the container tier cannot serve" — a refused pinned start would be retitled as a host-engine
  attempt (and on Linux could start `nfqws` over the user's tier);
* docs still claim "pressing `+` on a strategy that is being measured replaces the probe exit … and the
  measurement fails" as accepted behaviour (`ADR-0052`, Consequences, Neutral) — now reversed.

### 2.2 The pre-existing role machinery (already committed, not this iteration's invention)

`crates/neko-runtime/src/zapret/exit.rs` already had `ZapretExitRole { Transport, Probe }`, the
`nekotui.zapret.role` container label, `LABEL_ROLE`, `ExitRecord::role`/`is_transport()`, and
`parse_records` reading it. `carrier.rs` already writes it and accepts a `role` in `ExitRun`.
`neko-control` already starts a test's exit as `Probe` (`plan_test_route`) and had `ZapretExitRow::probe`
and `is_connected_channel()`. The TUI already filters probes out of the connected markers. So this
iteration **uses** that mechanism for port allocation and teardown instead of building a parallel one.

### 2.3 Why the group vanishes (the important diagnosis)

This is **not** the sweep turning the tier off (that was `ADR-0052` and is already fixed: `sweep_step`
no longer calls `enable`/`disable`). It is the **deprecated host-engine fallback**, and it is a direct
consequence of task 3.

Chain of events on Windows, verified in the code:

1. A strategy test starts a **probe** exit, on the first free AUX port — the report's
   `nekotui-zapret-exit-2081` (`plan_test_route` → `exit_up_with(..., Probe)`).
2. The user presses `shift+1` (or `+`) to put a channel on AUX. The probe occupies 2081, so the pinned
   start re-points/removes the same **port-named** container (`exit::container_name(2081)`); the probe
   is ripped out from under the running measurement. The start also writes the same bundle directory.
   The container start then fails ("the exit started and stopped"), and the measurement's teardown,
   resolving the same name, can remove whatever took the port back. This is the reported
   `nekotui-zapret-exit-2081 is removing`.
3. `ZapretService::enable_at` (`crates/neko-control/src/zapret.rs:1353`) treats **any** exit failure as
   "the container tier cannot serve" and calls `enable_host_engine` (ADR-0044 decision 2).
4. On Windows there is no host engine: `HostEngine::new` is the refusing placeholder (bootstrap step
   Z5), so `runtime.zapret_apply` fails. The composed error is the reported `winws is not installed …
   just zapret-dev-setup` plus `a zapret exit is a container …`.
5. **The group.** `Command::ZapretApply` in `crates/neko-runtime/src/coordinator.rs:244` **always**
   publishes the resulting plane on the watch channel, including a failure
   (`zapret_wtx.send(plane.snapshot)`), and `plane.snapshot` then has status `Failed`. The control
   layer bridges that to `Event::ZapretEngineChanged` (`spawn_zapret_event_bridge`,
   `crates/neko-control/src/app.rs:4681`), and the TUI writes it straight into `state.zapret`
   (`crates/neko-tui/src/app.rs:5772`). `UiState::zapret_enabled`
   (`crates/neko-tui/src/state.rs:1908`) is `active || Armed || restore-hold`, so `Failed` is **not
   on**, the virtual entry leaves the walk (`zapret_entry_present`), and the group disappears with no
   keystroke behind it. That is report point 4.
6. Report point 5 (appears for a second, then disappears) is the same loop: `z` arms (`Armed`, group
   appears), the still-running sweep's next failing step or the retried `+` fails again, the failure
   event replaces `Armed` with `Failed`, and the group disappears.
7. Report point 6 (`z` again and it stays) is consistent: once the sweep has stopped failing, nothing
   overwrites the freshly armed snapshot.

Consequences for the fix:

* Task 3 (no host fallback where no backend exists) removes the *cause* on Windows.
* Task 1/2 (probe-aware slot allocation and role-aware teardown) removes the collision that made the
  exit start fail in the first place.
* Task 4 is defence in depth: even on Linux, where a host engine **does** exist, a *failed fallback*
  must not erase a tier the user armed. `Failed` is "the tier is on and its last start failed", not
  "the tier is off"; the virtual group must stay reachable so the user can act on it.
* `UiState::zapret_entry_present` currently ignores `Starting`/`Stopping` too (`zapret_enabled` is
  false for them, `zapret_plane_held` is the predicate that knows). So a host-engine transition can
  already make the group blink. Unify presence on the same predicate the toggle uses, extended with
  `Failed`.

### 2.4 The stale `winws` text — where it lives and why gating is the right fix

* `crates/neko-runtime/src/zapret/host.rs` — `HostEngine::new` on non-Linux is the `pending` arm and
  always refuses with the Z5/bootstrap text.
* `crates/neko-control/src/zapret.rs` — `enable_host_engine` is reached from `enable_at` for every
  error, and `explain_deprecated_fallback` otherwise composes the two failures.
* The product no longer needs a host engine on Windows: the exit tier is the main path (ADR-0044), and
  the maintainer confirms even Windows runs it in containers. So the platform fact is
  `host_engine_backend_exists()`, next to the two `HostEngine` arms, and `enable_at` consults it.
* The message `container_tier_hint()` ("a zapret exit is a container …") stays where a container error
  is the whole answer; it is not stale. What is stale is offering `just zapret-dev-setup`/`winws` on a
  machine that cannot and should not have one.

**Open sub-question (resolve before finishing):** on Linux the fallback should still exist
(ADR-0041 decision 2 / ADR-0044 decision 2), but it should be attempted only when the container tier
**cannot serve** — not when the call itself was refused (`Conflict`, `PortBusy`, `InvalidArgument`) or
when the strategy is unusable. Otherwise a pinned start refused because a probe holds the slot would
silently start a host `nfqws` over the user's tier and mark the strategy active. Proposed predicate
`host_fallback_applicable(code)` and tests; document the narrowing in ADR-0160.

## 3. Code map

| File | Role | Change |
| --- | --- | --- |
| `crates/neko-control/src/zapret.rs` | exit DTOs + service: port allocation, start/stop, test planning/teardown, fallback | inherited changes kept; add `host_fallback_applicable` and tests; refine docs; unit tests for the three helpers |
| `crates/neko-runtime/src/zapret/host.rs` | platform `HostEngine` + the new `host_engine_backend_exists` | inherited; keep the constructor/predicate agreement test |
| `crates/neko-runtime/src/zapret/mod.rs` | module exports | inherited re-export |
| `crates/neko-runtime/src/zapret/exit.rs` | `ZapretExitRole`, labels, `parse_records`, `ExitRecord` | no code change expected; tests may be extended if the semantics need pinning |
| `crates/neko-runtime/src/zapret/carrier.rs` | `docker run`, role label, `LIST_FORMAT` | no change expected; verify the label round trip |
| `crates/neko-runtime/src/coordinator.rs` | host-engine watch: `ZapretApply` publishes success **and failure** | probable change: do not let a failed *deprecated* apply replace an `Armed` plane with `Failed`, or make the TUI read `Failed` as still-on; decide with a test |
| `crates/neko-tui/src/state.rs` | `zapret_enabled` / `zapret_entry_present` / `zapret_plane_held` / `zapret_control` | unify group presence on "the tier is on" including `Starting`/`Stopping`/`Failed`; keep `z` semantics (Failed = retry) or document why |
| `crates/neko-tui/src/app.rs` | `z` handler, `PlaneIntent`, exit toggle, notices | check/refine the message for a probe-held pinned slot and for `+`'s auto-allocated slot; no behavioural change expected beyond surfacing the refusal |
| `crates/neko-control/src/app.rs` | `zapret_enable_at`, `release_aux_exit`, sweep driver | verify the pinned path frees a *channel* but refuses a *probe*; `release_aux_exit` must keep returning `Conflict` for a probe |
| `docs/adr/ADR-0052-…` | previously declared the probe/channel collision "neutral" | amend its Consequences to point at ADR-0160 |
| `CHANGELOG.md` | release notes | new iteration-60 entry |
| `docs/zapret-dev-runbook.md` | operator runbook, describes `winws`-era fallback? | check and correct if it still tells a Windows user to fetch `winws` |
| `docs/architecture/zapret-container-router-handbook.md` | design reference | check the probe/channel and fallback statements |

## 4. Hypotheses and how to test them

| # | Hypothesis | How to check | Result |
| --- | --- | --- | --- |
| H1 | The group disappearance is caused by the host fallback's failed `ZapretApply` emitting `Failed`, not by the sweep calling `disable` | read `coordinator.rs:244-273`, `app.rs:4681-4697`, `app.rs:5772-5778`, `state.rs:1908`; `sweep_step` has no `enable`/`disable` (ADR-0052). **Confirmed by code path.** Add a state test that `Failed` keeps the entry present / that a failure event does not remove it. | confirmed (code) |
| H2 | The exit failure in report point 3 is the probe/channel collision on port 2081 | `exit_up_with` removes by **port-derived name**; `plan_test_route` starts a probe on the first free slot; the old reusable-port match used the strategy name only; `exit_down` old teardown used the port. The inherited fix targets exactly this. | confirmed (code) |
| H3 | `winws` text reaches the user only because the Windows host backend is attempted | `host.rs` pending arm refuses with Z5 text; `enable_at` fallback unconditional before the inherited change. | confirmed (code) |
| H4 | The fallback gate is enough to stop the group vanishing on Windows | after the gate, a failed exit start returns the exit error and writes **no** engine snapshot; no `ZapretEngineChanged`; `state.zapret` keeps `Armed`/`Running`. Check by following `enable_at` → `Err(with_container_tier_hint(...))` and the TUI's error-only path (`apply_pending_plane` shows the error, does not touch `state.zapret`). | confirmed (code) |
| H5 | On Linux the broad fallback can now turn a slot conflict into a host-engine start | `enable_at` gates only `host_engine_backend_exists`; on Linux it is `true` for every error. Proposed narrowing + tests. | to fix |
| H6 | `Starting`/`Stopping` also make the group blink | `zapret_entry_present` → `zapret_enabled` → `zapret_active` requires `Running`; `zapret_plane_held` is not consulted. | confirmed (code) |

## 5. Plan and state

- [x] recon: `git status`/`git diff`; the previous agent's work read and reviewed (kept)
- [x] recon: iteration 59 report/working doc read; ADR numbering checked (last is 0159)
- [x] recon: diagnosis of the group disappearance (H1), the port collision (H2), the stale `winws`
      path (H3)
- [x] write this working document (before further edits)
- [x] decide and implement the **fallback scope** (H5): `host_fallback_applicable(code)` so only a
      container tier that cannot serve falls back, never a slot conflict/port-pool/argument refusal
- [x] implement **group stability** (H1/H6): a failed start cannot make the armed tier disappear;
      `zapret_entry_present` is now `zapret_enabled() || zapret_plane_held() || Failed`, and `z`'s
      "Failed = retry" semantics are unchanged and tested
- [x] verify the probe/channel rules end to end and add unit tests:
      `reusable_exit_port` (same strategy+engine+role only), `pinned_probe_conflict` (probe/running —
      yes; exited probe — no; channel — no), `exit_matches` (`Probe` vs `Strategy` vs `Port`),
      fallback gate (platform + error code)
- [x] check the TUI's `+` notice when auto-allocation moves a channel off a probe-held slot: it does
      not move the channel at all — `+` takes the next free slot because allocation skips every
      listed exit's port; the pinned refusal's detail now names `+` and `shift+<n>`
- [x] follow-up from the maintainer's live replay: the original fix still put the probe on `2081`,
      the slot `+` chooses first. The probe now allocates from the **top** of the same AUX block
      (`allocate_probe_exit_port` → `ports::allocate_reserved_down`), while `+` still allocates from
      the bottom; with the default base that is `2095` versus `2081`. A separate range was deferred
      as more surface than the defect justifies (ADR-0160 follow-up).
- [x] update docs: `ADR-0160`, amend `ADR-0052`'s Neutral clause, CHANGELOG, runbook/handbook
- [x] checks: `cargo fmt --all -- --check`, `cargo check --workspace --all-targets`,
      `cargo test --workspace`, clippy (no new warning in the touched files),
      `python scripts/verify-static.py`
- [x] report `docs/iteration_reports/nekotui-rs-iteration-60-report.md`

### 5.1 What was actually changed

| File | Change |
| --- | --- |
| `crates/neko-control/src/zapret.rs` | `host_fallback_applicable(code)` (positive list, with a test on both halves); `enable_at`'s guard is `host_engine_backend_exists() && host_fallback_applicable(code)`; missing `with_container_tier_hint` implemented; `pinned_probe_conflict`'s detail names `+` / `shift+<n>` and the top of the pool; `allocate_probe_exit_port` (top-down) beside `allocate_exit_port` (bottom-up); four unit tests (target roles, allocation, pin conflict, fallback scope) |
| `crates/neko-control/src/app.rs` | `release_aux_exit`'s refusal carries the same actionable detail (one fact, two entry points) and the top-of-pool wording |
| `crates/neko-runtime/src/ports.rs` | **new** `allocate_reserved_down`, the downward half of the same pool search; test `the_downward_search_takes_the_highest_free_port` (highest, next, and `PortBusy` when fully reserved) |
| `crates/neko-runtime/src/zapret/host.rs` | inherited `host_engine_backend_exists`; import fixed in its test module; `#[must_use]` |
| `crates/neko-runtime/src/zapret/mod.rs` | inherited re-export |
| `crates/neko-tui/src/state.rs` | `zapret_entry_present` = on **or** `Failed` **or** a transition held; `a_failed_start_keeps_the_group_without_claiming_the_tier_is_on` |
| `crates/neko-tui/src/app.rs` | comment on the reconcile point brought in line; no behaviour change (the predicate does the work) |

`with_container_tier_hint` was referenced by the inherited `enable_at` but did not exist, so the
inherited diff did not compile. It appends the existing `container_tier_hint()` to the detail: the
message stays the exit's own, and the sentence that corrects the stale engine advice is in the detail
where the command is.

The **top-of-pool follow-up** is deliberately small. A probe is still an AUX exit: a full pool must be
able to answer `PortBusy`, and the role label still owns the slot (ADR-0160). Only the search
direction changed. `allocate_reserved` walks up from the first slot (channels), and the new
`allocate_reserved_down` walks down from the last (probes). That is enough to keep `2081` free while a
test runs, which is what the live replay asked for. A separate range outside `2081..=2095` would have
to be checked against the TUN bridge, the chain window and a user-supplied base; the maintainer's
priority was a small change now, with a rare top-slot conflict accepted.

## 6. Decisions

* **A probe's slot belongs to the measurement that started it.** Not because the port is different,
  but because the container's name is derived from the port: re-pointing/removing by name cannot tell
  the two writers apart. The rules are: automatic allocation reuses a slot only on
  `(strategy, engine, role)`; a **pinned** start on a slot held by a **running probe** is refused
  (`Conflict`, the same wording as `release_aux_exit`); a measurement removes only a **probe** on its
  port. A channel on the same slot is refused by the pin, not silently evicted.
  Reverses ADR-0052's "Neutral" clause, which had accepted the collision.
* **A user's `+` is never blocked by a test just because the test is running.** Without a pinned slot
  it takes the next free AUX port **from the bottom**, while the probe sits at the **top**; both
  coexist. Only an explicit `shift+<n>` naming the probe's exact slot is refused, and the refusal says
  the slot frees itself when the test ends. The two writers meet only when the pool is nearly full.
* **The deprecated host engine is attempted only where a host backend exists.** The platform fact is
  one `const fn` beside `HostEngine`'s two arms; a test pins that the predicate and the constructor
  agree. On Windows/macOS the exit's own error is the answer, with the container-tier hint.
* **The fallback is for "the container tier cannot serve", not for every refusal.** A conflict, a full
  pool or an invalid argument is the call's answer; retrying it as a host engine would take a
  different path on the user's behalf and, on Linux, start `nfqws` over a live tier. Implemented as a
  positive list (`host_fallback_applicable`), so a new error code does not silently gain a retry.
* **A failed start does not turn the tier off.** `Failed` is a result whose last attempt failed:
  the virtual group stays reachable so the user can retry or choose another strategy. Only `Idle`
  (and an explicit disable) removes the group. This is the same rule as ADR-0052/ADR-0037: the UI
  must not claim a state change nobody asked for.
* **One owner of the "may the entry be shown" question.** Group presence reads
  `zapret_enabled() || zapret_plane_held() || Failed`, rather than a second expression that forgets
  transitions; the toggle deliberately stays narrower (`enabled || held`), so `Failed` means "retry"
  and not "stop". The two predicates are adjacent and tested together.

## 7. Risks and what must not break

| Risk | Guard |
| --- | --- |
| a channel can no longer take a slot a stale **exited** probe occupies | the conflict tests only `is_running()`; an exited probe is still removed by the normal re-point path |
| a test loses its probe when the user starts a channel on another slot | probes allocate from the top, channels from the bottom; a channel on another slot leaves the probe alone, and the probe's port is in the reservation set |
| the sweep's teardown leaves a channel that legitimately sits on the probe's port | the `Probe` target requires `role.is_probe()`, so a channel is never removed by a measurement |
| a `+` on a nearly full pool takes the probe's top slot | the reservation set includes the probe, so `+` skips it and reports `PortBusy` when nothing else is free; it never re-points the probe |
| a test on the top slot refuses `shift+15` | accepted: the lower fourteen slots are free, `+` takes the lowest, and the refusal names the slot. A separate range was deferred (ADR-0160 follow-up) |
| a stale exited probe on a low slot is reused | reuse is by strategy, engine and role, so the next test picks it up once; the sweep removes it when that test ends, and a clean start uses the top |
| a stale probe leaks after a crash | `exit down --all` still removes every role; `exit status` lists it, with `probe` visible in the `m` window |
| `z` semantics change silently | `zapret_toggle_stops` and `zapret_entry_present` stay separate predicates: presence is "on", the toggle is "on *and actionable as stop*". Failed → `z` retries arming; Armed/Running/Starting/Stopping → `z` stops. Tests pin both |
| no host engine on Linux is lost by the narrower fallback | `UnsupportedEnvironment`, `ExternalProcessFailed`, `Timeout`, `NotFound` (missing image) and the strategy/compile refusals still fall back; the host path's own test suite stays green |
| a container token the command-line file cannot carry is no longer retried on the host | deliberate: the same `InvalidArgument` covers a bad pinned port and an ambiguous selector, which must not start a host engine; the error names the strategy |
| a stale `Failed` snapshot from a previous session shows the group | the group is shown as a retry path, `zapret_enabled` remains false and `z` arms; no exit or packet filter is claimed |
| a platform predicate drifts from the constructor | the inherited test builds `HostEngine` and compares with `host_engine_backend_exists()` |
| docs keep telling Windows users to fetch `winws` | grep the docs for `winws`, `Z5`, `zapret-dev-setup`; update the runbook/architecture text and record it |

## 8. Check log

| Command | Result |
| --- | --- |
| `git status --short --untracked-files=all` | 3 modified files, no untracked; the inherited change is uncommitted |
| `git log --oneline -15` | `HEAD` = `7439096` iteration 59; last ADR = 0159 |
| `git diff` | reviewed hunk by hunk; see §2.1 |
| code reads: `zapret.rs` (enable/arm/test/sweep/exit/ports), `app.rs` (toggle_aux, release_aux_exit, sweep, plane intents, event bridge), `coordinator.rs:220-320`, `state.rs` (group presence, role predicates), `tester.rs`, `exit.rs`, `ADR-0044/0047/0052` | hypotheses H1–H4, H6 confirmed from code; H5 found as a remaining defect |
| `cargo fmt --all -- --check` | pass (the inherited diff and the new code are formatted) |
| `cargo check -p neko-control -p neko-tui -p neko-runtime --all-targets` | pass; first compile of the inherited diff found two real gaps — the missing `with_container_tier_hint` and an unimported predicate in the host test — both fixed |
| `cargo check --workspace --all-targets` | pass |
| `cargo test --workspace` | pass: every suite green, including the four new `neko-control` tests, the state test, the inherited host-predicate test, and the new downward-search test (`455` in `neko-runtime`) |
| targeted `cargo test` runs for the new names | pass (the four slot/fallback tests; `a_failed_start_keeps_the_group_without_claiming_the_tier_is_on`; `the_predicate_agrees_with_the_constructor`; `the_downward_search_takes_the_highest_free_port`) |
| `cargo clippy -p neko-control -p neko-runtime -p neko-tui --lib --tests` | exit 0; no warning is introduced by this iteration's lines. The inherited `host_engine_backend_exists` missing `#[must_use]` was fixed; pre-existing `zapret.rs`/`neko-domain` warnings remain |
| `cargo clippy … -- -D warnings` | not a usable gate on this tree: 20 pre-existing `neko-domain` `doc_markdown` warnings fail before the touched crates are reached |
| `python scripts/verify-static.py` | `234 passed, 0 failed, 1 warned` — the warning is the pre-existing "repository has no generated build caches" one |
| docs | `ADR-0160` written (including the top-of-pool follow-up); `ADR-0052`'s Neutral clause reversed; CHANGELOG entry added; runbook banner and handbook §1.3/§7.0 corrected |
| maintainer's live replay | confirmed the group and error-text fixes ("группа не закрывается, не дает легаси сообщение, а дает честную ошибку") and produced the `2081` follow-up implemented here |

## 9. Rollback and continuity

If this document is the only thing that survives a context cut, start here: §2.3 is the diagnosis,
§5 records what changed, §6 is the rule set, §7 is what a reviewer must not let slip. The iteration is
complete (all plan items checked); the code, tests and docs are **uncommitted** on
`feat/interface-lan-stabilize-20261023`, based on `7439096`. The diff includes the previous agent's
changes — do **not** discard it.

The final report is `docs/iteration_reports/nekotui-rs-iteration-60-report.md`; the only open item is
the maintainer's live Windows replay of the reported sequence (report §6). No packaging was done.
