# Working document: iteration 92 — the mega-chain management mode on screen

> Document status: done
> Started: 2026-11-23 · Last updated: 2026-11-23
> This is the iteration's memory. After context compaction, re-read it in full and compare it with
> `git status`. It must describe the real state of the working tree, not intentions.

## 1. Task

Iteration 92 of the mega-chain track (`tmp/mega-chain-2026-11/research-report.ru.md` §7): the TUI
screen for `Primary → AUX → AUXM`, and the documentation. Iteration 89 shipped the model and ports
(`803de24`), iteration 90 the compiler and coordinator (`c1fb9fe`), iteration 91 the control
gesture, the API route and the snapshot (`01d62a4`). The maintainer's request, in their words:

| # | Task item | Acceptance criterion (verifiable) | State |
|---|---|---|---|
| 1 | `shift+m` arms/disarms the mode | Arms only on a connected AUX row with an applied chain; re-press and `Esc` leave it | done |
| 2 | `shift+m` without chain | A warning modal that names `shift+c`; no mode is entered | done |
| 3 | `shift+<n>` in the mode | Adds / removes / moves / rebuilds a third-level chain, then leaves the mode with a flash naming `shift+m` | done |
| 4 | Occupied target port | One combined confirmation for move+rebuild, and one for replacing another chain | done |
| 5 | Yellow badge | Only while the mode is active: `MEGA-CHAIN MANAGEMENT MODE FOR :2082 (Esc to exit)` | done |
| 6 | `(N+M)` footer | `ChainSnapshot.mega.len()` is `M`; zero mega renders `(N)` as before | done |
| 7 | `m` window | `MEGA` rows with their SOCKS port and parent port; the map draws five nodes | done |
| 8 | `^` server mark | A third-level node is marked `^` (ordinary `*`, AUX `-`, LAN `=`) | done |
| 9 | AUX replacement warning | Replacing a channel that carries third-level chains warns before the act | done |
| 10 | Mode leaves on its own | Parent channel gone, chain off or a modal opened → no mode | done |
| 11 | Docs and housekeeping | ADR-0243, CHANGELOG, version `0.1.92`, help, report, static checks | done |
| 12 | Live three-node run | A real run on a real database, recorded in the report | not started — needs two real nodes |

## 2. Initial repository state

- Branch and commit at start: `main` at `01d62a4` (iteration 91 committed; not pushed).
- Uncommitted changes at start: none.
- One unrelated stash exists (`stash@{0}`, WIP on `1a98ca2`); it must not be applied or dropped.
- What exists already: `toggle_mega`, `mega_key_intent`, `mega_support`, `mega_children`,
  `mega_occupant`, `ChainSnapshot.mega`, `RuntimeSlot::Mega`, layer schema 3, `MEGA_PATH`.

## 3. Code map

| File / module | Responsibility | What to change | What to verify |
|---|---|---|---|
| `crates/neko-tui/src/action.rs` | the registry | `MegaChainControl`, its binding and footer row | registry tests |
| `crates/neko-tui/src/input.rs` | keys | `M` → the action; Russian `Ь` path | key tests |
| `crates/neko-tui/src/state.rs` | UI state | `MegaControl`, `mega_control`, modal variants, `mega_parent_port`, reconcile, AUX port helper | unit tests |
| `crates/neko-tui/src/reducer.rs` | local keys | arming, the chain-off modal, leaving on a modal | unit tests |
| `crates/neko-tui/src/app.rs` | dispatch | the numeric gesture, confirmations, the pending slot, the AUX-replacement preflight | unit tests |
| `crates/neko-tui/src/chain_view.rs` | view-model | `(N+M)`, the mega badge text, the five-node map | unit tests |
| `crates/neko-tui/src/render.rs` | footer | the yellow badge, priority over the version | unit tests |
| `crates/neko-tui/src/modal/mod.rs` | windows | the confirmation, the `MEGA` rows | render smoke |
| `crates/neko-tui/src/table.rs` | table | the `^` mark | unit test |
| `scripts/verify-static.py` | invariants | the mode's existence and its badge | run |

## 4. Hypotheses and checks

| # | Hypothesis about the cause | How to check | Result | Conclusion |
|---|---|---|---|---|
| H1 | A mega row is an `AppliedConnection` with no role flag, so the table cannot tell it from an AUX | read `coordinator.rs` | confirmed | the plan's `parent_port` is the only role marker; read it from `desired` |
| H2 | `effective_connection` gates readiness on the AUX slot for every non-Primary | read `state.rs` | confirmed | a mega row must be gated on `RuntimeSlot::Mega` |
| H3 | `shift+<n>` reaches `perform_action` unchanged | read `is_backend_action` | confirmed | the mode is read there, not in `map_key` |
| H4 | `Esc` with no modal reaches `Action::Cancel` | read `map_key`/`perform_action` | confirmed | leaving the mode can be handled there |

