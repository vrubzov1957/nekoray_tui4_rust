# ADR-0052: A measurement is not a connection — the sweep arms nothing, and a probe exit is not a channel

Status: Accepted
Date: 2026-09-29

Extends: **ADR-0037** ("the raw-tier UI must not claim a state it is not in") from the *engine* to the
*strategy row*, which is where the user found the lie.

Amends: **ADR-0040 decision 1** and **ADR-0045** — a sweep no longer arms each strategy on its way
past. ADR-0045's direction ("a strategy is never auto-activated") is not changed; it is enforced.

Narrows: **ADR-0042 decision 1** — an exit is an AUX channel, *unless* a measurement started it, in
which case it is an instrument. `nekotui.zapret.role` is the label that says which.

## Context

Three of the user's reports are one defect seen from three sides:

> «сейчас тестовые прошедшие помечаются как `-` (подключены), хотя тут должно быть только если aux наш
> транспортный а не тестовый подключён; … почему-то прошедшие зелёным помечены (связаны с первым
> пунктом — считает система их connected ошибочно)»

> «почему-то иногда zapret режим-расширение сам отключается и группа виртуальная пропадает, не поймём с
> чем связано — не должно быть такого, никогда не должен сам отключаться»

**The marker and the green row.** A test starts an exit and tears it down when the measurement ends.
While it lives, that exit is a `Running` container running a strategy and publishing a port — which is
*every field* the `C` column's reader could check. `zapret_exit_connected`, `zapret_exit_marker`,
`zapret_exit_shared` and `zapret_exit_port` all matched on the strategy's **name** and then required
`running && host_port.is_some()`, so a strategy that was merely *being measured* was drawn as connected
and its row painted green. That is precisely the claim ADR-0037 exists to keep out: a state the user
did not establish, reported as theirs.

**The tier turning itself off.** `sweep_step` was `enable` followed by `test`, and that pair was
correct only while the engine was a **host process** — arming it was the only way to put it in the
path. The container placement (ADR-0044) moved the activation *into* the test, and keeping the
`enable` on top of it was not a harmless duplicate:

* **it leaked exits.** `enable` starts an exit on the first free pool port for *that* strategy and
  nothing tore it down, so a sweep of twenty-two strategies left one container per strategy until the
  pool's fifteen slots ran out and the sweep died with `PortBusy`;
* **it overwrote the engine row.** `enable` records the strategy as *the* active one, so a sweep
  rewrote the machine's reported state once per step — and `z` reads that row;
* **it turned the tier off at the end.** The sweep's caller put the engine back by calling `disable`
  when nothing had been active before it, and `disable` stops **every** exit and the host engine. A
  user who had armed the tier and then swept lost the tier: the virtual group left the navigation
  order and the header control went dark, with no keystroke behind it. That is the report, exactly.

## Decision 1 — a step measures and does not arm

`ZapretService::sweep_step` resolves its selector, calls `test`, and re-reads the row. It no longer
calls `enable`; `AppService::restore_after_sweep` and the `activated`/`restored` bookkeeping are
deleted with it. `plan_test_route` already starts the exit a strategy needs — which is what `enable`
was being called for — and `test` tears down the one it started.

The sweep therefore leaves the tier, the exits that were already running, and the engine's own record
exactly as it found them, which is what ADR-0040 said a sweep was and what the implementation had
stopped doing. Nothing can turn the tier off, because nothing in the sweep writes the tier.

## Decision 2 — an exit records *whose* it is, and a probe is not a channel

A new container label, `nekotui.zapret.role`, carries `transport` or `probe`. `ZapretExitRole` is the
type, `ExitRecord::role` / `is_transport()` and `ExitRun::role` are the plumbing, and
`LIST_FORMAT` asks for it.

It is a **container label** rather than a host-side field for the same reason `nekotui.zapret.lan` is:
the container *is* the state, so the fact survives a restart and cannot drift from the container it
describes. It is written on every exit, including a channel, so that "no label" stays a fact about a
container an older build started rather than a value this build might mean anything by.

The default is `Transport`, and that is the conservative direction: an unrecognised or absent role is
one this build cannot claim is a probe, and calling a channel a probe would hide a connection the user
established.

