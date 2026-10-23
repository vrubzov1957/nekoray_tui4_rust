# ADR-0160 — a probe keeps its AUX slot, no host engine is tried where none exists, and a failed start does not hide the group

**Status:** Accepted (iteration 60).
**Date:** 2026-10-23.
**Amends:** `ADR-0052` (its Consequences' **Neutral** clause — the accepted probe/channel collision is
reversed), `ADR-0044` decision 2 (the deprecated fallback gains a platform gate and a failure-scope
gate), `ADR-0037` (a failure is a result, not an off switch).
**Related:** `crates/neko-control/src/zapret.rs`, `crates/neko-control/src/app.rs`,
`crates/neko-runtime/src/zapret/host.rs`, `crates/neko-runtime/src/zapret/mod.rs`,
`crates/neko-runtime/src/coordinator.rs`, `crates/neko-tui/src/state.rs`,
`crates/neko-tui/src/app.rs`, `ADR-0041`, `ADR-0042`, `ADR-0046`, `ADR-0047`, `ADR-0086`.

---

## Context

The maintainer reported, on Windows with a container exit tier (Docker Desktop through WSL2), that one
gesture pair fought over one slot:

1. A strategy test (`l`: the endpoint sweep YouTube/Discord/Google/Cloudflare) ran and worked.
2. Starting a strategy on an **AUX slot** while the test ran failed with the **retired host engine's**
   advice: `the Windows raw-tier engine ('winws.exe') arrives in bootstrap step Z5 … winws is not
   installed at …\dist\windows-amd64\bin\winws.exe; fetch it with 'just zapret-dev-setup'`, followed by
   the container hint that contradicted it.
3. The exit was reported `nekotui-zapret-exit-2081 is removing`; the strategy was recorded **unusable**
   and skipped; the container was removed.
4. The whole virtual `Zapret` group **disappeared visually**, as if `z` had been pressed.
5. It reappeared for a moment and disappeared again.
6. Pressing `z` once more made it stay.
7. Without a test running, everything enabled correctly.
8. The `winws`/`Z5`/`just zapret-dev-setup` text is stale: the product moved fully to Linux-container
   zapret exits, including on Windows.

The code confirmed four causes, all in one path:

* **The slot collision.** An exit's container name is derived from its **port**
  (`nekotui-zapret-exit-2081`), not from its role. A test starts a `Probe` exit on the first free AUX
  port. An automatic `exit up` used to reuse a port when the **strategy** matched, ignoring the role, so
  pressing `+` on the strategy being measured re-pointed/removed the probe; and the sweep's teardown
  targeted the port alone, so it could remove the channel that had taken the port back. `ADR-0052`
  recorded that collision as accepted ("Neutral").
* **The stale fallback.** `enable_at` treated **every** exit failure as "the container tier cannot
  serve" and tried the deprecated host engine. On Windows `HostEngine::new` is the refusing
  placeholder, so the user got bootstrap-step Z5 advice on a machine where the exit tier is the whole
  product.
* **The disappearing group.** `Command::ZapretApply` publishes the resulting engine snapshot on the
  watch **including a failure**, the control layer bridges it as `Event::ZapretEngineChanged`, and the
  TUI writes it into `state.zapret` verbatim. `UiState::zapret_enabled` does not include `Failed`, so
  the virtual entry left the navigation walk with no keystroke behind it. That is report points 4–5;
  point 6 is the same loop once the sweep stopped failing.
* **The blink.** `zapret_entry_present` consulted only `zapret_enabled`, which also excludes
  `Starting`/`Stopping`; a transition could hide the group even before the failure arrived.

## Decision 1 — a probe's slot belongs to the measurement that started it

The role is already a container label (`nekotui.zapret.role`, `ADR-0052`), so the rules use it rather
than inventing a second ownership mechanism:

* **Automatic allocation** reuses a port only when **(strategy, engine, role)** all agree
  (`reusable_exit_port`). A channel and a probe running the same strategy are different objects; a
  strategy on the other engine is a different container (`ADR-0086`).
