# ADR-0040: A strategy test is a *sweep*, and the chosen strategy is *remembered*

Status: Accepted
Date: 2026-09-28

> **Decision 2 is superseded — read ADR-0045 before touching it.** The remembered strategy was removed
> on 2026-09-28, together with the first-row fallback, because ADR-0044 changed what "activating a
> strategy" means: it now starts a per-strategy container exit, so a plane that picks a strategy on the
> user's behalf picks a *traffic path* on their behalf. `last_strategy_id` is still written by
> `zapret_set_active`; nothing reads it to choose a default any more. Decision 1 — the sweep — is
> untouched and still current.

Extends: ADR-0037 decision 3 (the engine's snapshot is the authority for "what is running"; here the
authority gains a second, *remembered* field), ADR-0036 decision 2 (the virtual `Zapret` group is a
view — `l` is the first binding whose meaning depends on being in it)
Supersedes: ADR-0035 decision 4's interim rule as far as a bare `z` is concerned (the "persisted
active, else the first" default is replaced by "remembered, else persisted active, else the first")

## Context

The connectivity tester of the handbook's §9.4 was already built — `ZapretService::test`, a fixed
endpoint set, a rate limit that survives a process boundary, a persisted verdict. What did not exist
was any way to *reach* it: no `Client::zapret_test`, no route, no binding. A user who had imported 74
strategies could not tell which of them worked, which is the question the whole raw tier exists to
answer.

Two reports came back from the same session.

1. «в виртуальной группе при нажатии `l` должно последовательно от выбранной стратегии и ниже
   проводить тесты zapret специальные наши — чтобы понять доступна ли стратегия, сколько из скольки
   эндпоинтов … и/или метки `Y+D` (если ютую и дискор доступны) … и запоминать в бд само собой …
   чтобы потом видеть результаты к стратегии.»
2. «при включении zapret `z` — сразу активируется стратегия первая. это приемлемо, но если можно
   сделать чтобы не включалась стратегия первая а просто включался бы режим zapret то было бы
   хорошо — но возможно мы запутались и без включения стратегии никак не запустить — тогда
   приемлемо», refined a moment later to: «если zapret стратегия включается при включении zapret
   режима — то нужно чтобы хотя бы запоминало последнюю … по умолчанию первую включаем, но если
   пользователь ранее когда-либо включал другую — то при следующей активации zapret режима
   активироваться эта должна, а не первая.»

### Why `l` cannot be a plain probe

The probe is an ordinary HTTPS request through the OS stack. It therefore measures **whatever datapath
is currently steering** — it has no way to address a strategy. Testing a strategy without activating
it would report the *incumbent's* result under the candidate's name, which is worse than reporting
nothing: the row would carry a verdict that was never about that row.

So "test the strategies from here down" can only mean **activate → probe → record**, walked one
strategy at a time. That is minutes of work that restarts the engine once per step, and it is why this
ADR exists at all rather than a one-line binding.

### Why `z` keeps activating something

