# ADR-0110 — the WARP group's keys are the ordinary group's keys

**Status:** Accepted
**Date:** 2026-10-08

> **Superseded by [`ADR-0135`](ADR-0135-warp-is-an-ordinary-group-a-config-modal-and-a-visibility-toggle.md) (consolidation, iteration 46).** Its conclusion survives and is restated there — the group's keys are the ordinary group's keys, and the sweep is deleted — but the "exactly three differences" it lists is now two: the config modal on `a` and the visibility toggle `w`. The file is kept as dated history.

**Introduced by:** iteration 38, from the maintainer's brief: «добиваемся чтобы warp группа была
идентична обычной группе … warp группа должна от них отличаться только что на `a` запрашивается
модалка создания туннеля, временно отключаем возможность вставки в эту группу из буфера обмена … и
то что warp группа может быть скрыта».
**Rules invoked:** `ADR-0037` (the interface may not draw a capability it does not have), `ADR-0062` (a
virtual group is a derived TUI-local view, never a `groups` row), `ADR-0100` decision 4 (the group is a
`Manual` group named `WARP`, found by name), `ADR-0104` (the keys inside the view), `ADR-0106` (the
group's presence is derived), `ADR-0109` (the add modal's cursor list).
**Amends:** `ADR-0104` decision 9, which listed the keys that act on the profile rather than on a server
row — `t` no longer sweeps, and the testers are no longer refused.

---

## Context

The WARP group is a virtual view over the `warp_profiles` catalogue (`ADR-0100`), and iterations 36 and
37 gave it a key map of its own: inside the view `t` swept the profile's variants, `l`/`s` were refused
as "server-row keys", and `p` was not guarded at all.

Three facts made that key map wrong rather than merely different:

1. **The group is an ordinary group in storage.** It is a `GroupKind::Manual` group named `WARP`
   (`ADR-0100` decision 4), and the row it holds is an ordinary `ServerSpec::Socks` on loopback. The
   runtime already treats it as one: `warp_aux_toggle` hands its `server_id` to the same
   `toggle_aux` a server row uses. So "the WARP row is a server row" is not a goal to be achieved —
   it is a fact the interface was not using.
2. **`t` is TUN on every other row, and a WARP row can hold the Primary.** Re-pointing `t` to the sweep
   made TUN **unreachable in the one view where a WARP tunnel can carry the machine's traffic** — the
   case the maintainer names explicitly («primary с tun или без тун»).
3. **`p` was not refused — it went to the wrong group.** `Action::Paste` ends at
   `state.status.current_group_id`, and the virtual view deliberately leaves that naming the last
   *real* group (`ADR-0106`). So a paste in the WARP view silently imported servers into a group the
   user was not looking at. That is a defect, not an absence of a feature.

The requirement is therefore not "add WARP-specific handling" but the reverse: **remove the second key
map**, so that the view inherits the ordinary one and the differences are the three the maintainer
listed.

## Decision

1. **`t` means TUN inside the WARP group, as it does everywhere.** The variant sweep moves to **`T`**
   (`Action::WarpSweep`), a WARP-only key beside `w`/`W`. The sweep is not deleted — it is the
   diagnostic that answers "which variants of this profile work at all", and `ADR-0108`'s bounded sweep
   makes it cheap — but it stops occupying a key that means something else in every other view.

   > **Corrected by `ADR-0112` (iteration 38).** The first half stands: `t` is TUN in the group. The
   > second half describes a key the tree never had — `Action::WarpSweep` was not implemented in this
   > iteration, so between `ADR-0110` and `ADR-0112` the sweep was unreachable rather than re-keyed.
   > `ADR-0112` gives it the `W` window, where it acts on the profile under that window's cursor. The
   > invariant this decision is about — the sweep must not occupy a key that means something else
   > everywhere else — is satisfied by that, and the "not deleted" clause is discharged there.
   >
   > **Superseded by `ADR-0113` (iteration 38, third round).** The sweep is **deleted**, so the "not
   > deleted" clause above is withdrawn with it: it was a WARP-specific tester, and the maintainer's
   > instruction is that a `WGx`/`Mu` node is tested by the ordinary `l`/`s` like every other row. The
   > invariant still holds — no key means one thing in the group and another outside it — because there
   > is no longer a second key to place.