* **A pinned start** (`shift+<n>`) on a slot held by a **running probe** is refused with
  `ErrorCode::Conflict` *before anything is removed* (`pinned_probe_conflict`). The wording is
  `release_aux_exit`'s verbatim, because it is one fact with two entry points. The detail names the
  keys that work: `+` for the next free slot, `shift+<n>` for a different named slot.
* **A measurement** tears down `ZapretExitTarget::Probe { port }`, which requires
  `record.role.is_probe()`. It can no longer remove a channel that took the port back.
* `ZapretExitTarget::Strategy` matches **transport only**. A `+` toggle or a share operation therefore
  cannot stop a probe, which is what `ADR-0052` Decision 2 already meant at the reader level.

A stale **exited** probe on a **pinned** slot is not a conflict: the ordinary re-point removes it and
starts the channel on that slot, which is what a dead instrument deserves. An automatic start reuses a
stale probe's own port instead (see the follow-up below).

### Follow-up in the same iteration — the probe allocates from the top of the pool

The first version of Decision 1 still allocated the probe from the **first** free AUX port. The
maintainer's live replay showed that the original collision was gone but the test now occupied exactly
the slot `+` was about to use: `AUX slot 2081 is measuring …` when fourteen other slots were free.

The fix is a direction, not a second pool (the maintainer's constraint: a small change inside iteration
60, and a rare conflict at the top is acceptable). A **channel** allocates from the bottom
(`allocate_exit_port`, `ports::allocate_reserved`); a **probe** allocates from the top
(`allocate_probe_exit_port`, `ports::allocate_reserved_down`). With the default block that is `2095`
first. The two writers therefore meet only when the pool is nearly full, where a refusal is the honest
answer, and `+`/`shift+<n>` on the ordinary slots keep working while a test runs. A separate range
outside the AUX block was considered and deferred: it needs its own collision rules against the TUN
bridge, the chain window and the configured base, which is materially more surface than this defect
justifies.

## Decision 2 — the deprecated host engine is tried only where it exists, and only when the container cannot serve

Two gates, in this order:

1. **The platform.** `neko_runtime::zapret::host_engine_backend_exists()` is `cfg!(target_os = "linux")`,
   placed beside the two `HostEngine` arms it describes. A test builds `HostEngine::new` and asserts the
   predicate and the constructor agree, so the two cannot drift. On Windows/macOS the exit's own failure
   is the answer, carried with `with_container_tier_hint` appended.
2. **The failure's scope.** `host_fallback_applicable(code)` admits only failures where the container
   placement itself could not serve: `UnsupportedEnvironment`, `ExternalProcessFailed`, `Timeout`,
   `NotFound` (a missing image among others), and the strategy/compile refusals
   (`ZapretCapabilityUnsupported`, `ZapretIncompatibleField`, `ZapretLuaUnknownFunction`,
   `ZapretAssetMissing`). It **refuses** `Conflict`, `PortBusy`, `InvalidArgument`, `Cancelled` and the
   store's errors: those are the call's answer, not proof that another placement should take over. On
   Linux, retrying a refused pinned slot as a host engine would start `nfqws` over a live tier on a
   slot the refusal had just protected.

## Decision 3 — a failed start does not turn the tier off, and does not hide the group

`Failed` is a **result**: a start failed. It is not an off switch, and it is not the user pressing `z`.
The rules are split so each surface answers its own question:

| Predicate | Question | `Failed` |
| --- | --- | --- |
| `zapret_entry_present` | is there a virtual group? | **yes** — the route to retry stays |
| `zapret_enabled` | is there a tier to stop? | no |
| `zapret_plane_held` | is a packet filter loaded? | no |
| `zapret_toggle_stops` | does `z` stop or arm? | no — `z` **arms (retries)** |

