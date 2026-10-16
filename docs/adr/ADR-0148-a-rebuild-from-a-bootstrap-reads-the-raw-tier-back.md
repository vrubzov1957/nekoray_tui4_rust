# ADR-0148 — a rebuild from a bootstrap reads the raw tier back

**Status:** Accepted (iteration 54).
**Date:** 2026-10-17
**Related:** `ADR-0037` (the interface may not claim a state it cannot back up), `ADR-0040`
(`zapret_engine_state` is the raw tier's record), `ADR-0041` (the container exit), `ADR-0048` (the
blue/purple split), `ADR-0117` (the bootstrap stopped carrying subsystem snapshots), `ADR-0044` (the
event stream's replay ring and `ResyncRequired`), `ADR-0144` (a live sidecar is asked whether it is
still a tunnel — the same "ask the machine" rule).

---

## Context

zapret is enabled and steering through its container exit. The app is closed and reopened. The
interface says the tier is **off**: the virtual group is absent and the `z` control is white. The next
`z` then reads the row, sees `running`, and stops a tier the user was trying to start — "the button
lights blue for a second and then white, and my container is gone".

Both halves that could have been wrong were right:

- the store's row said `status=running` with the active strategy and an `updated_at` matching the
  exit's start;
- the daemon's `GET /v1/zapret/engine` answered `running`, and `GET /v1/zapret/exit` listed the exit.

Only the interface was wrong, and the cause is a **constructor that looks complete**:

```rust
let mut state = UiState::from_bootstrap(bootstrap);
```

`from_bootstrap` sets `zapret: ZapretEngineSnapshot::default()`, and that default is
`status: ZapretEngineStatus::Idle`. `Idle` is not an absence — it is the **claim** "the tier is off".
Every predicate downstream reads it as one: `zapret_active()` is false, `zapret_enabled()` is false, so
`zapret_entry_present()` is false (the group vanishes) and `zapret_control()` is `ZapretOff` (white).

The startup path knew this and said so in a comment, calling `refresh_zapret_state` once before the
first frame. But the TUI rebuilds itself from a bootstrap at **three** sites, and only the first was
seeded:

| Site | When it runs |
| --- | --- |
| `run_blocking`'s preamble | once, before the first frame |
| `apply_backend_event`'s `Event::ResyncRequired` arm | on **every** fresh daemon connection |
| `handle_modal_key`'s `ModalState::ConfigImportConfirm` arm | after a config import |

The second is the one the report met, and it is not an edge case: `Client::Remote::events` opens
`GET /v1/events` with no `Last-Event-ID`, the server sets `cursor = 0`, and against a ring whose front
is far ahead that is `Replay::Gap` — so the server answers **every** fresh client with
`ResyncRequired { reason: "event replay gap" }`. The envelope is already queued when the preamble runs,
so it is drained immediately after it: the fresh, correct read is overwritten by the rebuild a moment
later. Deterministic, not a race.

The third site has the same shape and no report yet: a config import replaces the groups, the servers,
the profiles and the rules, and says nothing about the raw tier.

The reason no event repairs the damage afterwards is `ADR-0041`: a container exit is not a coordinator
slot, so the placement writes the store row and emits no `ZapretEngineChanged`. The wrong reading sticks
until something else happens to re-read.

---

## Decision

**1. The read-back is one named function, `seed_after_bootstrap`.**

```rust
fn seed_after_bootstrap(client: &Client, rt: &tokio::runtime::Handle, state: &mut UiState) {
    resolve_runtime_servers(state, client, rt);
    refresh_zapret_state(client, rt, state);
}
```

It reads exactly the two things `BootstrapSnapshot` cannot answer:

- the **raw tier**, because a container exit (or a service daemon) outlives the process that started
  it, so on a fresh process the tier can be live while the coordinator knows nothing of it;
- the **names** of the servers the applied connections point at, because the runtime snapshot carries
  ids and the catalogue holds one group's rows.

**2. It is called at every site that rebuilds `UiState` from a bootstrap** — all three above.

Naming it is what makes the rule checkable. The omission was invisible *in the code that made it*: a
caller that forgets one field looks exactly like a caller that forgot none, because `from_bootstrap` is
a complete-looking constructor and `Idle` is a plausible answer rather than a visible hole.

**3. It is blocking, and that is allowed here.** Every caller is already on a path that blocks —
startup's preamble, an event arm that has just read the bootstrap, a confirmed config import — and
none of them is the draw path or the keystroke path. `ADR-0037`'s "the interface may not claim a state
it cannot back up" is the rule being served; "the draw path awaits nothing" is not being broken,
because this is not the draw path.

**4. A failed read leaves the snapshot as it found it.** `refresh_zapret_engine` and
`refresh_zapret_catalog` write only on `Ok`. A read that did not happen is not an answer, and turning
one into "the tier is off" would be the same lie this decision exists to stop telling.

**5. A finished restore reads the raw tier back, too** (added the same iteration, on the maintainer's
report). The restore is the **second entrance** to the same hole, through the same gap: its whole
zapret half is container-placement writes — `zapret_prepare`'s stops, T8's `enable_at` →
`record_placement_running`, T10's `arm` — and the placement writes the store row and emits **no**
`ZapretEngineChanged`, because the event the interface is pushed is fed by the coordinator's watch and
a container exit is not a slot of that coordinator (`ADR-0041`). A stop in the same window *is*
reported — `disable` reaches the coordinator through `zapret_stop`, which sends
`plane_after(None, Stopped)` = `Idle` — so the one event that arrives says `Idle` over a tier the
restore has already raised again. The footer is right ("… and 1 zapret raised"), the row is right, and
the control is dark.

