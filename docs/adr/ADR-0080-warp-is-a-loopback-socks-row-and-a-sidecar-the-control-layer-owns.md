# ADR-0080 — WARP is a loopback SOCKS row and a sidecar the control layer owns

**Status:** Accepted
**Date:** 2026-10-05

> **Superseded by [`ADR-0135`](ADR-0135-warp-is-an-ordinary-group-a-config-modal-and-a-visibility-toggle.md) (consolidation, iteration 46).** WARP is an ordinary `Manual` group whose nodes are ordinary `servers` rows, and its only differences are the config modal on `a` and the visibility toggle `w`. The "loopback SOCKS row" this record builds is replaced by the self-contained `Wgx`/`Mu` node (`ADR-0117`), now carried in `ADR-0135`; the file is kept as dated history.

**Supersedes:** nothing. **Amends:** handbook §5 W-3's ADR plan — it reserved `ADR-0078` (subsystem) and
`ADR-0079` (Primary and TUN bypass), and **both numbers are taken**: `ADR-0078` is "the WARP account is
ten measured fields" (iteration 23) and `ADR-0079` is "a WARP variant is a transport, not a host"
(iteration 24). Per §22.25 numbering continues, so this is `0080`.
**Introduced by:** step W-3 of the zapret2 + WARP handbook
**Rules invoked:** §22.13 (WARP does not extend the server model), §22.14 (`WarpEngine` imports neither
store nor control; Primary is touched only through the public `AppService`), §22.15 (the **only** WARP
code in `coordinator.rs` is the `usque` path in `runtime_process_paths`), §22.16 (the emergency channel
is not removed from under the only path to the internet), §22.17 (`Failed` never switches Primary),
§22.18 (`Up` = alive **and** probed), §22.11 (no secret in SQLite/backup/export/API), §22.19 (the WARP
port is computed), §22.23 (a new migration outside 0011/0012 is an ADR — this one *is* 0012).

---

## Context

W-1 and W-2 built everything that touches a process or a secret: the account file, the registration
client, the resolver, the rendered `config.json`, `RunningWarp`, the probe. What is missing is the part
that makes the feature reachable — the group and row a user can select, the `w`/Primary algorithm, the
stored state that lets an `OFF` put the previous Primary back, and the one line in the coordinator that
keeps the TUN from looping around the sidecar.

Three properties of this codebase decide the shape of that part, and each of them was re-measured in
this iteration rather than assumed:

1. **`VARIANTS` is empty** (`ADR-0079`, the W-0 rule). So the production `up` answers `WarpUnreachable`
   today, and §5 W-3's own criterion — "test the sequence Primary A → `w` → Primary WARP → `w` →
   Primary A" — **cannot** be exercised through the production engine. That is the whole testability
   problem of this step, and it is not solvable by adding an entry to a table that is empty *on
   purpose*.
2. **There is no runtime in a hermetic test.** `connect_primary` applies a `DesiredRuntime`, and the
   coordinator spawns sing-box. `zapret_slice` states the same constraint: never reach the runtime.
3. **`connect_primary` lives on `AppService`**, and §22.14 says WARP touches Primary only through that
   public surface. `WarpService` therefore cannot reach the runtime by itself without a cycle.

## The decision

**1. Two seams, both traits, both implemented by production types.**
`WarpService` depends on `TunnelEngine` (`up`/`down`/`snapshot`) and `PrimarySwitch`
(`current_primary`/`connect_primary`/`disconnect_primary`). `WarpEngineHandle` (a tokio actor over
`RunningWarp`) and `AppService` are the production implementations. The `w` algorithm is therefore
testable without a process and without relaxing rule §22.14 — `impl PrimarySwitch for AppService`
delegates to the two **public** methods and to nothing else.

This is the same move iteration 24 made with the variant table: the ordering logic is tested against an
explicit table rather than against `VARIANTS`. Neither weakens the rule that makes the empty table
honest.

**2. `WarpEngine` is one actor for the process, spawned once, holding the published snapshot.**
`mpsc(8)` commands, `watch<WarpSnapshot>` outward, orphan sweep at start-up, a probe every 60 s while
`Up`, and two consecutive probe failures → `Failed` **plus a stop** (§7.2: a listener that does not
tunnel is not a channel). A full command channel is `RuntimeBusy` — §12.2's rule, which survives
without the operation registry.

The actor is spawned in `AppService::new` and stored in `Inner`, because an actor constructed per call
is two actors on one port. **No `OperationRegistry` entries in W-3**: the registry's consumer is the
UI's progress list, which is W-4. That is the same "no sender, no code" argument as `ADR-0079`'s
predecessor decision D6 in iteration 24, and it is recorded here rather than quietly skipped.

**3. `warp_state` is one row, read and written whole.** Same shape as `dns_journal`, for a reason that
is not convenience: `warp_server_id` and `previous_primary` are a pair that must not be half-written.
§7.3 п.4 is write-ahead — the previous Primary is stored **before** the switch — and a save path that
wrote one column per call would leave a window in which Primary is WARP and `previous_primary` is
empty, i.e. the exact state in which `w` cannot give the user their internet back.

