# ADR-0111 — `Enter` is the ordinary connect, and the connect is silent

**Status:** Accepted
**Date:** 2026-10-08
**Introduced by:** iteration 38, second round, from the maintainer's report: «нет разделения на aux
(`shift+=`) и primary — сейчас нажатие `enter` лишь принимает и не понятно что подключает … подключение
сервера в warp группе пишется оповещение в футере — а не должно быть … в результаты тестера пишется
галочка/нет ответа … тестер должен быть идентичен обычной группе … иначе `unavailable`».
**Rules invoked:** `ADR-0037` (the interface may not draw a capability it does not have), `ADR-0100`
decision 4 (the group is a `Manual` group named `WARP`), `ADR-0104` (the keys inside the view), `ADR-0110`
(the group's keys are the ordinary group's keys), handbook §7.3 (`w`'s write-ahead `previous_primary`),
§22.16 (a failed down leaves the sidecar running).
**Amends:** `ADR-0104` decision 2, which put the emergency channel on `Enter` — `Enter` keeps the role it
has on a server row, and the emergency channel is what `Enter` *starts* rather than what `Enter` *is*.

---

## Context

`ADR-0110` removed the second key map. Iteration 38's first round reported green, and running the build
showed three places where the WARP group still behaves differently from an ordinary one — not because a
key is missing, but because the *handler* behind a shared key is still WARP's own:

1. **`Enter` did not connect — it accepted.** `warp_profile_connect` ran `warp_profile_use` and then
   `warp_toggle`, which is the profile-selection gesture wearing the connect key. Nothing on the screen
   said which of the two had happened, and `+`/`shift+<n>` were not independent of it: the two roles
   were one gesture, which is the reported «нет разделения на aux и primary».
2. **The result was announced in the footer.** `request_warp` set «connecting to WARP …» and
   `apply_pending_warp` set «WARP X — аварийный канал, не для нагрузки». An ordinary group's `Enter`
   lands silently: `connect_primary` returns, the plan is replaced, and the `*` moves onto the row. The
   footer is a second channel the ordinary group does not have.
3. **The `test result` column showed a verdict, not a result.** `warp_test_result_display` rendered
   `profile.verdict_cell()` — `✓`, «нет ответа» — which is the answer to *which variant tunnelled*. The
   column belongs to the tester, and the tester here is the ordinary one (`ADR-0110` decision 2). Two
   different quantities were sharing one column.

A fourth thing was found while tracing the first and is **not** fixed here: `warp_aux_toggle` refuses when
the cursor is not on the profile whose tunnel is up. That refusal is correct today — there is one sidecar
on one port, so the row belongs to the running profile — and removing it would hand the user an AUX slot
for a tunnel they did not point at. It is a symptom of the single-sidecar blocker, not of the key map.

## Decision

1. **`Enter` is the ordinary connect, in three cases that are spelled apart.**
   * the node already holds the Primary → the ordinary no-op, with the ordinary notice
     (`"already the Primary connection · shift+enter resets everything"`), lifted verbatim from the
     server-row arm of `Action::SelectConnect`;
   * the chosen profile is already up → **one** `connect_primary(row)`, and the plan it returns is what
     the interface draws;
   * otherwise → start the tunnel and take the Primary. This leg keeps `warp_toggle`, because §7.3's
     write-ahead record of the previous Primary lives there and nowhere else; replacing it with
     `warp_up` + `connect_primary` would leave the way back unrecorded.

   `+` / `shift+<n>` are untouched and are now independent: they put the row on a slot or take it off,
   and `Enter` never moves a slot.

   > **Superseded by `ADR-0112` (iteration 38).** The third case — "start the tunnel and take the
   > Primary", which kept `warp_toggle` for §7.3's write-ahead `previous_primary` — is gone, because a
   > WARP node is an ordinary node and `AppService::connect_primary` starts its sidecar as a transparent
   > prerequisite before moving the Primary through the ordinary `PrimarySwitch`. §7.3 is not lost: the
   > algorithm still lives in `WarpService::toggle`, which the CLI calls and the interface no longer has
   > a key for. What this decision's first two cases describe — "already Primary is a no-op", "already up
   > is one `connect_primary`" — is now simply what `Enter` does on every row.
2. **A connect that lands says nothing.** `WarpOutcome::message` becomes `Option<WarpMessage>` and a
   successful connect is `None`. The wait notice is **kept** for the leg that starts a tunnel, because
   that leg can spend the whole budget and silence there was the freeze iteration 37 removed; what is
   gone is the announcement of the *result*. The two are separated on the transition
   (`WarpIntent::starts`), not by muting the footer, so the wait keeps its explanation.
3. **The `test result` column is the tester's column.** It reads `testing…` while a latency or speed
   operation is in flight and `unavailable` otherwise — the ordinary table's own words for "being
   measured" and "not measured". The verdict is not deleted: it moves to the name cell, beside the
   decoy, spelled as a word (`warp=on`, `нет ответа`) rather than as a coloured tick, because the cell is
   plain text.

   > **Amended by `ADR-0112` (iteration 38).** The column is the ordinary table's, as this decision
   > says — and so is the name cell, which means there is no WARP-specific cell left for the verdict to
   > move into. It is shown in the `W` window's profile list instead, still as a word. The rule this
   > decision is about is unchanged: a verdict is a fact about a probe, and it is not drawn as a tick.
4. **The plan travels with the connect.** `WarpOutcome` gains `runtime: Option<RuntimeSnapshot>`, and
   `apply_pending_warp` replaces `state.runtime` with it, for the reason the ordinary `Enter` does: the
   row's marker is drawn from `state.runtime`, and a marker drawn from a plan that was not replaced would
   name the node the user just left.

   > **Superseded by `ADR-0112` (iteration 38).** The field is deleted with the WARP-specific connect it
   > existed for. The ordinary `Enter` still replaces `state.runtime` from the plan it lands — that is
   > where the rule lives now, and a WARP node is connected by exactly that path.

## Consequences

* **`Enter`, `+` and the testers now behave as they do on a server row**, which is the whole of the
  reported difference. The WARP group's remaining differences are still the three `ADR-0110` lists: `a`
  opens the tunnel modal, a paste is refused, and the group can be hidden.
* **Silence is now a tested property.** `a_landed_connect_says_nothing_and_still_lands_its_plan` asserts
  both halves, because "silent" is trivially implemented by landing nothing. The test that previously
  asserted the footer message was rewritten rather than deleted, so the reversal is visible in the diff.
* **§7.3 is preserved.** The start leg still goes through `warp_toggle`, so `previous_primary` is still
  written before the row takes the role.
* **Not decided here, and still open: several WARP nodes live at once.** `warp_state` is one row, the
  actor holds one `running`, one `port` and one phase, and `warp_profiles.is_active` carries a UNIQUE
  index. Until those change, `+` on a profile whose tunnel is not up is refused, and the tester measures
  the one node that is running — so the column reads `unavailable` for the rest, which is the truth
  rather than a placeholder. The pivot is designed in
  `docs/working/nekotui-rs-iteration-38-working.md` §10 (S1–S4).
