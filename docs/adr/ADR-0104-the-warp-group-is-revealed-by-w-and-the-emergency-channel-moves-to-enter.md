# ADR-0104 — the `WARP` group is revealed by `w`, and the emergency channel moves to `Enter`

**Status:** Accepted
**Date:** 2026-10-09

> **Superseded by [`ADR-0135`](ADR-0135-warp-is-an-ordinary-group-a-config-modal-and-a-visibility-toggle.md) (consolidation, iteration 46).** What survives is the `w` toggle and the `a` modal, and both are stated in `ADR-0135`: the group is an ordinary `Manual` group, `w` shows or hides it in the session, and `a` opens the config modal. The reveal-the-group mechanism, the separate "emergency channel" and the profile/connect split this record builds are gone. The file is kept as dated history.

**Introduced by:** iteration 36. The user asked for the `WARP` group to be reachable the way the `Zapret`
group is, for "obtain a tunnel" and "connect to a tunnel" to be two separate actions, and — explicitly — for
the meaning of `w` to change: «смена смысла `w` (сейчас `WarpToggle`, а мы хотим «показать/включить
группу»)».
**Rules invoked:** `ADR-0084` (the subsystem is behind a default-off feature), `ADR-0100` (the catalogue is a
virtual group), handbook §7.3 (the `w` algorithm: write-ahead `previous_primary`, return Primary then stop the
sidecar), §11.4 (Cloudflare's terms are accepted explicitly, never by default), §14.1 (the key table),
§22.14 (the Primary moves only through `PrimarySwitch`), §22.16 (a down that cannot restore the Primary leaves
the sidecar running).
**Amends:** `ADR-0100` decision 1 (the group is no longer "present unconditionally") and decision 7 (the TUI
now reaches the catalogue).

---

## Context

Iteration 35 built the WARP subsystem and its catalogue, and left the interface at the state the previous
report described: `w` was `Action::WarpToggle`, the emergency channel's on/off switch, and it revealed
nothing. The catalogue — `warp_profiles`, one `0600` file per row, `WarpProfileSummary` with its own verdict —
was reachable only from `nekotui warp profile …`. A user with three profiles had no way to see them, choose
one, or connect to it.

Three facts forced the shape of the answer:

* **The `Zapret` group already solved this** (`ADR-0036`): a virtual entry derived in the navigation order, a
  TUI-local `*_view` flag, no `GroupId`, no write to `groups`, and `status.current_group_id` untouched so
  that leaving costs no round trip. The WARP analogue should be that, not a new mechanism.
* **The profile catalogue is not the runtime row.** `warp_profiles` is a table; the thing Primary/AUX/TUN
  dial is one hidden `servers` row in `GroupKind::Warp` (`ADR-0080`, `ADR-0100` decision 4). "Obtain a
  profile" and "connect to a profile" are therefore genuinely two operations over two different objects, and
  the interface has to keep them apart or it will be lying about which one a key did.
* **`w` was already taken.** It was the channel's on/off, and the channel is what the group exists to reach.

## Decision

1. **`w` reveals the group.** `Action::WarpToggle` is renamed `Action::WarpGroup` and its meaning moves from
   "start or stop the emergency channel" to "show the `WARP` group and open it; pressed again, hide it". It is
   not a new key — the key is the same and the subject changed, which is why this is an amendment to
   `ADR-0100` rather than a new key outside §14.1.
2. **The group is revealed, not unconditional.** `ADR-0100` decision 1 said `GroupRef::Warp` is "present
   unconditionally". It is not: presence is the TUI-local `warp_group_shown`, set by `w` and cleared by the
   second `w`. This is the one place the WARP group deliberately differs from `Zapret`, whose presence is a
   *derived* predicate over the plane's liveness — a plane is a fact the TUI can read, whereas "the user wants
   this group in the bar" is not.

   > **Amended by `ADR-0106` (iteration 37).** Presence is no longer "the TUI-local `warp_group_shown`, set by
   > `w`". It is **derived** — `!warp_group_hidden && !warp.profiles.is_empty()` — and `warp_group_shown` is
   > kept equal to that derivation by `reconcile_warp_presence` rather than written by a key. The field stays a
   > `bool` and stays ungated, for exactly the reason this decision gives. The user-owned half is a new
   > `cfg`-gated `warp_group_hidden`, which nothing on a `cfg`-free navigation path reads.

   > **Superseded by `ADR-0112` (iteration 38).** The group is neither revealed-and-derived nor
   > revealed-and-session-local: it is an ordinary `Manual` group named `WARP` that is **always in `groups`**
   > and is dropped from the walk by a filter while one `bool` — `warp_hidden` — is set. `warp_group_shown`,
   > `warp_group_hidden` and the whole presence derivation are deleted. What this decision established and
   > `ADR-0112` keeps is that the *session* owns the hide; what changed is that a hide is now a filter on a
   > real row rather than the presence of a virtual one.

3. **The order is `[Zapret?, Warp?] + groups`.** Each virtual entry is present only when its own predicate
   says so, and both are derived, so `group_ref_at` and `group_ref_position` stay inverses. The WARP entry is
   **second**, so a plane that stops shifts it by one rather than making it jump a place.

   > **Superseded by `ADR-0112` (iteration 38).** The order is `[Zapret?] + groups`, with the `WARP` group
   > taking its place among the others by its own index — and dropped from the walk while `warp_hidden` is
   > set. The property this decision asked for is unchanged and is now what the filter has to preserve:
   > `group_ref_at` and `group_ref_position` stay inverses, because the filter is applied **before** the sort.
4. **`Enter` inside the group connects the profile under the cursor.** This is the key that carries over
   unchanged from a server row rather than being re-pointed, and that is the difference between this view and
   the `Zapret` one: a WARP profile **can** be the Primary (that is the whole point of the group), whereas a
   zapret strategy can never be (`ADR-0042` decision 1, which is why `Enter` had to be refused there).
   Connecting is two calls when the cursor is not on the chosen profile — `profile_use`, then `toggle` — and
   the pair is taken only on the path where the tunnel is up on a *different* profile, where the honest
   sequence really is down (§22.16) and then up. The channel's own §7.3 algorithm is unchanged and is still
   `WarpService::toggle`; this decision moves the key, not the algorithm.

   > **Superseded by `ADR-0112` (iteration 38).** There is no `profile_use` + `toggle` pair on this key any
   > more. The cursor is on an ordinary node, so `Enter` is `AppService::connect_primary`, which starts that
   > node's sidecar as a transparent prerequisite and then moves the Primary through the ordinary
   > `PrimarySwitch`. "The chosen profile" is not a concept the interface needs: a profile becomes active by
   > its node being connected.
5. **`a` opens one add modal**, and the modal's first question is *where the profile comes from*: generate a
   new device here, or import a `wg-quick`/`AmneziaWG` `.conf`. It carries the transport selector for the
   generate arm, the path for the import arm, and — because §11.4 makes the acceptance the user's — a
   **terms checkbox that starts unticked**. `Ctrl+Enter`/`F2` creates; plain `Enter` moves between the four
   fields, because a modal with four fields is one where `Enter` is the key that moves on.

   > **Amended by `ADR-0107` and `ADR-0109` (iteration 37).** The checkbox is **removed**: it is replaced by a
   > statement line under the fields, and the acceptance is carried by the **action** — pressing `Enter` on the
   > create row. The four fields become four **rows under a cursor**, so `Enter` *activates* the row it is on
   > (create, on the last row) instead of moving on, and `Ctrl+Enter`/`F2` cease to be the create keys. The
   > distinction the two keys encoded — move vs. commit — is now the difference between the cursor and the
   > activation, which is the model the server list already uses.

7. **The terms gate is in `AppService`, and nowhere else on that path.** `warp_profile_add_generated` takes
   `accept_tos` and refuses with `WarpTosRequired` before anything leaves the machine. The CLI keeps its own
   `require_tos` because it calls `WarpService` directly, one layer below. A client that defaulted the flag to
   `true` would be this code accepting Cloudflare's terms on the user's behalf.

   > **Amended by `ADR-0107` (iteration 37).** The **location** of the gate is unchanged and stays here — what
   > changes is who fills the flag in. With the checkbox gone the TUI has no state to read, so the create arm
   > passes `accept_tos: true` on the strength of the user's keypress, and the statement line is what the
   > keypress is taken to accept. The refusal path, its error code, and the CLI's own `require_tos` all stand.
6. **A note at the top of the modal, before the fields.** Cloudflare's registration endpoint is blocked by
   many providers — measured in iteration 35, and the reason `--via` exists on the CLI — so the modal says so
   and names the two things that make it work: an egress that can reach `api.devices.cloudflare.com`, and TUN.
   It is the answer to the question the user is about to have, which is why it precedes the fields rather than
   following them.
7. **The terms gate is in `AppService`, and nowhere else on that path.** `warp_profile_add_generated` takes
   `accept_tos` and refuses with `WarpTosRequired` before anything leaves the machine. The CLI keeps its own
   `require_tos` because it calls `WarpService` directly, one layer below. A client that defaulted the flag to
   `true` would be this code accepting Cloudflare's terms on the user's behalf.
8. **Obtaining does not connect.** A profile added through the modal is placed under the cursor and is
   **not** made active: the second action is `Enter` on the row. Auto-activating would replace whichever
   profile was already chosen, which is a decision the user did not make.

   > **Amended by `ADR-0111` (iteration 38).** What `Enter` on the row *is* was left open here, and the
   > answer this ADR's title implies — that `Enter` is the emergency channel — is reversed. `Enter` is the
   > ordinary connect, in the ordinary three cases (already Primary → no-op; already up → `connect_primary`;
   > otherwise → start the tunnel, which is the emergency channel's own leg and the only one that speaks
   > while it runs). A landed connect says nothing. What is *not* reversed: the row still has to be
   > connected by a second, separate action, and obtaining still does not take the Primary.
9. **Routing by active group.** Inside the view, `a`/`i`/`d`/`t`/`Enter`/`+`/`shift+<n>` act on the profile;
   the keys that genuinely act on a server row (`e`, `l`, `s`, `u`, `x`) are refused out loud, as they are in
   the `Zapret` view. `t` sweeps the **active** profile only — iteration 35's contract — and says so rather
   than testing the wrong one.

   > **Amended by `ADR-0110` (iteration 38).** The list above is no longer the key map. `t` is **TUN** here
   > as it is on every other row, and the sweep moved to `T` (`Action::WarpSweep`): re-pointing `t` made TUN
   > unreachable in the one view where a WARP row can hold the Primary. `l`/`s` are no longer refused —
   > they are the **ordinary testers**, run against the WARP group's row, because a WARP row is an ordinary
   > SOCKS row on loopback and the runtime already treats it as one. The refusals that stay are `e`/`v`,
   > `y`, `x` and `u`, which act on a row the user never sees. `p` is refused too, and that is a defect fix
   > rather than a policy: it was not refused at all, and reached `current_group_id`, which this decision's
   > view deliberately leaves naming the last *real* group.

   > **Superseded by `ADR-0112` (iteration 38).** There is no key map to route: the group's rows are ordinary
   > rows, so `Enter`, `+`, `shift+<n>`, `l`/`s`, `t` and `d` are the ordinary keys and reach them through the
   > ordinary handlers. `T`/`Action::WarpSweep` was **never implemented** — `ADR-0110` decision 1 described a
   > key that the tree did not have, and `ADR-0112` puts the sweep in the `W` window instead. The refusals
   > this decision kept are gone with the view: `e`, `y`, `x` and `u` now act on a real node, which is what
   > "the group is an ordinary group" means. The paste refusal stays, and it is one of the three differences.

10. **`W` is unchanged.** The window still opens on the doctor report.

## Consequences

* `ADR-0100` decision 1's "present unconditionally" is superseded by decision 2 above. The rest of `ADR-0100`
  — the table, the `0600` files, the hidden `GroupKind::Warp` row, the legacy materialisation, the error
  codes — stands unchanged.
* `ADR-0100` decision 7's last sentence ("the TUI's dedicated profile view is likewise outstanding") is now
  discharged: the view exists, and the HTTP surface it needed (`GET/POST /v1/warp/profiles`,
  `DELETE /v1/warp/profiles/{id}`, `POST …/{id}/use`, `POST …/{id}/test`) was added with it.
* The `warp` feature's key rows change: `w` is labelled "warp profiles" rather than "WARP", because the label
  now names what the key reveals. The footer and `?` read one registry, so they cannot disagree.
* `warp_group_shown` is deliberately **ungated** even though only the gated code ever sets it. That keeps
  `group_count`/`group_ref_at`/`group_ref_position`/`current_group_ref` free of `#[cfg]`, and the cost is one
  `bool` that is always `false` in a default build — where `GroupRef::Warp` is unreachable rather than absent.
* A profile removed outside this interface leaves the cursor naming an id that is gone, so
  `reconcile_warp_cursor` re-places it. A cursor that points at nothing while rows are on screen reads as a
  broken group rather than as a stale pointer.
* The `d` key gains a confirmation modal. The backend already refuses the active profile and the legacy
  `account.json` one, but a third case exists that nothing else would catch: a secrets file is deleted with
  the row, and adding the profile back registers a **new** key.
