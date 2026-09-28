# ADR-0037: The raw tier's UI must not claim a state it is not in

Status: Accepted
Date: 2026-09-28

Amends: ADR-0036 decision 2 (the entry's presence, reversed here), ADR-0033 decision 3 (the
teardown contract, extended to the TUI's own quit path)
Extends: ADR-0035 decision 2 (the "live is the engine, not the cache" rule, now applied to the row
marker and the group bar as well)

## Context

A real session against the built TUI produced four reports, and all four are the same failure in
different places: the interface said something the machine was not doing.

1. «при закрытии nekotui не закрывается zapretd а остается висеть и работать когда в embed режиме»
   — closing the TUI left an embedded `zapretd` running.
2. «нажатие на zapret стратегию в виртуальной группе ставит звездочку напротив нее словно оно
   включено а написано внизу что отключено» — a strategy carried the `*` "running" marker while the
   group bar said `engine: off`.
3. «нажатие на стратегию почему-то отключает сиреневую кнопку zapret вверху» — the header control
   lost its purple in the same gesture.
4. «виртуальная группа zapret видна даже когда мы не включили zapret подсистему кнопкой z хотя не
   должна быть видна» — the virtual group was present with the plane down.

Each had a mechanical cause, and none of them was a rendering bug:

* **The quit path counted the wrong planes.** `run_blocking` showed the `QuitRuntime` confirmation —
  the only path that calls `stop_runtime()`, and therefore the only path that awaits
  `Command::Stop` → `stop_all` — only when `effective_connection_count() > 0`. That counts *proxy
  connections*. The raw tier owns none, so a session whose only live plane was a zapret strategy
  fell through to `break`, the process exited, and the actor's own teardown (`stop_all` after the
  command channel closes) is a task nothing awaits. On macOS that is an elevated `zapretd
  --foreground` child with its `pf` anchor still loaded.
* **The marker read a record, not the machine.** `table::zapret_table` drew `*` and the green row
  from `ZapretStrategySummary::active` — a database column written by `ZapretService::enable`/
  `disable` and read back only when the TUI asks for the catalog. `toggle_zapret` set the engine
  snapshot from the reply and never re-read the catalog, so after a disable the star stayed on a
  strategy that had just been stopped, and `zapret_row_select` decided "this row is the running one"
  from the same stale field.
* **The engine's state was never pushed.** `Event::ZapretEngineChanged` and
  `Event::ZapretStrategyChanged` have existed since the domain types landed and **nothing has ever
  emitted either**. The TUI therefore learned of a zapret change only when it had itself caused one;
  a plane that stopped, degraded, or was taken down by the TUN side of the exclusion kept whatever
  snapshot was last written.
* **Presence was unconditional by decision.** ADR-0036 decision 2 made the virtual entry permanent
  on purpose, to keep `[`/`]`, the bar's `i/n` and the header counter from moving under the reader.
  §4 of `zapret-open-work.md` says the opposite, and so does the user.

## Decision 1 — the embedded runtime's quit path tears down every plane it owns

`UiState::runtime_owns_live_plane()` is `effective_connection_count() > 0 || tun_active() ||
zapret_active()`, and `run_blocking`'s quit handler asks *that* before deciding whether the exit is
a plain `break` or the confirmed teardown. `ModalState::QuitRuntime`'s body now names the planes
rather than only sing-box, because the modal is the thing that tells the user what Enter will stop.

The alternative — tearing the runtime down unconditionally on quit in embedded mode — was rejected
as a *behaviour* change rather than a fix: the modal exists so that a user who is about to lose a
connection is told first, and silently stopping a plane the user did not ask to stop is the same
class of surprise this ADR is about, inverted. What was wrong was the predicate, not the modal.

`Command::Stop` → `stop_all` already stopped the raw tier first and already called
`ZapretdEngine::stop_inner`, which for `ZapretPlacement::Embed` signals the daemon's own pid and then
reaps the child. Nothing in the engine needed to change; the call simply never happened.

**Still not covered, and stated so it is not implied:** a `SIGKILL`ed TUI runs no handler at all.
That is the case ADR-0033 decision 5's one-shot `zapretd guard` at embed start exists for, and the
case a *live* orphan is reported rather than hidden.

## Decision 2 — the virtual `Zapret` entry's presence follows the plane

`group_count()`, `group_ref_at()`, `group_ref_position()` and `current_group_ref()` are derived from
one predicate, `zapret_entry_present()` = `zapret_active()`, so the order is `[Zapret] + groups` only
while the raw tier is live and plain `groups` otherwise. `GroupRef` remains the only way to name a
position, and `switch_group_position` now switches on the *reference* rather than re-deriving a real
index by subtracting a constant — with the offset conditional, subtracting one would select the
wrong group the moment the plane stopped.