The second report answers itself, and the answer is confirmed by the code: `zapretd`, `nfqws` and
`winws` are configured **from** a strategy document (`Daemon.Run` loads it before binding the socket,
and the daemon's own default is not ours), so a strategy-less "zapret mode" does not exist to enable.
The user accepted this («тогда приемлемо»). What was *not* acceptable is that the strategy was always
the first one, because the TUI had nothing better to offer: `disable` clears the catalog's `active`
column, and the fallback chain ended at `strategies.first()`.

## Decision 1 — `l` in the `Zapret` view is a sweep, and it restores the datapath

`l` inside the virtual group starts an `OperationKind::ZapretTest` that walks the catalog from the
cursor row to the last row, one `sweep_step` at a time:

```rust
ZapretService::sweep_step(selector, cancellation) -> ZapretSweepStep
    // enable → test(refresh = false) → re-resolve → build the step
```

Three properties are deliberate:

* **The start is an id, not a name.** `ZapretEnable` addresses a strategy by selector string because
  that is what a user types; the sweep's request carries a `ZapretStrategyId` because the catalog can
  legitimately hold two strategies under one name (which the catalog itself reports through
  `duplicated_names`), and a sweep addressed by name would stop on the ambiguity partway through a
  catalog the user is allowed to have.
* **`refresh = false`.** The per-strategy rate limit of §9.4 is there to stop a *process* re-probing
  inside a minute; a sweep is one deliberate pass, and asking it to bypass the limit is the only way
  the second half of a 74-strategy walk is not answered from the first half's cache.
* **The datapath goes back on every exit path.** `restore_after_sweep` re-enables the strategy that
  was running when the sweep started, or leaves the plane stopped when nothing was running. It runs
  after the loop, so it also covers cancellation and the first step's failure — and its outcome is a
  phrase in the closing message (`restored` / `left stopped` / `untouched`), because "it worked" and
  "the machine is where you left it" are different facts and a caller that reported only the first
  would leave the user to guess.

The first failure **ends** the walk rather than skipping the row. Continuing would measure every later
strategy against a datapath the failed step never established, and reporting those as their own
results is the same lie a probe-without-activation would tell.

`l` is refused, with a notice, while a plane transition is in flight (`refuse_while_switching`) and
while TUN holds the packet path. The second refusal is not politeness: with TUN up, every step would
be measuring TUN, and the backend refuses the activation for exactly that reason — so the choice is
between a sentence that explains why the sweep cannot run and an operation the user watches fail on
step one.

## Decision 2 — the chosen strategy is remembered, in the row that survives a stop

A new column, `zapret_engine_state.last_strategy_id` (migration `0007`), holds the strategy the user
last chose. Four rules make it do the one job it has:

* **It is written by the only place a strategy is chosen** — `zapret_set_active(Some(id))`, which is
  what `ZapretService::enable` calls. Choosing *is* remembering, so a caller cannot forget to write
  it; a caller that forgot would reproduce the exact defect the column exists to fix, and it would do
  so silently. The write is an upsert, because it must not depend on the engine-state row already
  existing.
* **It is deliberately *not* cleared by a stop.** `zapret_set_active(None)` — what `disable` and
  `teardown` call — clears only the `active` flag. Surviving a stop is the whole point: a column that
  a stop erased would answer the question with the first row, which is the bug.
* **`zapret_save_engine_state` omits it**, and the omission is load-bearing rather than an oversight.
  That is the write a `disable` performs, and a column list that "completed" itself there would erase
  the memory on every stop. A store test pins both halves — survives a stop, cleared by a delete
  (`ON DELETE SET NULL`).
* **The event carries it.** `spawn_zapret_event_bridge` forwards the *runtime's* snapshot, and the
  runtime owns no preference: it answers `last_strategy_id: None`, because the column belongs to the
  store. Forwarding that unchanged would erase the remembered choice on every transition — including
  the stop that must not erase it — and every subscriber would inherit the erasure. The bridge
  completes the snapshot from the store before emitting, at the one place all readers pass through,
  rather than leaving each reader to patch it.

`UiState::active_zapret_selector()` is the reader, and its order is: the view's cursor while the view
is current → the **remembered** strategy (validated against the catalog, since a remembered row can
have been deleted) → the catalog's `active` row → the first strategy. The catalog's flag is the rung
below the remembered column rather than the same one because `disable` clears it; it survives only to
carry an upgrade forward, from a database written before `0007` existed.

## Decision 3 — the sweep is an operation, with a scope of its own

A sweep restarts the engine once per strategy, so two of them running at once would each be pulling
the datapath out from under the other's measurement. It is therefore an `OperationKind::ZapretTest`
begun through `OperationRegistry::begin_test` on the scope `zapret:sweep`, which gives it three things
it would otherwise have to reimplement: progress (`Event::OperationProgress`), cancellation
(`cancel_operation`), and scope-based mutual exclusion (`ErrorCode::TestBusy` for the second start).

The TUI finds the sweep to cancel through its **kind**, not through `operation_matches_action`. That
is deliberate: `l` means a server latency test everywhere except inside the virtual group, and one
action naming both operations would let the two cancel paths reach for each other's work — pressing
`l` on a server group would stop a sweep running behind it.

## Decision 4 — the measurement is persisted and pushed, in one shape

The verdict alone is lossy in a way the user asked about: `overall_outcome()` maps both "8 of 9
endpoints answered" and "nothing answered and something was cut" to `Unreachable`, so a strategy that
nearly works reads the same as one that does not work at all. The row therefore carries a **degree**
alongside the verdict:

```rust
ZapretTestDegree { answered: u32, total: u32, clear_groups: Vec<String> }
```

* **`clear_groups` names only groups where *every* endpoint answered**, and that is the `Y+D` of the
  report. `7/9` alone cannot distinguish "all of YouTube missed" from "one endpoint of each of four
  services missed"; the first says YouTube is blocked, the second says the machine is flaky.
* **It is computed by the runtime while it still holds the probe results** (`ZapretTestReport::degree`)
  rather than derived by the reader, and stored as a comma-separated run of names rather than as a
  bitmask, so the target set is not duplicated anywhere. The encoding is guarded by the runtime's own
  test that the group names are distinct, start with distinct letters, and contain no comma.
* **It is written by the same call as the verdict** (`test_answered`/`test_total`/`test_clear_groups`,
  migration `0006`), so a row cannot carry one without the other.
* **It is pushed per step**, not at the end: `Event::ZapretStrategyChanged { id, update_rev, outcome,
  degree }` — defined since the domain types landed and never emitted — is the strategy-row half of
  §13.3, and it is what makes a minutes-long sweep readable while it runs. The TUI patches the one row
  under the same `update_rev` guard `ServerPatched` uses, so an observation that arrives after a newer
  one cannot move the row backwards.
* **The cell's colour follows the verdict, not the ratio.** A strategy the engine calls unreachable
  while some endpoints answered is still a strategy that does not work, and painting it green on the
  strength of `7/9` would be the row arguing with its own verdict.

## Consequences

* `l` in the virtual group now answers "which of these work", and the answer is per endpoint group
  rather than a single verdict — the thing the raw tier exists to be able to say.
* A sweep is minutes long and restarts the engine once per strategy. It is cancellable, it reports
  progress in the footer, and it always puts the datapath back; but a user who starts one on a
  74-strategy catalog has started a long operation, and the operation's own message says so.
* `z`-on re-activates the strategy the user last chose. The default is still the first row, so a fresh
  install behaves as before; what changes is that stopping and restarting no longer forgets.
* The footer's `l` binding still reads `latency` inside the virtual group, where the key means the
  sweep. The entry notice says what the key does there (`l tests this row and below`); the binding
  table's label is not context-sensitive and is left alone rather than special-cased for one view.
* `zapret_engine_state.last_strategy_id` is a second source of truth next to the catalog's `active`
  flag, and the two answer different questions. The catalog's flag is "what is switched on"; the
  column is "what was chosen". A future surface that conflates them reintroduces the report.
* The sweep's probes go through whatever datapath is steering, which includes the proxy plane if one
  is connected. A latency or speed test running at the same time as a sweep is not refused, and its
  numbers are measured across a datapath the sweep keeps replacing. Recorded rather than guarded: the
  two are different operations on different planes, and refusing every combination is a bigger rule
  than this report asked for.

## References

* `docs/architecture/zapret-embed-tui-work-notes.md` — the two reports, slice S8, the progress log.
* `docs/architecture/zapret-open-work.md` §9.4 — the tester this ADR exposes; the target set, the rate
  limit and `overall_outcome` are unchanged.
* ADR-0037 decision 3 (the engine is the authority for "what is running" — the remembered column is
  the authority for "what was chosen"), ADR-0035 decision 4 (the interim `z` selection, superseded for
  the bare `z`), ADR-0036 decision 2 (the virtual group is a view — which is what makes `l` mean two
  things).
* `crates/neko-control/src/zapret.rs` — `sweep_step`, `ZapretSweepStep`.
* `crates/neko-control/src/app.rs` — `start_zapret_test_from`, `run_zapret_sweep`,
  `restore_after_sweep`, `spawn_zapret_event_bridge`.
* `crates/neko-store/src/actor.rs` — `zapret_set_active`, `zapret_save_engine_state`,
  `zapret_record_test`; migrations `0006`/`0007`.
* `crates/neko-tui/src/app.rs` — `zapret_sweep`, `active_zapret_sweep`, the
  `Event::ZapretStrategyChanged` arm; `crates/neko-tui/src/table.rs` — `zapret_test_display`,
  `clear_group_badge`.