2. **`l`/`L`/`s`/`S` are the ordinary testers, run against the WARP group's row.** A WARP row is a
   SOCKS listener on loopback, so the tester dials the sidecar down the path a server row takes and
   what it measures is the tunnel. With the tunnel down there is nothing behind the row and the test
   fails — the honest answer rather than a measurement of bookkeeping. The row is named explicitly
   rather than taken from the cursor, because in this view the cursor indexes the profile catalogue and
   not the group's rows.

   > **Corrected by `ADR-0113` (iteration 38, third round).** The **conclusion** stands and the
   > **reason** was wrong. The testers are the ordinary ones, and that is now the whole point; but the
   > row is not "a SOCKS listener on loopback" — it is a `WGx`/`Mu` node whose *plan* dials the
   > sidecar. Under the old reading the tester measured loopback (1 ms) because the spec *was* the
   > sidecar; under this one it measures the tunnel, because the spec is the tunnel and the sidecar is
   > a detail of how the plan reaches it. The row is also no longer "named explicitly": it is the
   > group's cursor, like every other row.
3. **A test started in this view is scoped to the WARP group**, found by its name. Scoping it to
   `current_group_id` would name the group the user is not looking at, and the visible symptom is that
   a second `l` starts another test instead of cancelling the first.

   > **Superseded by `ADR-0112` (iteration 38).** The scope *is* `current_group_id` now, and that is
   > correct rather than the defect this decision describes: the `WARP` group is a real group, so
   > `current_group_id` names it while the user is in it. The name lookup existed because the virtual
   > view deliberately left the field pointing at the last real group.
4. **A paste is refused in the WARP view, at the key and at the commit.** Two guards, because the
   commit is reachable without the key — a preview opened before the view was entered — and the commit
   is the only place that turns text into servers. Both read one sentence from one function
   (`paste_refusal`), because a guard that exists in two places and reads from two places is a guard
   that will drift.
5. **The refusal is `Neutral`, not `Error`.** A key that does not apply here is not a failure, and the
   view already answers "that acts on a server row" the same way. The sentence carries the warning the
   maintainer asked for; the severity carries the fact that nothing went wrong.
6. **The other refusals stay.** `e`/`v` (details), `y` (copy URI), `x` (dedupe) and `u` (drop
   unavailable) still act on the profile's *row*, which the user never sees and cannot edit — a details
   modal for the hidden SOCKS row would describe the sidecar rather than the profile. They are refused
   out loud, as before.

## Consequences

* **The WARP group differs from an ordinary group in exactly three ways**, and they are the three the
  maintainer listed: `a` opens the tunnel modal (`ADR-0104` decision 5, `ADR-0109`), a paste is refused,
  and the group can be hidden (`ADR-0106`).
* **TUN is reachable in the WARP view again**, which is what makes "Primary with or without TUN" a
  statement about the product rather than about the backend.
* **The testers work without a second implementation.** No `warp`-specific tester exists, and none was
  added: the ordinary one reaches the row because the row is ordinary.
* **The sweep loses its old key**, which is a visible change for a user who learned `t` in iteration 36.
  The footer notice inside the view names the new key, so the change is announced where it is felt.
* **Not decided here, and still open:** several WARP nodes live at once. `warp_state` is one row,
  `WarpControl` holds one `running` and one `port`, and `warp_profiles.is_active` carries a UNIQUE index
  that the database enforces. Until those three change, the view can test and AUX only the profile whose
  tunnel is up. That is the next iteration's work, and the design is recorded in
  `docs/working/nekotui-rs-iteration-38-working.md` §4.
