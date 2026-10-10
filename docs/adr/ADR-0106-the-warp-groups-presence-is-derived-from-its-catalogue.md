# ADR-0106 — the `WARP` group's presence is derived from its catalogue

**Status:** Accepted
**Date:** 2026-10-09

> **Superseded by [`ADR-0135`](ADR-0135-warp-is-an-ordinary-group-a-config-modal-and-a-visibility-toggle.md) (consolidation, iteration 46).** There is no presence to derive: the group is an ordinary `groups` row, and `w` filters it out of the walk for the session (`warp_hidden`). The current model is in `ADR-0135`; the file is kept as dated history.

**Introduced by:** iteration 37. The maintainer reported: «Теряется статус включения варп-группы после
перезапуска (было включено, перезапустили и отключилось)» — the group was in the bar, the process restarted,
and it was gone. The same report's first item («при включении или отключении виртуальный Warp-группы — нет
оповещения внизу») turned out to share its cause, which is why the two are decided together here.
**Rules invoked:** `ADR-0037` (the interface may not draw a capability it does not have), `ADR-0062` (a virtual
group is a derived TUI-local view, never a `groups` row), `ADR-0084` (the subsystem is behind a feature),
`ADR-0100` (the catalogue is a virtual group over `warp_profiles`), `ADR-0104` (`w` reveals the group).
**Amends:** `ADR-0104` decision 2 (presence is no longer "the TUI-local `warp_group_shown`, set by `w`").

---

## Context

`ADR-0104` decision 2 made the group's presence a flag the user owns: `warp_group_shown`, initialised to
`false`, written only by `w`. It was deliberately **not** gated, because four `cfg`-free order functions read it
(`group_count`, `current_group_ref`, `group_ref_at`, `group_ref_position`) and a `cfg`-gated predicate would have
forced a `#[cfg]` onto every navigation path in the interface.

That flag is session state with no relation to the thing it describes. Two consequences, both reported:

* **It does not survive a restart**, and it cannot: the group is a view over `warp_profiles`, the catalogue
  lives in the database and survives, but the *flag* does not. So a user with three profiles restarts and finds
  the group they had enabled gone. The obvious fix — persist the flag — is the wrong one twice over: it would
  put TUI-local view state into the daemon's tables (`ADR-0062`), and it would keep the group's presence
  answerable by a bit rather than by its content.
* **The toggle read the wrong flag.** `Action::WarpGroup` called `set_warp_view(state, !state.warp_view)` —
  toggling the **view** rather than the **presence**. The two come apart in a state the interface produces on
  purpose: `switch_group_index` clears `warp_view` when a real group is selected and deliberately leaves the
  presence alone (`ADR-0104` decision 2, so that `]` does not take the group out of the bar). From there `w`
  *re-opened the table* instead of putting the group away — the group could not be hidden at all, and no notice
  about a state change appeared because no state change happened.

The second finding came from the first item of the same report, and it is worth recording how: the code
**already** set a notice in both directions of `set_warp_view`, so the report and the code disagreed. A test
was written to settle it (`app::warp_group_notice_tests`), the test passed, and the *test's own fixture* — a
state with no catalogue — then failed against the presence rule that this ADR introduces. Writing the
regression test for the reported symptom is what produced the second defect.

## Decision

> **Superseded by `ADR-0112` (iteration 38), in full.** There is no derivation left to state. The `WARP`
> group is an ordinary `Manual` group: it is in `groups` whenever it exists, its presence is not a question
> the walk asks, and hiding it is a filter on `UiState::group_order()` driven by one `bool`. `warp_group_shown`,
> `warp_group_hidden`, `reconcile_warp_presence` and `set_warp_group_hidden` are deleted, and the decisions
> below are kept as the record of a rule that was right about its own problem — a session-local hide, a notice
> with three answers, a catalogue read before the first frame — and wrong about the shape of the group.
> Two of the three survive in `ADR-0112`: the hide is still the session's (`warp_hidden`), and the notice still
> has three answers (`warp_hidden_notice`/`warp_shown_notice`/`warp_empty_notice`). What went is the middle
> step — a presence derived from the catalogue — because a real group with no rows is a group with an empty
> table rather than a group that is absent.

1. **Presence is derived: `!warp_group_hidden && !warp.profiles.is_empty()`.** Two facts, and both are needed.
   The catalogue decides whether there is anything to show — a group row leading to an empty table is a promise
   the interface cannot keep. The session's own hide decides whether the user wants to see it — that is a fact
   about this session and nothing else can answer it.
2. **The field stays a field, and stays ungated.** `warp_group_shown` is still a `bool` on `UiState` and still
   `cfg`-free, for the reason `ADR-0104` gives: four navigation functions read it. What changes is that it is no
   longer *written by a key*; it is kept equal to the derivation by `reconcile_warp_presence`, which runs every
   tick beside `reconcile_warp_view`.
3. **The session's hide is the new gated field `warp_group_hidden`.** It starts `false`, so a restart shows the
   group again — and the reason it comes back is that there are profiles to show, not that a bit was saved.
   `set_warp_group_hidden` is the only writer and it re-derives immediately, because the frame after the
   keypress has to be right, not the frame after the next reconcile.
4. **The catalogue is read once before the first frame.** `run_blocking` asks `warp_status()` before the loop,
   beside the raw tier's own startup read and for the same reason: a presence derived from the catalogue is
   absent until the catalogue arrives, and a group that appears only after the user presses a key is the
   reported defect with a shorter fuse. Nothing polls — after that the backend's `WarpStateChanged` events and
   the keypress reads keep it current.
5. **`w` toggles the presence.** `set_warp_view(state, !state.warp_group_shown)`. `set_warp_view` records the
   hide, re-derives, and **announces the presence it produced** — before its early return, which used to sit
   above the notice and was therefore the one path with no message.
6. **The notice has three answers, not two.** "Asked for" and "there" are different facts: a fresh install with
   no profiles presses `w`, and `shown` over an empty bar is the same class of lie as a success flash for a
   transition that did not happen. So the third answer names the missing profile and the key that adds one.

## Consequences

* Item 6 of the report is fixed **by the right reason**: nothing about the group is persisted, and nothing needs
  to be. A machine with profiles sees the group after a restart; a machine without sees nothing, which is right.
* `ADR-0104` decision 2's "deliberately not gated" argument survives intact — the *field* is unchanged, only its
  writer is. `warp_group_hidden` is gated, because nothing `cfg`-free reads it.
* The hide is per-session by construction. A user who wants the group gone permanently has no key for it, and
  that is deliberate: `w` is the whole vocabulary, and a second persisted preference would be a second thing to
  explain. If that turns out to be wanted, it belongs in the daemon's configuration, not in this flag.
* `reconcile_warp_presence` and `reconcile_warp_view` are both called every tick and are both idempotent. The
  order matters in one direction only: the view reconcile reads the presence, so presence moves first.
* The regression test for the reported symptom is
  `app::warp_group_notice_tests::the_toggle_moves_the_presence_even_when_the_view_is_already_closed`, which
  fails against the `!state.warp_view` line this ADR replaces. The presence rule itself is pinned by
  `state::warp_group_tests::a_catalogue_is_what_puts_the_entry_in_the_order`, which asserts the order inverses
  hold for a group that arrived by derivation rather than by a test writing the field.
