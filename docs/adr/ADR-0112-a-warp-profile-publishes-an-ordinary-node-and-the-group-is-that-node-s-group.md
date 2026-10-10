# ADR-0112 — a WARP profile publishes an ordinary node, and the group is that node's group

**Status:** Accepted — **Superseded by `ADR-0117`** (итерация 39): узел самодостаточен, секреты в `spec_json`. В свою очередь **консолидировано в [`ADR-0135`](ADR-0135-warp-is-an-ordinary-group-a-config-modal-and-a-visibility-toggle.md)** (итерация 46); файл сохранён как датированная история.
**Date:** 2026-10-08
**Introduced by:** iteration 38, second round, from the maintainer's brief: «надо было делать как иные
группы с нодами серверами, а мы слишком провалились в кастомную реализацию как в zapret — поэтому
кучу проблем. поэтому сейчас с какой-то точки зрения откатываемся, используя похожие или идентичные
модели групп с серверами обычными, управляем лишь обёрткой группы (a модалка создания туннеля,
отключение вставки из буфера обмена в группу и возможность скрытия).»
**Rules invoked:** `ADR-0062` (a virtual group is a derived TUI-local view, never a `groups` row — and
this ADR is about *not* needing one), `ADR-0037` (the interface may not draw a capability it does not
have), `ADR-0084` (the subsystem is behind a feature), `ADR-0100` decision 4 (the group is a `Manual`
group named `WARP`), `ADR-0110` (the group's keys are the ordinary group's keys), `ADR-0111` (`Enter`
is the ordinary connect), handbook §7.3 (the `w` algorithm's write-ahead `previous_primary`), §11.3
(a row the user deleted is healed by the next connect), §22.14 (the Primary moves only through
`PrimarySwitch`), §22.16 (a failed down leaves the sidecar running), §22.18 (`Up` = alive **and**
probed), §22.19 (ports are derived, never configured).
**Amends:** `ADR-0100` decision 1 (the catalogue is "a virtual group"), `ADR-0104` decisions 2 and 3
(presence and order), `ADR-0106` (presence is derived from the catalogue), `ADR-0110` decision 1 (the
sweep's key), `ADR-0111` decision 1 (the third case of `Enter`).

---

## Context

Iteration 36 made the `WARP` catalogue reachable by giving it a virtual group, in the shape the
`Zapret` tier already used (`ADR-0036`): a `GroupRef::Warp` the walk synthesised, a TUI-local
`warp_view` flag, its own table, its own cursor and its own viewport. Iterations 37 and 38 then spent
themselves removing the differences that shape produced — a second key map (`ADR-0110`), a connect
that announced itself and accepted instead of connecting (`ADR-0111`), a verdict column the tester
owned.

The maintainer's verdict on that sequence is the brief above, and it is a diagnosis rather than a
complaint: the group kept behaving differently **because it was implemented differently**, and each
iteration removed one symptom of that without removing the cause.

The cause was three ceilings, and each of them was real:

1. **One row.** `neko-store` materialised **one** hidden `servers` row per installation, so the
   catalogue's three profiles were reachable through one node.
2. **One port.** The sidecar's port was a single value in `warp_state`.
3. **One sidecar.** `WarpControl` held one `running`, one `port` and one phase.

Under those, "the group's row" could only ever mean "the one tunnel that is up", which is why the
catalogue needed a view of its own to be visible at all, and why every key in it had to be re-pointed
to act on a profile rather than on a row: there was no row to act on.

The pivot is to remove the ceilings rather than the symptoms, and to let the group fall out of it.

## Decision

1. **A profile publishes an ordinary node.** `WarpService::ensure(profile)` brings one profile's
   `servers` row to its contract and answers its id: a `ServerSpec::Socks` on
   `127.0.0.1:<warp_port_at(base, slot)>`, named after the profile, carrying the dedupe key
   `warp:sidecar:<profile_id>`. It is idempotent by construction, which is what makes §11.3's "the
   next connect heals a row the user deleted" and "the first connect creates it" **one** operation
   rather than two.

   > **Superseded by `ADR-0113` (iteration 38, third round).** The *shape of the row* is wrong and the
   > rest of this decision stands. The row is not a `ServerSpec::Socks` **on** the sidecar — it is a
   > `ServerSpec::Wgx`/`Mu` whose `tunnel` is the Cloudflare endpoint and whose `sidecar` is the
   > loopback address. Publishing the sidecar as the node is what made the table print `SOCKS` on
   > `127.0.0.1:2096` and what made the latency tester measure loopback. The dedupe key, the
   > idempotence, the healing and "one row per profile" are unchanged.
2. **The port is derived from a slot, never stored.** `warp_profiles` gains `sidecar_slot`, and
   `warp_port_at(base, slot)` turns it into a port out of the sixteen-slot block above the AUX block
   (`WARP_SLOTS = 16`, `MAX_BASE_PORT = u16::MAX − AUX_SLOTS − WARP_SLOTS`). §22.19 stands: the port
   is a function of the base and the slot, and the slot is the profile's place in the catalogue, not a
   setting. Sixteen is the plan's own ceiling on simultaneous connections, so the block cannot be
   exhausted by a configuration the runtime could not carry.
3. **The `WARP` group is an ordinary group.** It is the `Manual` group named `WARP` that
   `ensure_group` creates (`ADR-0100` decision 4), holding those rows. Nothing about it is virtual:
   `[`/`]`, the cursor, `Enter`, `+`/`shift+<n>`, `l`/`s`, TUN, the group bar and the group manager all
   reach it through the ordinary machinery, and `GroupRef::Warp` is **deleted** — the walk has one
   virtual entry, `Zapret`, and always did.
4. **The three differences are the maintainer's three, and they are the whole of the difference.**
   * `a` inside the group opens the tunnel-create modal (`ADR-0104` decision 5, `ADR-0109`);
   * a paste inside the group is refused, at the key and at the commit (`ADR-0110` decision 4);
   * the group can be **hidden** — and hiding it is a filter on `UiState::group_order()`, applied
     before the sort so that `group_ref_at` and `group_ref_position` cannot disagree about which rows
     are in the walk. It is one `bool` the session owns (`warp_hidden`), not a persisted preference
     (`ADR-0106`) and not a `groups` column.
5. **`w` shows and hides; showing is a write.** `w` on a hidden group runs `warp_ensure(all: true)`
   and then selects the group, so a group that is shown is a group with its rows — a shown-but-empty
   group would be the interface claiming a catalogue it has not read. `w` on a visible group sets the
   flag and **steps off** the group when the cursor was on it, because the group is a real selection:
   the position is read *before* the flag moves, since afterwards the walk has one fewer entry and the
   same index names a different group.
6. **The two operations that are about a profile move to the `W` window.** The variant sweep and the
   profile removal were the group's own keys because the group was a view of the catalogue. A group of
   nodes has no key that means "act on the profile behind this node", and inventing one would be a
   fourth difference. Both are therefore the `W` window's, which is the channel's window and the one
   place a profile is the subject: the window gains a **cursor over the catalogue**, `t` sweeps the
   profile under it and `d` removes it (through the confirmation `ADR-0104` added). Neither is
   deleted — `ADR-0110` decision 1 says the sweep is not — and the sweep's subject is now the cursor's
   profile rather than "the active one", which was a fact about the single-sidecar ceiling rather than
   about the sweep.

   > **Partly superseded by `ADR-0113` (iteration 38, third round).** The **removal** half stands
   > exactly as written: `d` on the `W` window's cursor, through `ADR-0104`'s confirmation, and the
   > cursor stays because `profile_remove` refuses the active profile and a removal needs a subject.
   > The **sweep** half is withdrawn: `t` and the whole probe plumbing are deleted, because a
   > WARP-specific tester is the thing the maintainer asked to remove, and a `WGx`/`Mu` node is tested
   > by the ordinary `l`/`s`.
7. **The `W` window's report and its list are drawn from different places, on purpose.** The report
   (the doctor's line, the account, the engine, the phase) is pre-rendered into the modal when it
   opens, because the render thread must not do I/O per frame. The profile list is drawn from
   `state.warp_profiles()` — the same catalogue the group's table is drawn from — so the two cannot
   disagree about which profiles exist, and so a `d` cannot be offered on a profile a previous `d`
   removed.
8. **The verdict lives in the `W` window.** `ADR-0111` decision 3 moved the profile's verdict from the
   group's `test result` column into its name cell; the name cell is now an ordinary server row's, so
   the verdict is shown where the catalogue is: as a word (`warp=on`, `warp=off`, `нет ответа`) on the
   profile's line in the `W` window. A word rather than a tick, for the reason `ADR-0111` gives: the
   line is a list of facts, and a tick in it reads as a control.

   > **Superseded by `ADR-0113` (iteration 38, third round).** The window still lists the catalogue,
   > but the list is no longer *verdict-driven*: with the WARP-specific tester deleted there is no
   > verdict to draw, and the row's reachability is the ordinary `l`/`s` result in the group's `test
   > result` column, where every other node's is.
9. **`theme::BROWN` is removed.** It existed for the `WGx` badge the group's own table drew. There is
   no such table, and an unused colour constant is the same kind of lie as an unlit control.

   > **Reversed by `ADR-0113` (iteration 38, third round).** The premise is false: `ADR-0113` puts the
   > `WGx`/`Mu` badge back in the group's table, so the constant is used again and is restored with its
   > original value.
10. **The channel's own on/off stays on the CLI.** `WarpService::toggle` — the §7.3 algorithm with its
    write-ahead `previous_primary` — is still what `nekotui warp up|down|toggle` calls, and it is the
    only caller. In the interface the sidecar is started as a **transparent prerequisite** of
    connecting its node (`AppService::connect_primary` and `toggle_aux` call `ensure_warp_sidecar`
    first), so `Enter` on a WARP node is the ordinary Primary switch (§22.14) and there is no
    WARP-specific connect left for the TUI to make. `WarpIntent::Connect`, `WarpMessage::ConnectRefused`
    and `WarpOutcome::runtime` are deleted with it.

## Consequences

* **The group is identical to an ordinary group except for `a`, the paste refusal and the hide**, which
  is the maintainer's requirement, and it is now true by construction rather than by patching keys: the
  table, the cursor, the markers, the testers and the connect are the ordinary ones because the rows
  are ordinary rows.
* **Several WARP nodes are live at once**, which was the pivot's point: `WarpControl` holds a
  `HashMap<profile, Live>` rather than one `running`, `phase()` is an aggregate (`Up` if any live
  sidecar is probed-on, and `Up` is checked **before** `Starting` so that bringing up a second node
  cannot make the header deny that the first carries traffic), and `up` is idempotent when no variant
  is named — without which the transparent prerequisite would drop the tunnel on every `Enter`.
* **`warp_profiles.is_active` keeps its `UNIQUE` index.** It answers "which profile a bare `warp up`
  starts", which is a CLI question and still has exactly one answer; the pivot needed several *live*
  profiles, not several *active* ones. Migration `0016` is therefore purely additive.
* **The `W` window is no longer read-only**, and its key line says so. Its report half stays testable
  without a frame, and its list half stays drawn from live state.
* **A TUI user has no key that stops one WARP sidecar.** The CLI does (`warp down`), and in the
  interface a sidecar stops when the runtime is reset (`shift+enter`) or when its profile is removed.
  That is the same rule an ordinary node has — an AUX node is taken off its slot, it is not stopped —
  and it is the price of "several live nodes": with more than one, "stop the channel" has no single
  subject. Recorded rather than smoothed over.
* **§7.3 is preserved where it is reachable.** The write-ahead `previous_primary` still happens on the
  CLI path, and the interface no longer has a key that could have skipped it.
* **`warp_group_shown`, `warp_group_hidden`, `warp_view`, `warp_cursor`, `warp_viewport_start`,
  `reconcile_warp_presence`, `reconcile_warp_view`, `reconcile_warp_cursor`, `place_warp_cursor`,
  `set_warp_group_hidden`, `GroupRef::Warp` and the whole of `table.rs`'s `warp_table` block are
  deleted.** `group_order()`'s filter, `set_warp_hidden` and `in_warp_group` are what is left of the
  group's own machinery, and the last of the three is `cfg`-free so that the two key handlers that
  read it need no `cfg` of their own.