**4. The SOCKS row's contract is enforced by the store.** `neko_store::warp::ensure_row` is the only
writer: it finds the row by (group, name), brings it back to the contract (`127.0.0.1`,
`warp_port(base)`, SOCKS v5), creates it when it is absent, and returns
`{server_id, created, repaired}`. The generic `apply_import` path is not usable here: it returns
`(inserted, duplicates, revision)` and **not** the row's id, and `warp_state.warp_server_id` without an
id is a column nothing can fill.

**5. `OFF` restores the Primary, and only then stops the sidecar.** §7.3 п.2–3 and §22.16: a failure to
put the previous Primary back leaves the sidecar **running**, because the alternative is removing the
emergency channel from under the only path to the internet. `forget` inherits that order and deletes
nothing at all when the restore failed (§11.2).

**6. The TUN bypass mirrors Xray exactly.** `RuntimeManager::spawn(.., warp: Option<UsqueInfo>, ..)`,
resolved once in the binary, and one line in `coordinator.rs`:
`if let Some(warp) = warp { runtime_process_paths.push(warp.path…) }`. That is the whole of the WARP
presence in the coordinator (§22.15), and `compile_plan` carries it into the existing
`{"inbound":["tun-in"],"process_path":[…],"outbound":"direct"}` rule that already protects sing-box,
xray and `nekotui`.

> **Amended (iteration 76, `ADR-0207`).** The parameter and the second push are gone: since `ADR-0203`
> the WARP sidecar **is** Xray, whose path is already in that list, so the coordinator names no WARP
> engine at all. The shape this decision describes was correct while a second binary existed; a reader
> implementing it today would add a slot for nothing.

## Why

* **Rule §22.13 is a design constraint, not a slogan.** No `ServerSpec::Warp`, no `GroupKind::Warp`,
  no runtime slot. The consequence for this step is concrete: the row is an ordinary SOCKS row, so
  `+`/`Shift+N`, the Primary role, TUN, the system proxy and traffic accounting work with no new code —
  and the WARP group is `GroupKind::Manual`, created on demand.
* **The user can delete the row** (§11.3), and the next `up` has to heal it. A row created outside the
  store (through `apply_import`) would have two writers for one contract, and the second would be the
  one that drifts.
* **The empty `VARIANTS` table is not a reason to soften the algorithm.** It is a reason to make the
  algorithm's dependencies explicit. An `up` that cannot try anything must fail *before* it creates a
  row, moves Primary or writes `last_ok_variant`; that is now a test (`G-5`), not a hope.
* **`Failed` never switches Primary** (§7.2, §22.17). A dead emergency channel that silently moved the
  user back to another server would hide the failure that matters most.

## Consequences

* **Nothing is written on a failed `up`.** No group, no row, no `warp_state` change except the
  incident-carrying `last_probe_json` — the engine never ran, so there is no probe to record either.
* **`previous_primary` is cleared, not restored, when the user has since changed Primary by hand**
  (§7.3's last paragraph). Restoring a server the user chose away from would be the algorithm deciding
  something the user just decided.
* **`registered_at` is written by `setup` only** (§8.2 calls it справочно). The phase comes from
  `account.json`; a restored backup is `Absent` and `registered_at != NULL` at the same time, and the
  types already say so (`WarpSnapshot::is_absent_without_account`).
* **`release_mode` stays a literal `false` at the three `spawn` sites.** That branch is exercised by
  its own unit test (`release_mode_never_reads_the_environment`) and by no real release build until a
  binary is built in release mode. Recorded as a limitation, not as done.
* **The TUI, the CLI and `/v1/warp/*` do not exist yet** (W-4). What W-3 adds is the service and the
  eight `AppService::warp_*` entry points they will call, so nothing in W-4 has to reach past them.

## Alternatives rejected

| Alternative | Why not |
|---|---|
| Put the variant table's emptiness aside by adding `h3`/`h2` entries so `up` works end to end | Exactly the thing §22/ADR-0079 and the W-0 rule forbid: an entry is a measurement, and the header would be able to claim a tunnel that carries nothing. |
| Let `WarpService` own an `AppService` (or be owned by it) instead of taking `&AppService` per call | An ownership cycle, and a service whose construction needs the whole application to answer "is this row still there". The trait seam keeps `WarpService` constructible from handles alone. |
| One `DbMsg` per `warp_state` column | Eight messages and eight round trips for a row that is always read whole, and no way to write the `warp_server_id`/`previous_primary` pair in one transaction. |
| Create the row through `AppService::apply_import` | No id in the result (see above), and it would put the WARP row's contract in the generic import path. |
| Stop the sidecar first on `OFF`, then restore Primary | The inverse of §22.16: it would cut the channel while the user is still pointed at it. |