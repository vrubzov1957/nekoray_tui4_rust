# Working document: iteration 94 — the mega-chain mode is a context

> Document status: done
> Started: 2026-11-23 · Last updated: 2026-11-23
> This is the iteration's memory. After context compaction, re-read it in full and compare it with `git status`. It must describe the real state of the working tree, not intentions.

## 1. Task

| # | Task item | Acceptance criterion (verifiable) | State | Evidence |
|---|---|---|---|---|
| 1 | A group switch must not disarm the mega-chain mode | Armed mode survives `[`/`]` and the group manager | done | `reducer::mega_key_tests::a_modal_opening_keeps_the_mode_armed`, `state::mega_reconcile_tests` |
| 2 | While armed, the title bar background is yellow and outranks other state colours | `header_mode` returns the mega surface over TUN/SYSTEM/SOCKS/channel/idle | done | `render::tests::the_armed_mode_paints_the_title_bar_yellow_over_every_other_rung` |
| 3 | `shift+m` on a non-AUX row warns in a modal, not the footer | A modal `MegaWarning` names the prerequisite | done | `reducer::mega_key_tests::a_row_without_a_channel_raises_a_modal_warning`, `the_zapret_view_raises_a_modal_warning` |
| 4 | The mode ends only by hand, plus the two confirmed facts | Numbers, modals and groups keep it; `Esc`/`shift+m` end it; `Zapret` view and a vanished channel end it with a named flash | done | `app::mega_mode_tests::{a_refused_number_keeps_the_mode_armed, a_move_onto_an_occupied_port_asks_once_and_names_both_chains, an_attach_on_a_free_port_goes_straight_to_the_backend}`, `state::mega_reconcile_tests::{a_channel_leaving_the_plan_ends_the_mode_and_says_why, the_zapret_view_ends_the_mode_and_says_why}` |
| 5 | The tester's report is clipped with `…` and keeps its `⇉` | Rendered row at 96 columns shows both | done | `table::cell_fit_tests::a_long_test_result_is_cut_with_an_ellipsis_and_keeps_the_chain_mark` |
| 6 | A third-level exit can share the LAN and its mark becomes `=` | Compiler emits `0.0.0.0`; live run toggles it and carries a request; marker test | done | `compiler::tests::a_third_level_exit_moves_its_listener_to_the_lan`, `neko-control/tests/mega_live.rs`, `table::role_mark_tests` |
| 7 | No process garbage from the mode | Removal stops the child; `stop_runtime` stops mega before AUX; the live harness cleans up | done | `coordinator::stop` (`stop_mega` first), `mega_live` cleanup |

States: `not started` · `in progress` · `partial (remaining: …)` · `done` · `unclear (question: …)` · `not done (reason: …)`

## 2. Initial repository state

- Branch and commit at start: `main` at `328c601` (iteration 93), clean tree.
- Uncommitted changes at start: none.
- `repo_recon.py`: Rust workspace, 20+ crates; ADR set `ADR-0001`…`ADR-0245`; stash with one foreign
  entry left untouched.
- The running bundle was `dist/darwin-arm64/nekotui` 0.1.88 — older than the mega-chain build — so
  every report was reproduced against the code, not against that process.

## 3. Code map

| File / module | Responsibility | What to change | What to verify |
|---|---|---|---|
| `crates/neko-tui/src/state.rs` | `MegaControl`, `reconcile_mega_control`, `MegaWarning` | sticky mode; two auto-exits; named flash | state tests |
| `crates/neko-tui/src/reducer.rs` | `shift+m` arming | footer notices → `MegaWarning`; stop clearing on a modal | reducer tests |
| `crates/neko-tui/src/app.rs` | `mega_gesture`, `Esc` | do not clear on a number; refusal keeps the mode and names the port | app tests |
| `crates/neko-tui/src/render.rs` | `header_mode`, footer chip | mega surface first; yellow accent | render test |
| `crates/neko-tui/src/theme.rs` | palette | `HEADER_MEGA_SURFACE` | render test |
| `crates/neko-tui/src/table.rs` | `server_table` | fit `test result` and `traffic`; reserve ` ⇉` | rendered fit test |
| `crates/neko-runtime/src/singbox/compiler.rs` | `compile_mega` | pin `0.0.0.0` when `share_lan` | compiler test |
| `crates/neko-control/tests/mega_live.rs` | live three-node run | LAN round trip; harness cleanup; port avoidance | ignored live test |
| `docs/adr/ADR-0246-…` | decision record | the new contract | `check_report` / review |