`zapret_entry_present` is therefore `zapret_enabled() || zapret_plane_held() || status == Failed`:
"on, or its last attempt failed". `Starting`/`Stopping` are present through `zapret_plane_held`, so a
transition cannot blink the group either. Only `Idle` and an explicit disable remove it. The `z`
semantics are unchanged and pinned by tests: on `Failed` the key arms again; on `Armed`/`Running`/
`Starting`/`Stopping` it stops.

The header's `ZapretControl` still reads `zapret_enabled`, so a failed tier paints `Off` while its group
stays reachable — that is the honest reading (nothing is steering; the next `z` is an attempt to turn it
on), and the group is navigation, not a claim that a packet is being touched.

## Consequences

**Positive.**

* A running measurement and a user's `+`/`shift+<n>` cannot destroy each other. `+` takes the next free
  slot from the bottom, the probe sits at the top, and both coexist; a pinned start on the probe's slot
  is refused by name and changes nothing. Only a nearly full pool makes the two meet.
* The sweep cannot remove a channel that legitimately took its port back.
* The `winws`/`Z5`/`just zapret-dev-setup` text cannot reach a user on a platform with no host backend.
* On Linux, a slot conflict or a full pool no longer silently starts a host engine over the user's
  tier.
* A failed start no longer makes the `Zapret` group vanish or blink; the user stays where they were and
  can retry with `z`.

**Negative.**

* A strategy whose token cannot survive the container's command-line file surfaces
  `InvalidArgument` and is not retried on the host path. That is deliberate: the same code also covers
  a port outside the exit range and an ambiguous selector, and the fallback must not take over a
  refused call. The message names the strategy, which the user can change.
* `reusable_exit_port` now allocates a second port when a user starts a channel for a strategy that is
  already being measured on another slot. That is one more container for the duration of the test, and
  it is the price of not moving a measurement in flight.
* `Failed` remains in the engine snapshot (it carries `last_error`), so a surface that reads
  `zapret_enabled` alone still says "off". The group is the one place the failure is made recoverable;
  the table and the `m` window show the exit error as before.
* A running test occupies the **top** AUX slot, so a pinned `shift+<n>` naming that exact slot is
  refused for the duration of the test. The lower slots are free and `+` takes the next one; the
  alternative — a second port range — was larger than the defect justified.
* A **stale exited** probe is reused where it lies rather than moved to the top: the container already
  exists, and the sweep removes it when the new measurement ends. A clean teardown always starts the
  next test at the top.

**Neutral.** `host_fallback_applicable` is a positive list rather than a negative one: a new error code
does not silently gain a host-engine retry. Adding one is a deliberate edit with a test.

## References

* `crates/neko-control/src/zapret.rs` — `reusable_exit_port`, `pinned_probe_conflict`,
  `allocate_exit_port`, `allocate_probe_exit_port`, `host_fallback_applicable`, `enable_at`,
  `with_container_tier_hint`, `exit_matches`, `ZapretExitTarget::{Probe, Strategy}`,
  `plan_test_route`'s teardown.
* `crates/neko-runtime/src/ports.rs` — `allocate_reserved_down`, the probe's half of the pool
  search; its test pins the direction.
* `crates/neko-control/src/app.rs` — `release_aux_exit`'s matching refusal.
* `crates/neko-runtime/src/zapret/host.rs` — `host_engine_backend_exists`, its agreement test;
  `crates/neko-runtime/src/zapret/mod.rs` — re-export.
* `crates/neko-tui/src/state.rs` — `zapret_entry_present`, `zapret_enabled`, `zapret_plane_held`;
  `crates/neko-tui/src/app.rs` — `zapret_toggle_stops` and the `z` handler.
* `crates/neko-runtime/src/coordinator.rs` — `Command::ZapretApply` publishes the plane on failure;
  the TUI now treats that plane as "on or failed", not as "off".
* ADR-0037 (do not claim a state you are not in), ADR-0041 (container is the main path; host engine is
  the fallback of decision 2), ADR-0042 (exits are AUX-only and plural), ADR-0044 (the deprecated
  fallback), ADR-0052 (a probe is not a channel; its Neutral clause is reversed here), ADR-0086 (a
  strategy name is unique only within an engine).
