# ADR-0045: A strategy is never auto-activated, and the AUX keys are what start an exit

Status: Accepted
Date: 2026-09-28

Supersedes: ADR-0040 decision 2 — the strategy a user last chose is **no longer** remembered, and the
"remembered, else the persisted active row, else the first row" chain becomes "the row the cursor is
on, else the row the engine reports as active, else nothing". The *sweep* half of ADR-0040 (decision 1)
is untouched.
Extends: ADR-0042 decision 1 (a zapret exit is AUX-only) — that ADR decided the rule and said the
refusal must be *visible*; this ADR is the UI half of it. Also extends ADR-0044 (the container exit is
the main path) by giving the TUI a way to start one.

## Context

ADR-0044 moved `enable` onto the container exit and left the host engine as a labelled deprecated
fallback. The TUI's virtual `Zapret` group then went live, and three reports came back from one
session, in the user's words:

1. «во первых активируется стратегия запомненная последняя — что не верно, это устаревшее поведение;
   сейчас стратегия может не включаться совсем по умолчанию, когда группу включаем»
2. «включение по enter идет — не должно работать; тут должны работать только shift+= и shift+номер,
   а если жмем enter, то модалку показывать — предупреждение, что если хотите включить, используйте
   aux хоткеи»
3. «также в окне `m` в списке aux должны быть и zapret стратегии — там только указываем, какой
   локальный порт на какую стратегию идет, а не адрес исходящего сервера»

### Why the first report is a reversal and not a preference

ADR-0040 decision 2 added the remembered strategy for a good reason: `disable` clears the catalog's
`active` column, the fallback chain ended at `strategies.first()`, and a user who had imported 74
strategies was told «при включении zapret `z` — сразу активируется стратегия первая». Remembering the
last choice was the smallest change that answered it.

That reasoning no longer holds, because **what "activating a strategy" now means has changed**. Under
ADR-0040 the engine was one host process and a strategy was a document handed to it: a wrong default
cost one keystroke to correct. Under ADR-0044/ADR-0042 enabling a strategy **starts a container exit**,
which is a per-strategy traffic path occupying an AUX channel. A plane that silently picks a strategy
therefore picks a **traffic path** on the user's behalf — and the remembered rung made that strictly
worse than the first-row rung it replaced, because it re-armed *the previous session's* choice at the
moment the user was least likely to be thinking about which one it was.

So the remembered rung and the first-row rung are both **removed**, and `None` becomes a legitimate
answer rather than a failure to be papered over. The caller turns it into a notice that names the keys
which choose a strategy, and the notice distinguishes an empty catalog (import one) from a catalog
nobody has chosen from (choose one) — collapsing those two sent a user who had already imported
seventy strategies looking for a missing import.

### Why the second report is not a duplicate of ADR-0042

ADR-0042 decision 1 established that a zapret exit can never be the Primary. It also said the refusal
must be visible rather than a silent no-op. What it did not settle is *which key* the refusal sits on,
and the answer is not obvious: `Enter` in the `Zapret` view had been a working alias for "start this
strategy", and removing it loses a convenience.

Keeping it was the worse option. `Enter` is the most-pressed key in the interface and it means "make
this the Primary"; leaving it as an alias for the AUX toggle would make **the one key that must never
promote a strategy the quickest way to start one**. The refusal is therefore raised as a *modal* rather
than a notice — the user pressed a key that did nothing and has to be told what to press instead, in the
place their attention already is — and it names the two keys that do work.

## Decision 1 — `None` is the answer when the user has not named a strategy

`UiState::active_zapret_selector` becomes:

```text
the cursor's row, while the virtual view is open and the cursor names a live strategy
else the row the engine itself reports as active
else None
```