## 4. Hypotheses and checks

| # | Hypothesis about the cause | How to check | Result | Conclusion |
|---|---|---|---|---|
| H1 | A group switch disarms because `reconcile_mega_control` treats any modal as an exit, and group switching goes through the manager window | Read `reconcile_mega_control` and the group-manager path | the only "window" branch is the modal rule; direct `[`/`]` never touched the mode | confirmed as the reachable cause; the rule was removed |
| H2 | The mode is re-derived from the cursor row after a switch | Read `mega_control_parent_port` | it reads the plan by port, never the cursor | rejected |
| H3 | The header has no state slot for the mode | Read `header_mode` | five rungs, none of them mega | confirmed |
| H4 | The result cell is not fitted at all | Read `server_table` | `address`/`name` pass through `fit_cell`; `result` and `traffic` do not | confirmed |
| H5 | A third-level child ignores `share_lan` | Read `compile_mega` | `child.share_lan` already chooses `0.0.0.0`; no proof existed | partially confirmed: works, unproven |
| H6 | The live test leaks processes | `ps` after a passing run | Primary/AUX/mega children survived the test process | confirmed: harness-only; `stop_runtime` added |

## 5. Work plan

- [x] Step 1 — make the mode sticky in `reducer`, `app` and `reconcile`
- [x] Step 2 — the two auto-exits and their flash sentence
- [x] Step 3 — yellow title bar in `header_mode`
- [x] Step 4 — `MegaWarning` modals for every failed arming
- [x] Step 5 — fit the result/traffic cells and reserve `⇉`
- [x] Step 6 — pin third-level LAN sharing (compiler + live test + marker)
- [x] Step 7 — harness cleanup and port avoidance
- [x] Step 8 — ADR, CHANGELOG, version, tests, report

## 6. Decisions, risks, must-not-break

- Decision: the mode is sticky; only `Esc` and `shift+m` end it by hand (ADR-0246).
- Decision: the `Zapret` view and a channel that left the plan end it automatically, with one flash
  naming the arming and the reason (ADR-0246). The maintainer confirmed both in the same round.
- Decision: the title bar turns yellow and outranks every other rung (ADR-0246).
- Decision: failed arming is a `MegaWarning` modal (`MegaNeedsChain` renamed) (ADR-0246).
- Decision: the `⇉` is reserved two cells, so the ellipsis and the chain mark coexist (ADR-0246).
- Decision: third-level LAN sharing is the existing `share_lan` field; only proof was added
  (ADR-0246).
- Risk: mode armed behind a modal means the numbers do nothing until it closes. Accepted: the mode is
  not lost, and `Esc` closes the window first.
- Must not break: `Esc` on the main screen still leaves the mode before cancelling a restore;
  `shift+<n>` checks the mode before the AUX meaning; the `Zapret` view still maps numbers to
  strategies.
- Must not break: a clipped cell that fits stays untouched; a non-chained result keeps the plain fit.

## 7. Open questions

- None blocking. A future `shift+m` inside a modal would need a modal-level binding; today `Esc`
  closes the window first.

## 8. Verification log

| Date and time | Command | Result | Notes |
|---|---|---|---|
| 2026-11-23 | `cargo test -p neko-tui --lib` | passed | 450 tests |
| 2026-11-23 | `cargo test -p neko-control --lib` | passed | 203 tests, 1 ignored |
| 2026-11-23 | `cargo test -p neko-control --test mega_live -- --ignored` | passed | two consecutive runs, 0 leftovers |
| 2026-11-23 | `cargo test -p neko-runtime --lib` | failed | 527 passed, 4 pre-existing `zapret::lan_relay` (`127.0.0.2`, os error 49) |
| 2026-11-23 | `cargo test --workspace --exclude neko-runtime` | passed | all crates |
| 2026-11-23 | `cargo fmt --all -- --check` | passed | — |
| 2026-11-23 | `python3 scripts/verify-static.py` | passed | 308 passed, 0 failed, 1 warned |
| 2026-11-23 | `cargo clippy …` | no new findings | base warnings remain elsewhere |

## 9. Step log

- 2026-11-23 — Read `ADR-0243`, the reducer/app/state/render/table paths and the live test; H1–H6
  recorded. Next: make the mode sticky.
- 2026-11-23 — Sticky mode, `MegaWarning`, yellow header, result fit, LAN test, harness cleanup;
  docs and checks. Next: commit and report.
