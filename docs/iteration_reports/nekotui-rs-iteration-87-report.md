# Iteration 87 report: the group list moves the cursor before it scrolls, and a running tester shows its progress

**Project:** NekoTUI Rust · **Date:** 2026-11-22 · **Working document:** `docs/working/nekotui-rs-iteration-87-working.md`

## Status

**SUCCESS**

`↑`/`↓` inside the `G` list now move the highlight by one row and scroll the list only at the
window's edges, including through the cyclic wrap; a running tester's yellow mark carries the
operation's own `(done/total)` counts instead of a bare `testing...`.

## What was done

1. **The group list's scroll offset is stored and the cursor moves inside it — done.** The modal
   used to derive its offset as `cursor_end - view_height`, a bottom anchor that glued the highlight
   to the last visible line: every `↑` scrolled the whole list under a cursor that appeared not to
   move. `ModalState::GroupManager` now carries `scroll: u16` (a line count, because a wrapped group
   row covers several lines), and `group_list_offset` follows the cursor only when its first or last
   line would leave the window, clamped to the last page. The draw clamps the stored value and writes
   it back, the same mechanism `Help` and `Connections` already use. Evidence:
   `crates/neko-tui/src/modal/mod.rs`, `crates/neko-tui/src/state.rs`, `ADR-0228`.

2. **The cyclic wrap keeps working and lands on a full page — done.** A jump from the first row to
   the last (and back) is not special-cased: the visibility rule runs against the wrapped position,
   so the window lands on the last/first page and the following presses walk the cursor through it.
   The rendered-buffer test drives the exact presses. Evidence:
   `the_group_list_window_follows_the_cursor_only_at_its_edges`.

3. **A running group tester shows how far it has got — done.** `push_test_mark` now keeps the
   operation it found instead of only its kind and appends ` (completed/total)` to the yellow
   `testing...` mark — the same pair the footer prints as `latency 42/324`. The pair is omitted when
   the operation does not know its total, and it disappears with the operation because nothing about
   it is persisted. Evidence: `crates/neko-tui/src/modal/mod.rs`, `ADR-0221` decision 6.

4. **Both behaviours are pinned — done.** A pure-function test pins the three edges and the clamp;
   the rendered test pins that one `↑` from the bottom leaves the top row in place, the next press at
   the top edge scrolls by one line, and a wrap to the last row shows the last page. The group-row
   test pins `(0/3)`, `(2/3)`, the `total: None` case and the finished fallback.
   `scripts/verify-static.py` asserts the stored offset, the write-back pattern, the offset helper
   and the progress format. Evidence: §"Verification".

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-tui/src/state.rs` | modified | `ModalState::GroupManager` gains `scroll: u16`, documented as the clamped, drawn-back first visible line. |
| `crates/neko-tui/src/reducer.rs` | modified | Opening `G` starts a fresh window with `scroll: 0`; the draw brings the current group into view. |
| `crates/neko-tui/src/app.rs` | modified | Every return to the group manager (create/edit/delete/refusal) constructs the new field; the key handler ignores it (`scroll: _`), because the draw owns clamping. |
| `crates/neko-tui/src/modal/mod.rs` | modified | The group arm reads and writes the offset; `group_list_offset` holds the edge-follow rule; `push_test_mark` appends `(completed/total)`; the offset and render tests. |
| `scripts/verify-static.py` | modified | Pins the group-manager scroll rule and the progress mark (`ADR-0228`, `ADR-0221`); the existing workflow marker no longer names the old field list. |
| `docs/adr/ADR-0228-the-group-list-keeps-the-cursor-and-scrolls-at-the-edges.md` | new | The defect, the edge-follow rule, the wrap, the lifetime of the offset and the alternatives. |
| `docs/adr/ADR-0221-a-group-row-carries-its-last-tester.md` | modified | Decision 6: a running tester shows the operation's own progress. |
| `docs/working/nekotui-rs-iteration-87-working.md` | new | The iteration's memory: recon, plan, decisions, verification log, manual steps. |
| `docs/iteration_reports/nekotui-rs-iteration-87-report.md` | new | This report. |
| `CHANGELOG.md` | modified | Iteration 87 entries: the cursor-first scroll and the tester's progress pair. |

## Key decisions

- The group modal owns its scroll offset; the draw clamps it and writes it back, as the help screen
  and the `m` window already do. `ADR-0228`.
- The window follows the cursor only at its edges; a cursor row taller than the window is
  top-aligned; the result is clamped so the list cannot scroll past its end. `ADR-0228`.
- The progress pair is the `completed`/`total` of the operation the row already reads; no new event,
  query or column. `ADR-0221` decision 6.
- The offset is per-window, never persisted. Reopening after a create/edit/delete starts at zero and
  the first draw shows the cursor's row, so the reset is invisible in the case that matters.

**Deviation from the project guideline:** none.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo check -p neko-tui --all-targets` | passed | no errors |
| `cargo test -p neko-tui --lib group` | passed | 78 matching tests, including the new offset and render tests |
| `cargo test -p neko-tui --lib` | passed | 405 tests, 0 failures |
| `cargo check --workspace --all-targets` | passed | no errors |
| `cargo fmt --all --check` | passed | formatting clean |
| `python3 scripts/verify-static.py` | passed | 287 checks, 0 failed, 1 known build-cache warning |
| `python3 ~/.config/opencode/skills/iterative-development/scripts/check_report.py docs/iteration_reports/nekotui-rs-iteration-87-report.md` | passed | report complete, no contradictions |

**Pre-existing errors** (existed before the iteration, verified on the base commit):
- none added by this iteration; the workspace still carries the known manifest warnings about
  unused workspace fields and `tokio-stream`.

**Fixed errors and their regression tests** (test failed before the fix):
- The list scrolled under a cursor pinned to the bottom — `the_group_window_keeps_a_moving_cursor_until_an_edge` (arithmetic) and `the_group_list_window_follows_the_cursor_only_at_its_edges` (rendered buffer).
- A running tester showed no progress — `a_running_tester_marks_its_group_and_is_not_persisted` now pins `(0/3)`, `(2/3)` and the `total: None` shape.

## Commands

```bash
# build
cargo check --workspace --all-targets

# tests
cargo test -p neko-tui --lib
cargo test -p neko-tui --lib group

# static and report checks
python3 scripts/verify-static.py
python3 ~/.config/opencode/skills/iterative-development/scripts/check_report.py \
  docs/iteration_reports/nekotui-rs-iteration-87-report.md
```

**Manual verification:**
1. Rebuild the packaged application and open `G` on a list longer than the window.
2. Move the cursor to the bottom so the list has scrolled, then press `↑` several times: the
   highlight moves up one row per press and the top row stays in place until the highlight reaches
   the top edge.
3. Press `↓` at the bottom edge: the highlight stays on the bottom line and the list scrolls one
   row, as in the server table.
4. Press `↑` on the first row: the cursor jumps to the last row and the window shows the last page.
5. Start `l` on a large group and open `G`: its row reads `⏱ testing... (N/M)` in yellow, with `N`
   growing as the sweep runs.

## Not done and limitations

none

## Notes for the next iteration

- The offset resets when the modal is reconstructed after a create/edit/delete. It is invisible in
  practice because the first draw scrolls to the cursor, but carrying it through those three modal
  states would make the return perfectly still if that ever becomes noticeable.
- The progress pair appears on every group marked by an `all-groups` sweep, which is the existing
  scope rule: the row says "this group is part of that run", and the pair is the run's, not the
  group's own share.
- The same `group_list_offset` shape would fit the profile and split-rule lists if one of them ever
  grows beyond the window; neither was in scope here.