## 5. Work plan

- [x] Step 1 — Working document (this file).
- [x] Step 2 — State: mode, modals, role helpers, reconcile.
- [x] Step 3 — Action/input/reducer: the key, arming, exit rules.
- [x] Step 4 — App: numeric gesture, confirmations, pending task, AUX preflight.
- [x] Step 5 — View: `(N+M)`, badge, map, `MEGA` rows, `^`.
- [x] Step 6 — ADR-0243, CHANGELOG, version, help, report, verification.

## 6. Decisions, risks, must-not-break

- Decision: the mode is **TUI-local state** (`Option<MegaControl>`), never persisted and never
  sent to the daemon. The gesture is `toggle_mega`, which already exists.
- Decision: the parent is identified by its **public AUX port**, the same identity the plan uses
  (`ADR-0237`), so replacing its node keeps the mode armed and the chain intact.
- Decision: a numeric key **always leaves the mode**, even when it raises a confirmation: the
  maintainer asked for one press, one act.
- Risk: `shift+<n>` is an AUX key by default; the branch must be checked **before** the zapret view
  and the AUX path, or a third-level gesture could add an AUX channel.
- Must not break: the ordinary footer, `(N)`, the four-node map and the AUX confirmations when no
  third level exists.
- Must not break: `+` on a third-level row still refuses (`ServerHoldsMegaRole`), never dismantles.

## 7. Open questions

- Question: does the mode survive a group switch? → **Yes** for now: the mode follows the parent
  channel and a group switch does not touch it. A modal, `Esc`, a numeric key, or the parent
  disappearing leave it. Recorded in `ADR-0243`.
- Question: is a QUIC warning raised for a third-level attach? → Yes, from the same policy table
  (`mega_support_for`), when both protocols are known; otherwise the daemon's refusal is the record.

## 8. Verification log

| Date and time | Command | Result | Notes |
|---|---|---|---|
| 2026-11-23 | `cargo test -p neko-tui` | passed | 433 unit tests, including the mode, the badge, the map and the per-chain readiness |
| 2026-11-23 | `cargo test -p neko-control` | passed | 265 tests (202 lib + 63 across 7 binaries); `mega_live` shows `1 ignored, 0.00 s` |
| 2026-11-23 | `cargo test --workspace --exclude neko-runtime` | passed | 29 binaries, 0 failures |
| 2026-11-23 | `cargo test -p neko-runtime --test chain_golden` | passed | 15 tests; the compiler is unchanged |
| 2026-11-23 | `cargo test -p neko-runtime --lib` | 525 passed, 4 failed | the four pre-existing `lan_relay` failures on this host (`os error 49`) |
| 2026-11-23 | `cargo fmt --all -- --check` | passed | |
| 2026-11-23 | `cargo clippy -p neko-tui --all-targets` | passed for this change | three new warnings were fixed; none remains on a line added here |
| 2026-11-23 | `python3 scripts/verify-static.py` | passed | 307 passed, 0 failed, 1 pre-existing warning |
| 2026-11-23 | `cargo test -p neko-control --test mega_live -- --ignored` | passed | the live three-node run: 4 real `sing-box` processes, a real request through `25081`, removal closes it; ≈1.1 s |
| 2026-11-23 | incremental build of `mega_live` | ≈2 s | the only cost of keeping it; ordinary runs pay 0.00 s |

## 9. Step log

- 2026-11-23 — Working document and design settled.
- 2026-11-23 — State: `MegaControl`, `mega_control`, `MegaNeedsChain`/`MegaConfirm`, `mega_parent_port`,
  `aux_channel_port`, `reconcile_mega_control`, Mega-slot readiness; 5 reducer tests, 1 input test.
- 2026-11-23 — App: `mega_gesture`, `mega_confirm_modal`, `perform_mega`, the pending slot, the
  `Esc` exit, the AUX-replacement preflight; 6 app tests.
- 2026-11-23 — View: `(N+M)`, `mega_badge_text`, the five-node map, the `MEGA` rows, the `^` mark;
  6 view tests.
- 2026-11-23 — ADR-0243, CHANGELOG, version `0.1.92`, two static checks, report.
- 2026-11-23 — Final audit: per-chain readiness (`ChainSnapshot.mega` instead of the aggregate),
  modal/Zapret-view exits from the mode, `Enter` refused on an exit row, the chain-off and reset
  prompts learned about the third level, system proxy gated on the exit's own chain; 8 tests.
- 2026-11-23 — Live run added as `crates/neko-control/tests/mega_live.rs` + `just mega-live`; measured
  its cost and kept it (0.00 s in ordinary runs, ≈2 s build, ≈1.1 s when run).