This **reverses ADR-0036 decision 2**. Its reasoning was sound as far as it went: presence as a
function of runtime state does move `i/n` and the header counter. What it got wrong is the size of
the window. The only thing that changes this predicate is a plane transition, and every plane
transition in this product is either an explicit user action (`z`, `Enter` in the view, the `t`/`z`
switch modal) or a health tick reporting that the engine died — that is, the movement is always
either user-initiated or the report of a real failure, never the UI rearranging itself for no
reason. Against that, an entry that is present while the subsystem it names is off is a standing
claim about the machine, which is worse.

`UiState::reconcile_zapret_view()` leaves the view when the entry goes, and is called once per loop
iteration rather than at each transition: that is the single point where the `z` control, the switch
modal, the engine event and the health tick converge, and four call sites would be four chances to
miss one. Leaving the view *is* the focus handoff §4 asks for — the view never touched
`status.current_group_id`, so the bar and the table return to the real group that was already
selected, with no round trip and no fabricated `GroupId`.

**A consequence accepted rather than hidden:** with no strategies imported, `z` reports the empty
catalog and never brings a plane up, so the empty strategy list is no longer reachable *inside* the
group. §4's "an empty list … must render as one" is still honoured where it is observable — the
toggle's own notice — and `nekotui zapret list` still renders the empty catalog. The alternative
(a sticky "the user once asked for this view" flag) would make presence a second piece of state that
can disagree with the plane, which is the defect this ADR exists to remove.

## Decision 3 — the marker and the bar read the engine, and the engine is pushed

Two changes, one rule: nothing in the raw tier's UI may report a strategy as running on the
authority of a record the TUI has not re-read.

* `UiState::zapret_running_strategy()` answers `Some(id)` only when the snapshot's status is
  `Running` **and** it names a strategy. `table::is_running_strategy` — the `*` marker and the green
  row — and `zapret_row_select`'s "is this the row already running?" both go through it.
  `enter_zapret_view`'s initial cursor prefers it too, falling back to the persisted `active` row and
  then to the first strategy, because a daemon started by something other than this build reports no
  id and is still a plane the user wants to browse.
* `AppService::spawn_zapret_event_bridge` subscribes to the watch channel that already existed
  (`RuntimeHandle::subscribe_zapret`) and emits `Event::ZapretEngineChanged`; the TUI handles it in
  `apply_backend_event` by assigning the snapshot. `zapret_group_text`'s `engine:` field now reads
  that snapshot, and `zapret_engine_label` takes the whole snapshot rather than its `status` alone so
  that a `Running` engine carrying a `last_error` reads `degraded` — upstream's alive-but-not-
  desynchronising case, which is §2 of `zapret-open-work.md`, and which "running" would misreport.
* The catalog is re-read after every toggle (`refresh_zapret_catalog`, split out of
  `refresh_zapret_state`). The engine snapshot is not re-read there: the caller just acted and holds
  the authoritative one. The catalog still matters because it is the fallback `z` offers when the
  engine names no strategy.
* `run_blocking` reads the zapret state **once before the first frame**. The bootstrap carries the
  runtime the coordinator knows about, which on a fresh process is nothing, while the raw tier can be
  live from a previous session; the engine's own report is what decides the control's colour and
  whether the group exists, so without this the first frame said "off" about a machine that was not.

## Consequences

* The four reports are fixed at their causes, not at their symptoms: the teardown happens, the star
  is the engine's, the header control and the bar follow the same snapshot as the star, and the group
  is present exactly while the plane is.
* `neko-control` now has a second watch bridge. It is the same shape as `spawn_runtime_event_bridge`
  and, like it, is spawned from `AppService::new` so a remote client sees the event over the existing
  SSE stream — no route, no wire type and no client method were needed, because the event variant was
  already defined and already serializable.
* `neko-tui` is 54 tests (was 50): the presence/absence round trip, the reconcile, the
  engine-not-catalog marker, the degraded label, and `runtime_owns_live_plane`'s wider predicate.
* **Still open, unchanged by this ADR:** the group-list badge, a strategy details modal, §4's
  "the focus moves to its neighbour" as a *selection* change (it is a view change here), and one
  privileged run on a real machine for the macOS embed spawn/reap path — which is what would exercise
  decision 1 end to end.
* ADR-0036's decision 3 (two cursors, two viewports, one set of bindings) and decision 4 (`Enter` is
  activate / switch / stop-only-if-this-row) are untouched. In particular `Enter` on the row that is
  running still stops the plane; what changed is that the row now says so honestly, and the flash and
  the bar agree with it.

## References

* `docs/architecture/zapret-open-work.md` §4 (the spec restored by decision 2) and §2 (the degraded
  datapath decision 3 now names in the bar).
* `docs/architecture/zapret-embed-tui-work-notes.md` — the work item this closes, and its progress
  log.
* ADR-0033 (placement, teardown and the `stop` contract decision 1 leans on), ADR-0035 decision 2
  (the engine-not-cache rule), ADR-0036 decisions 2 and 3 (one reversed, one kept).