So `apply_backend_event`'s `OperationFinished` arm reads the tier back for
`OperationKind::LayerRestore`, through the same `refresh_zapret_state` — which also re-reads the
catalogue, because `record_placement_running` moves the `active` flag the row marker falls back to.
The arm already blocked for a `ZapretTest` (`refresh_zapret_catalog`), so this is the same shape of
read in the same place, not a new kind of blocking.

---

## Consequences

- **The interface comes up honest after a reopen, in daemon mode and embedded mode alike.** The group
  is present and `z` is purple over a steering exit, so `z` means what it says.
- **And honest after a restore.** A restore that raises an exit leaves the control lit over it, instead
  of dark over a tier the footer claims was raised.
- **`resolve_runtime_servers` now runs on the resync path**, which it did not before. It is a no-op when
  nothing is unresolved, and it is what `Event::RuntimeChanged` already does — a correction rather than
  a change of intent. It also closes the same hole for the `m` window after a resync, which iteration
  52 fixed on the `RuntimeChanged` path only.
- **A resync costs two more bounded reads**, and a finished restore one more (two, counting the
  catalogue). The resync already blocked twice (`bootstrap`, `service_status`); the restore's arm
  already blocked once.
- **`zapret_exits` and `zapret_router_strikes` are still reset by a rebuild.** That is *honest* rather
  than wrong — `None` is "not looked", not "none" — and the periodic router check refills the strikes
  within `ROUTER_CHECK_INTERVAL` (5 s). Named here rather than fixed, because "not looked" is the
  correct value for a surface that has not looked.
- **The other direction is left open**: `exit_down` does not rewrite the engine row, so the row can say
  `Running` while nothing steers. That is a real gap and it is the *opposite* direction from this
  report; it has a deliberate mitigation (the colour reads the exit list). Not touched — and it was
  **observed live** on the machine that reported the defect during this iteration; see the report's §7.
- **The deeper cause is named, not fixed.** The container placement is the raw tier's *main* path and
  it does not publish to the event stream, which means every client is only as fresh as its last read.
  Reading back at the points this decision names fixes the interface; it does not make the placement
  report itself. A CLI `zapret enable` against a running daemon is still invisible to a connected TUI
  until something re-reads. That is the next iteration's candidate, and it is an architecture decision
  (who owns the truth — the coordinator's plane or the store row) rather than a patch.

---

## Rejected

- **Preserving `state.zapret` across the rebuild instead of re-reading it.** Cheaper, pure, and it is
  what the arm already does for `traffic`/`graph`/`flash` — but it is wrong for two of the three resync
  reasons. `backend instance changed` means the state belongs to a *different* daemon, and
  `client event lag` means events were missed, and a missed `ZapretEngineChanged` is exactly a change to
  this field. Re-reading is right in all three cases.
- **Making the fresh connection stop producing a `ResyncRequired`** (a server-side `cursor = None`
  case). It would remove today's trigger but not the defect: the same arm runs on a lagged client and on
  an instance change, and it would still wipe the raw tier. The client's handling is what must be
  correct.
- **Putting the raw tier into `BootstrapSnapshot`.** The project moved *away* from subsystem snapshots
  in the bootstrap (`ADR-0117`), and the engine has its own route for the reason
  `zapret-open-work.md` §4.2 gives. Adding one back would also make the bootstrap a machine snapshot,
  which is the thing it deliberately is not.
- **Making the omission a compile error** by removing `from_bootstrap` from the crate's surface. The
  constructor is legitimately used by tests and by `state.rs`, and a TUI-local wrapper would still be
  skippable by calling the public one. The static guard below is the enforceable half.

---

## Evidence

| ID | Observation |
| --- | --- |
| E-1 | On the live machine in background-service mode, `zapret_engine_state` reads `running` with the active strategy and the daemon's `GET /v1/zapret/engine` answers `running` while the interface shows the group absent and `z` white. The store and the daemon are right; the interface is wrong. |
| E-2 | A fresh subscriber to `GET /v1/events` receives `{"type":"resync_required","data":{"reason":"event replay gap"}}` as its first frame — `cursor 0` against a ring front of `1319052`. |
| E-3 | `app::raw_tier_tests::a_resync_keeps_the_tier_the_backend_reports` drives a real `AppService` over a private root with the engine row written the way the container placement writes it, then applies a real `Event::ResyncRequired`. With the read-back removed the assertion fails `left: Idle, right: Running`; with it, it passes. |
| E-4 | `app::raw_tier_tests::a_bootstrap_alone_reports_the_raw_tier_off` pins the premise: `from_bootstrap` leaves `zapret_enabled()` false, so the read-back is load-bearing rather than decorative. |
| E-5 | `scripts/verify-static.py`'s `check_resync_invariants` adds five assertions. Three mutation probes: deleting the read-back from the resync arm fails the pairing and the ordering assertion; **moving** it before `*state = UiState::from_bootstrap(..)` fails the ordering assertion alone; deleting the restore's read-back fails the restore assertion. |
| E-6 | `check_resync_invariants` requires the set of functions rebuilding from a bootstrap to be exactly `{run_blocking, apply_backend_event, handle_modal_key}`, so a fourth site is a deliberate edit to the check rather than a silent omission. |
| E-7 | `app::raw_tier_tests::a_finished_restore_reads_the_raw_tier_back` assembles the state to the *post-stop* reading the restore's preparation reported, drives a real `Event::OperationFinished` for `OperationKind::LayerRestore`, and asserts the tier comes back `Running`. With the read-back removed it fails `left: Idle, right: Running`. |
| E-8 | The code trace that makes the restore's shape certain: `ZapretService::disable` → `runtime.zapret_stop()` → `Command::ZapretStop` → `zapret_wtx.send(plane_after(slot, Stopped))` — reported; `ZapretService::enable_exit` → `record_placement_running` → the store row only — **not** reported. |
