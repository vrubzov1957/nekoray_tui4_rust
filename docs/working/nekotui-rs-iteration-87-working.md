# Working document: iteration 87 — the group list moves the cursor before it scrolls, and a running tester shows its progress

> Document status: done
> Started: 2026-11-22 · Last updated: 2026-11-22 23:05

## 1. Task

| # | Item | Expected result | Status | Evidence |
|---|---|---|---|---|
| 1 | `↑`/`↓` in the `G` list must move the cursor by one row; the list may only scroll when the cursor reaches an edge | With the cursor at the bottom of a scrolled list, `↑` moves the highlight up and leaves the top row in place; the wrap still reaches the last page | done | `group_list_offset`, `ModalState::GroupManager::scroll`, `ADR-0228` |
| 2 | A running tester must show how many of how many rows it has completed, left of the yellow `testing...` mark | The group row reads `⏱ testing... (42/324)` in the same yellow, taken from the operation snapshot | done | `push_test_mark`, `ADR-0221` decision 6 |
| 3 | Pin both behaviours and run the stack checks | Unit and rendered-buffer tests, ADR, CHANGELOG, static verifier, workspace check | done | §7 |

## 2. Initial repository state

- `HEAD` is `484a20f` (iterations 85–86). The working tree is clean.
- The behaviour is in `crates/neko-tui/src/modal/mod.rs`: `ModalState::GroupManager` drew its rows
  through a paragraph whose offset was derived from the cursor only.
- The running tester's mark is composed by `push_test_mark` in the same file; the operation snapshot
  already carries `completed` and `total`.

## 3. Recon

### Why the list scrolled instead of the cursor moving

The render computed:

```rust
let cursor_start = line_counts.iter().take(*index).fold(0u16, |acc, &n| acc.saturating_add(n));
let cursor_end = cursor_start.saturating_add(cursor_height);
let offset = cursor_end.saturating_sub(list.height).min(max_offset);
```

`offset = cursor_end - height` is a bottom anchor: the window's last line is the cursor's last line
whenever the list overflows. The cursor is therefore pinned to the bottom edge and a `↑` press moves
both the cursor and the window by one line, so the highlight stays put on screen while the rows
move. The offset was also not stored anywhere, so a "follow only at the edges" rule had nothing to
compare against.

The help screen and the `m` window already carry a `scroll: u16` in their modal state, are clamped
by `modal::render`, and write the clamped value back after the match. The group manager was the one
scrolling window outside that pattern.

### What the operation snapshot already offers

`neko_domain::OperationSnapshot` carries `completed` and `total`; `OperationProgress` events are
upserted into `state.status.operations` by the TUI (`upsert_operation`), and the footer already
renders them as `latency 42/324`. The group row's `push_test_mark` found the same operation but threw
away everything except its kind, so the counts were displayed everywhere except on the row the user
was looking at. No new event, query or column is needed.

## 4. Work plan

- [x] Step 1 — read the group modal's offset arithmetic and the write-back pattern of the other
  scrolling modals.
- [x] Step 2 — add `scroll: u16` to `ModalState::GroupManager`; update every constructor.
- [x] Step 3 — extract `group_list_offset` and make the draw clamp and write back its result.
- [x] Step 4 — append `(completed/total)` to the yellow running mark, omitted when `total` is `None`.
- [x] Step 5 — unit tests for the offset edges and clamp; a rendered-buffer test for the exact
  complaint and the wrap.
- [x] Step 6 — pin both decisions in `verify-static.py`, an ADR, the ADR-0221 amendment and the
  CHANGELOG.
- [x] Step 7 — run the crate and workspace checks and write the report.

## 5. Decisions

- **Decision:** the group modal owns its scroll offset, clamped and written back by the draw, the
  same mechanism as `Help` and `Connections`. The offset is a line count, because a wrapped group
  row covers several lines. `ADR-0228`.
- **Decision:** the window follows the cursor only at its edges; a cursor row taller than the window
  is top-aligned; the result is clamped to the last page. The wrap needs no special case.
- **Decision:** the progress pair comes from the operation snapshot and is shown only while a
  tester runs and only when `total` is known. `ADR-0221` decision 6.
- **Risk:** the offset resets to zero when the modal is reopened after a create/edit/delete. The
  first draw's visibility correction still shows the row the action left the cursor on, so the user
  never lands on an unrelated page. Persisting the offset across those transactions would require
  carrying it in three other modal states for no visible gain.
- **Must not break:** the pinned footer, the wrapping-aware cursor height, the full-width selection
  background, the sort/reorder keys, and the virtual `Zapret` row's position.

## 6. Open questions

- Question: should the progress pair also appear in the sidebar's current-group row? → cautious
  option: no for this iteration. The report is about the `G` list, and the footer already carries
  the same counts while anything tests.
- Question: should the offset survive a sort that keeps the same group? → no: the cursor follows the
  group and the draw brings its new line into view; the offset is a window, not an identity.

## 7. Verification log

| When | Command | Result | Notes |
|---|---|---|---|
| 2026-11-22 22:55 | `cargo check -p neko-tui --all-targets` | passed | no errors |
| 2026-11-22 22:57 | `cargo test -p neko-tui --lib group` | passed | 78 matching tests, including the new offset and render tests |
| 2026-11-22 22:58 | `cargo test -p neko-tui --lib` | passed | 405 tests, 0 failed |
| 2026-11-22 23:00 | `cargo check --workspace --all-targets` | passed | no errors |
| 2026-11-22 23:00 | `cargo fmt --all --check` | passed | — |
| 2026-11-22 23:03 | `python3 scripts/verify-static.py` | passed | 287 checks, 0 failed, 1 known build-cache warning |

## 8. Step log

- 22:47 — the offset is derived as `cursor_end - height`; that is the bottom anchor, not a bug in
  the key handling.
- 22:50 — the help screen and `m` window already store and write back a clamped offset.
- 22:53 — `GroupManager` carries `scroll`, the offset rule is a pure function, and the key handler is
  unchanged.
- 22:56 — the running mark appends the operation's own counts; the rendered test reproduces the
  reported press.
- 23:00 — crate and workspace checks pass.

## 9. Manual check after the rebuild

1. Open `G` with a list longer than the window.
2. Move the cursor to the bottom so the list scrolls, then press `↑` several times. The highlight
   should move up one row per press while the top row stays where it is, until the highlight reaches
   the top edge; only then should the list scroll by one.
3. Press `↓` at the bottom edge: the cursor stays on the bottom line and the list scrolls one row,
   as in every other list.
4. Press `↑` on the first row: the cursor jumps to the last row and the window shows the last page.
5. Start `l` on a large group and open `G`: the group's row should read
   `⏱ testing... (N/M)` in yellow, with `N` growing as the sweep runs.