The catalog's `active` rung stays and is not a memory of a choice: it is what the *machine* reports,
and it survives only to carry an upgrade forward from a database written before the remembered column
existed (ADR-0040 decision 2's own carve-out). `last_strategy_id` remains a column and remains written
by `zapret_set_active`; nothing reads it for this purpose any more.

## Decision 2 — `Enter` on a strategy row refuses, and the AUX keys carry the action

`Enter` raises `ModalState::ZapretAuxOnly`, which says why (a zapret exit is AUX-only) and what to
press instead. It is dismissed by `Enter` as well as `Esc`: nothing is being confirmed, and a modal
whose only dismissal is `Esc` traps the user in the one interaction where the obvious key does nothing.

`+` and `shift+<n>` in the `Zapret` view mean what they mean on a server row — "make this reachable as
an AUX channel", pressed again to take it away — because the two views must not teach different hands.
`Action::ToggleAux` / `ToggleAuxPinned` therefore dispatch on `state.zapret_view`, and the strategy path
is `zapret_aux_toggle`.

**The view's refusal list is part of this decision, not an implementation detail.** `perform_action`
runs a guard — `state.zapret_view && is_server_row_action(action)` — *before* the dispatch, and its job
is to stop a key from acting on a server row the user cannot see in this view. The two AUX keys were
given an arm in the dispatch and left on that list, so the guard swallowed them first and the keys
answered "that acts on a server row · ] to go back to a server group first" — inside the very view they
were written for, with the handler behind the guard unreachable. The list is therefore a claim about
which keys have **no** zapret meaning, and the two AUX keys do not belong on it. `shift+l` still does: a
strategy has no LAN to share, and starting an exit for it would be the wrong answer to a key that never
asked about exits. `l` stays on the list and is spared by the caller instead, because inside the view it
is the strategy sweep — the same rule reached two ways, and the reason both are worth stating is that a
reader who sees only the list will otherwise collapse them.

## Decision 3 — a pinned slot names a *published* port, and the mapping lives in one place

`shift+<n>` starts the exit on the n-th port of the exit range: slot 1 is `exit::HOST_PORT_BASE`
(12081), and the span is 15 ports — one per AUX slot the runtime can hold, which is why
`exit::HOST_PORT_SPAN` has the value it does.

The mapping is `neko_control::exit_slot_port`, not arithmetic at the call site, for the same reason the
other two ranges are allocated in the control layer: a caller that re-derives a port range is a second
source of truth for it, and the failure mode is silent — two ranges drift into each other and the
product binds a port it did not mean to. `exit_up` additionally *refuses* a caller-supplied port outside
the range, because the ranges abut and the door that takes a number from a keystroke is the one that
needs the check.

Note that this is **not** the 208x AUX range. A pinned slot chooses where the container is published;
for an exit, the port an application connects to *is* that published port, because an exit is a local
SOCKS listener rather than a member of a multiplexed AUX inbound.

## Decision 4 — the `m` window shows the exits as `local endpoint → strategy`, and distinguishes three states

The `m` window's AUX list gains the zapret exits, rendered `AUX 127.0.0.1:<port> → <strategy>`.

An exit has **no outbound address** — its traffic leaves through its own container — so the
address-shaped column a *server* row carries, the remote `host:port`, would be a lie here. What it
does have is a **local listener**, and that is what the row prints: the whole string a user pastes into
a universal SOCKS client. The two were conflated at first and the row showed the bare port, on the
reasoning that any address in this column would be invented; the user's answer was that `12081` is not
something a client can be pointed at, and they are right — `127.0.0.1` is not invented, it is the
address the port is actually published on. The distinction the original reasoning was reaching for is
between the *remote* endpoint (absent, and must stay absent) and the *local* one (present, and is the
whole point of the row).

The three states are kept distinct rather than collapsed:

| State | Rendered |
|---|---|
| not read yet (`zapret_exits` is `None`) | `(exits not read — open this window again)` |
| read, none running | `(no exits)`, plus the carrier guidance when there is no runtime |
| read, rows | one `AUX 127.0.0.1:<port> → <strategy>` line each, with the runtime's state word when stopped |

Collapsing the first into the second would have this window claim "no exits" on a machine whose
container daemon is simply stopped — the one reading a user would act on by rebuilding something that
was never broken. The list is read when the window opens and on `r`, not on its one-second tick,
because listing containers spawns the runtime's own CLI and the list changes only when the user acts.

The string comes from `ZapretExitRow::endpoint`, the sibling of `ZapretExit::endpoint`, so the CLI's
`endpoint` line and this row cannot drift apart — they read it from different structs at different
moments, and a duplicated `format!` would fail as a user pasting a port with no host into a client.

## Decision 5 — `z`-on **arms** the tier; it does not activate a strategy

The first version of Decision 1 left `z`-on with no strategy to activate, and it reported "no strategy
chosen" and did nothing — which the user rejected outright: *«у нас в новом поведении, где
роутер-контейнер, она и не должна быть выбрана, и не должна включаться просто при открытии виртуальной
группы»*, followed by *«`z` когда включаем группу — то должно показывать группу, проверяя, что подсистема
контейнера-роутера доступна, а когда отключаем по `z` — то нужно все aux zapret отключить»*.

That is a real state, not a workaround, and it is new because the placement is new. Until ADR-0044 the
raw tier *was* one host process configured **from** a strategy document — `Daemon.Run` loads it before
binding the socket — so a strategy-less "zapret mode" genuinely did not exist to enable, and ADR-0040
recorded that the user accepted («тогда приемлемо»). The container placement removes the premise: there
is no host-side engine process, each strategy runs in its own container exit, so the tier can be **on**
with nothing steering.

So:

* `ZapretEngineStatus::Armed` names it. `Running` would be the claim ADR-0037 forbids — nothing is
  touching a packet. `Idle` is wrong too, and the difference is the reason the variant exists: `Idle`
  means the tier is off and its strategies are unreachable; `Armed` means the placement has been
  **verified available** and the strategies are reachable through it, with no exit started yet.
* Arming **verifies first**. It reads `exit_status()` and refuses with `UnsupportedEnvironment` and
  `ZapretExitStatus::advice` as the message when the runtime, its daemon or the image is missing.
  Arming a tier whose placement cannot serve would leave the user with a lit control and no way to use
  it, which is the same class of lie as claiming `Running`.
* Arming starts **no** exit and names **no** strategy. `armed_snapshot` clears `active_strategy_id`,
  `engine` and `pid`, bumps `generation`, clears `last_error`, and **carries `last_strategy_id` over
  untouched** — arming is not a choice, so it does not write the column that records one, and clearing
  it here would be a `disable`'s job performed by an operation that only turned the tier on.
* **"On" and "steering" stop being the same question**, and the split is load-bearing in both
  directions. `UiState::zapret_enabled()` is the wide one and drives the virtual group's presence and
  the `z` toggle: deciding those on `zapret_active()` would make the group vanish the instant the user
  armed it, taking the strategies with it — and the group is the only route to them.
  `UiState::zapret_active()` stays the narrow one, and `zapret_plane_held()` deliberately excludes
  `Armed`: an armed tier has no packet filter loaded anywhere, so counting it as holding the path would
  refuse TUN on a machine where the two cannot actually collide. The conflict appears when an exit
  starts, and that path raises the confirmation.
* `z`-off is `disable`, which already tears down **both** placements in the order that cannot strand
  anything, and treats "there is no container runtime on this machine" as the proof that there are no
  exits rather than as a failure — the opposite would make `z`-off fail on every machine without Docker.
* Arming starts no process, so **no TUN confirmation is raised on this path**. The exclusion is about
  two planes steering packets and an armed tier steers none; the conflict is checked where an exit
  actually starts.

## Consequences

* `enable` gains a sibling, `enable_at(selector, port)`, and the wire's `ZapretEnable` gains an
  optional `port`. Absent means "nekotui chooses", which is what every earlier client sent, so
  `serde(default)` keeps an older payload valid.
* Three routes are added: `GET /v1/zapret/exit`, `POST /v1/zapret/exit/down` and `POST /v1/zapret/arm`.
  The second exists because several exits can run at once (ADR-0042 decision 2, Р9), so turning one
  strategy off must not be `zapret_disable` — which stops the whole raw tier. The third exists because
  arming is not a strategy choice, so it cannot ride on `enable`.
* `zapret_aux_toggle` re-reads the exit list before deciding, because whether the keystroke starts or
  stops depends on whether an exit already runs that strategy and the cached list can predate the
  user's own last action. Starting a *second* exit for one strategy is the one outcome this toggle
  must not have.
* Moving a strategy from one slot to another is a stop and a start, in that order. `exit_up` removes
  only the container at the target name, so starting first would leave the strategy answering on two
  ports.
* Exit rows match by **strategy name**, because that is what an exit carries in its container label.
  Two strategies sharing a name are therefore indistinguishable in this list; the catalog already
  reports duplicates through `duplicated_names` and `resolve` refuses an ambiguous selector, but a
  lookup handed one row cannot recover the distinction.
* The `status` CHECK on `zapret_engine_state` has to admit `armed`, which SQLite cannot do in place, so
  `0008` rebuilds the table. **A rebuild restates the table in full**, and the first version of `0008`
  was written from the schema as it stood *before* `0007` — so it silently dropped `last_strategy_id`,
  and every read of the engine slot failed with `no such column: last_strategy_id`, taking `z` down with
  it. Two lessons are recorded here rather than only in the file:
  - `CURRENT_SCHEMA_VERSION` had been left at **7** when `0008` was added. It is now **9**, and the
    reason the miss mattered is not cosmetic: `prepare_migration_backup` compares against it, so the
    pre-migration backup was skipped for the very migration that turned out to need one.
  - A migration is applied **once and never revisited**, so correcting `0008` cannot repair a database
    that already ran it. The repair is a separate numbered step,
    `repairs/0009_zapret_last_strategy_restored.sql`, and it lives in `repairs/` rather than
    `migrations/` because the files there are the recipe for building the **current** schema from empty
    — `scripts/verify-static.py` applies them in order as a gate — and an unconditional
    `ADD COLUMN` for one broken shape is not part of that recipe. The guard is a `PRAGMA table_info`
    probe in Rust, because SQLite has no `ADD COLUMN IF NOT EXISTS` and an unguarded one would be a hard
    error on every correct database.

## Open items

* **A strategy the deprecated host engine serves ignores the port.** `enable_at` falls back to
  `enable_host_engine`, which owns no published port. The outcome's placement says which path ran, so
  the caller can see it, but the pinned slot is silently meaningless on that path.
* **The exit path still does not consult the TUN exclusion.** `exit_up` never reaches the coordinator,
  so a container exit can be started while TUN holds the packet path — the reverse direction of the
  exclusion ADR-0043/ADR-0039 enforce. The TUI is conservative here (`zapret_aux_toggle` raises the
  same `PlaneSwitch` confirmation `z` does), but that is a UI guard, not the backend refusal. Named in
  `zapret-container-router-handbook.md` §7.0 as open; still open.
* **`stop_runtime` and the containers.** §7.2 of the handbook leaves this as a decision to take
  deliberately: either reset stops the exits too (clean, slower) or they survive it (faster, and
  "reset" stops being complete). Not decided here.
* **An exit is not yet registered as a stored server.** The plan's Ф5 calls this "binding the AUX
  slot" — the exit is already a SOCKS server in substance, but adding it to the server list is still
  manual. Until then the `m` window lists the exits beside the runtime slots rather than *as* them.

## References

* `docs/architecture/zapret-container-router-handbook.md` §7.0–§7.4, §11.5 (Р10)
* `docs/architecture/zapret-aux-scoping-implementation-plan.md` §2.2, §3 (what Ф5 still owes)
* ADR-0039 (a plane switch is decided on the held plane), ADR-0040 (the sweep, and the remembering this
  ADR reverses), ADR-0041, ADR-0042, ADR-0043, ADR-0044