Every per-strategy reader in the TUI is now transport-only — `zapret_exit_row`, `zapret_exit_connected`,
`zapret_exit_marker`, `zapret_exit_shared`, `zapret_exit_port`, and `zapret_strategy_steering`, which
would otherwise have painted the header purple over a tier that was only being measured.
`ZapretExitRow::is_connected_channel()` is the conjunction asked once, so the transport half is applied
to every reader rather than restated at each one. `ZapretService::exit_share` skips probe rows for the
same reason, so the service and the UI agree on what "connected" means.

The `m` window is the one place a probe *is* listed — it is a real container and that window is a list
of what is running — and it is labelled `· test probe` rather than left to read as a channel.

## Decision 3 — the row says `testing…` in the present tense

`TestOutcome::Testing`, its `testing…` rendering and the store's round trip of it have all existed
since the domain types landed, and **nothing has ever set it**. The latency test has always patched the
server it is about to probe to `TestStatus::Running`; a strategy row had no equivalent, so a sweep was
silent for its whole duration and only the finished verdicts appeared.

`AppService::announce_zapret_test` emits `Event::ZapretStrategyChanged` with
`outcome: Some(Testing)` **before** the step measures, and `restore_zapret_row` puts the row back if
the step fails before any observation replaced the announcement. The cancellation path needs no
restore: a cancelled probe returns `TestOutcome::Unknown` and `probe_and_record` writes nothing, so the
step's own patch re-emits the row unchanged.

The announcement carries the row's **own** revision, not a new one — nothing is written, so moving the
revision would make the row claim a change no store made. `apply_zapret_strategy_patch`'s guard is
`>=`, and that is what lets an announcement through at all. It clears the degree, because the previous
run's `x/y` beside `testing…` is the disagreement between a verdict and its numbers that the degree
exists to remove.

A row §9.4's window answers from cache is announced too. Whether the window will answer a given step is
a decision only the service makes, and asking it in advance in the event layer would be a second
implementation of that rule.

## Consequences

**Positive.** The `C` column means one thing again. A sweep cannot turn the tier off, leak a container
per strategy, or rewrite the engine row. The table shows which row is being measured, which is the
difference between a sweep working through a slow strategy and a sweep that has wedged. A leaked probe
is still removable by `exit down --all`, because that target deliberately does **not** filter by role.

**Negative.** `LIST_FORMAT` gained a field, so a `docker ps` template built by an older build and a
parser from a newer one would disagree — handled by `#[serde(default)]` on the row's `probe` field and
by `ZapretExitRole::from_label`'s fallback, both of which read an absent value as the channel. A sweep
costs one extra catalog read per strategy (the row is resolved before it is measured so it can be
announced), which is negligible against a step that spends seconds on the network.

**Neutral.** *(Reversed by `ADR-0160`.)* This ADR first accepted that pressing `+` on a strategy that is
being measured replaces the probe exit with a channel on the same port, and the measurement fails. The
maintainer's report showed what that actually costs: the channel's start removes the probe by the
port's name, the sweep's teardown then removes the channel that took the port back
(`nekotui-zapret-exit-2081 is removing`), and the strategy is recorded unusable — a user's `+` and a
running `l` destroying each other. A probe now keeps its slot until its measurement ends: an automatic
`+` takes the next free slot, a pinned `shift+<n>` on the probe's slot is refused by name, and a
measurement tears down only a `Probe` on its port. See `ADR-0160`.

## References

* `crates/neko-runtime/src/zapret/exit.rs` — `LABEL_ROLE`, `ZapretExitRole`, `ExitRecord::role`,
  `is_transport`, `parse_records`.
* `crates/neko-runtime/src/zapret/carrier.rs` — `ExitRun::role`, `labels`, `LIST_FORMAT`.
* `crates/neko-control/src/zapret.rs` — `exit_up_with`'s role parameter, `plan_test_route`'s `Probe`,
  `exit_share`'s transport filter, `ZapretExitRow::{probe, is_transport, is_connected_channel}`.
* `crates/neko-control/src/app.rs` — `sweep_step`'s call site, `zapret_testing_patch`,
  `announce_zapret_test`, `restore_zapret_row`.
* `crates/neko-tui/src/state.rs` — the transport-only predicates; `crates/neko-tui/src/table.rs` —
  `zapret_test_display`'s `Testing` arm; `crates/neko-tui/src/modal/mod.rs` — the `· test probe` label.
* ADR-0037 (do not claim a state you are not in), ADR-0040 (a test is a sweep), ADR-0042 (exits are
  AUX-only and plural), ADR-0044 (the container exit is the main path), ADR-0045 (never auto-activate),
  ADR-0048 (the header's four states).
