# Iteration 94 report: the mega-chain mode is a context

**Project:** NekoTUI Rust · **Date:** 2026-11-23 · **Working document:** `docs/working/nekotui-rs-iteration-94-working.md`

## Status

**SUCCESS**

The three-level mode now survives the things a user does between exits, owns the title bar's colour,
warns in a window when it cannot arm, and leaves by itself only when a number stops meaning a chain.
The tester's report is fitted with an ellipsis that keeps the `⇉` chain mark, LAN sharing on a
third-level exit is proven end to end, and the live harness no longer leaks the engines it starts.

## What was done

1. **A group switch no longer disarms the mode** — **done**. The merge of iteration 92 ended the mode
   on any modal, and the group manager is a modal; direct `[`/`]` never touched it. The rule is gone:
   `reconcile_mega_control` now owns only two automatic exits. Evidence:
   `reducer::mega_key_tests::a_modal_opening_keeps_the_mode_armed`,
   `state::mega_reconcile_tests::a_window_opened_from_the_backend_path_keeps_the_mode_armed`.
2. **The title bar turns yellow while the mode is armed** — **done**. `header_mode` checks
   `mega_control` before the TUN, the system proxy, SOCKS and both greys; it returns
   `HEADER_MEGA_SURFACE` with `YELLOW` as the accent, and the footer chip with the channel number
   stays. Evidence: `render::tests::the_armed_mode_paints_the_title_bar_yellow_over_every_other_rung`
   holds the TUN underneath and asserts the mode wins.
3. **A failed `shift+m` is a warning in a modal** — **done**. `MegaNeedsChain` became `MegaWarning`,
   and every refused arm raises it: chain mode off, plan not applied, the `Zapret` view, no cursor, a
   third-level exit, the Primary, and a row with no AUX channel. Each body names the keys that fix
   it. Evidence: `reducer::mega_key_tests::{a_row_without_a_channel_raises_a_modal_warning,
   the_zapret_view_raises_a_modal_warning}`.
4. **The mode ends only where it must** — **done**. A number acts and leaves the mode armed; a
   confirmation or any other window keeps it; `Esc` and a second `shift+m` end it by hand. The two
   facts the maintainer confirmed end it automatically — entering the `Zapret` view, and the named
   AUX channel leaving the plan — and each writes one footer flash:
   `third-level chain arming off · the zapret view is not a server row · press shift+m to arm it
   again` (and the same sentence with `its AUX channel is no longer connected`). Evidence:
   `app::mega_mode_tests::{a_refused_number_keeps_the_mode_armed,
   a_move_onto_an_occupied_port_asks_once_and_names_both_chains,
   an_attach_on_a_free_port_goes_straight_to_the_backend}`,
   `state::mega_reconcile_tests::{a_channel_leaving_the_plan_ends_the_mode_and_says_why,
   the_zapret_view_ends_the_mode_and_says_why}`.
5. **The tester's report is fitted and keeps `⇉`** — **done**. `server_table` fits the `test result`
   and `traffic` cells against the columns it lays out, reading them from the end so `svc`/`colo`
   cannot shift the index. `fit_result_cell` reserves the two cells of ` ⇉`: a long row renders
   `1234ms ↓56.… ⇉`. Evidence:
   `table::cell_fit_tests::a_long_test_result_is_cut_with_an_ellipsis_and_keeps_the_chain_mark`.
6. **A third-level exit shares the LAN like any other node** — **done**. `compile_mega` already read
   `child.share_lan`; the missing part was proof. A compiler test pins the emitted `listen:
   0.0.0.0`, the live three-node run toggles `_` on the exit, asserts the applied connection is
   `0.0.0.0:port` with `share_lan = true`, carries a real request through it and turns it off, and
   the table's `=` already outranks `^`. Evidence:
   `compiler::tests::a_third_level_exit_moves_its_listener_to_the_lan`,
   `crates/neko-control/tests/mega_live.rs`, `table::role_mark_tests`.
7. **The mode leaves no unfinished process behind** — **done**. The product's stop path already
   stops every third-level child before the AUX and the Primary; the live harness was the leak: it
   started an embedded runtime and never stopped it. `mega_live` now calls `stop_runtime` at the end
   and its shadowsocks farm avoids the plan's `BASE`/`CONTROLLER` windows, so the ignored test passes
   twice in a row and leaves zero processes. Evidence: `coordinator::stop` (`stop_mega` first) and
   two consecutive `mega_live` runs, `ps` empty afterwards.

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-tui/src/state.rs` | modified | sticky `mega_control`; `reconcile_mega_control` keeps only the Zapret view and a vanished channel, with the `arming off` flash; `MegaWarning` doc; field doc |
| `crates/neko-tui/src/reducer.rs` | modified | `MegaWarning` for every refused arm; no clearing on a modal; `mega_arm_warning` helper |
| `crates/neko-tui/src/app.rs` | modified | `mega_gesture` no longer clears the mode; the refusal notice names the armed port |
| `crates/neko-tui/src/render.rs` | modified | `header_mode` gives the armed mode the first rung; yellow surface test |
| `crates/neko-tui/src/theme.rs` | modified | `HEADER_MEGA_SURFACE` |
| `crates/neko-tui/src/table.rs` | modified | `test result`/`traffic` fitted; `fit_result_cell` reserves ` ⇉`; rendered test; `state_with_row` helper |
| `crates/neko-tui/src/modal/mod.rs` | modified | render arm renamed to `MegaWarning` |
| `crates/neko-runtime/src/singbox/compiler.rs` | modified | compiler test for a LAN-shared third-level inbound |
| `crates/neko-control/tests/mega_live.rs` | modified | LAN round trip on the exit; `stop_runtime` cleanup; farm avoids the plan's ports |
| `docs/adr/ADR-0246-the-mega-chain-mode-is-a-context.md` | new | the contract: sticky mode, two automatic exits, yellow header, modal warning, reserved `⇉`, LAN proof, harness cleanup |
| `CHANGELOG.md` | modified | iteration 94 entry |
| `Cargo.toml`, `Cargo.lock` | modified | version `0.1.94` |
| `docs/working/nekotui-rs-iteration-94-working.md` | new | iteration memory |
| `docs/iteration_reports/nekotui-rs-iteration-94-report.md` | new | this report |

## Key decisions

- The mode is a **context**, not a one-shot gesture: numbers, groups and windows leave it armed, and
  only `Esc`/`shift+m` end it by hand — ADR-0246:
  `docs/adr/ADR-0246-the-mega-chain-mode-is-a-context.md`.
- Two facts still end it automatically, because they make the numbers mean something else or the
  channel disappear: the `Zapret` view and a channel that left the plan. Both name the arming and the
  reason in one footer flash — ADR-0246.
- The title bar is yellow and outranks every other state colour; the footer keeps the chip that says
  which channel — ADR-0246.
- A failed arming is a modal, because every body is a three-key prerequisite — ADR-0246.
- The `⇉` is reserved two cells so the ellipsis and the chain mark coexist — ADR-0246.
- Third-level LAN sharing is the existing `share_lan` field on the existing connection type; only the
  proof was missing — ADR-0246.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo test -p neko-tui --lib` | passed | 450 tests, 0 failures |
| `cargo test -p neko-control --lib` | passed | 203 tests, 0 failures, 1 ignored |
| `cargo test -p neko-control --test mega_live -- --ignored` | passed | run twice consecutively; LAN round trip; 0 processes left |
| `cargo test -p neko-runtime --lib` | failed | 527 passed, 4 failed — the pre-existing `zapret::lan_relay` tests (`127.0.0.2`, os error 49) |
| `cargo test --workspace --exclude neko-runtime` | passed | all crates, including neko-import 273 and neko-store 63 |
| `cargo fmt --all -- --check` | passed | — |
| `python3 scripts/verify-static.py` | passed | 308 passed, 0 failed, 1 warned (generated build caches, pre-existing) |
| `cargo clippy -p neko-tui -p neko-runtime -p neko-control --all-targets` | no new findings | the base's unrelated warnings remain |

**Pre-existing errors** (existed before the iteration, verified on the base commit `328c601`):
- `zapret::lan_relay::tests::{the_lan_address_binds, dropping_a_forwarder_frees_the_port, …}` — four
  tests bind `127.0.0.2`, which this machine refuses with `os error 49` (`AddrNotAvailable`).
- `verify-static.py` reports one warned check about generated build caches (`dist`, `target`), as it
  did in iteration 93.
- Clippy findings outside the changed modules are unchanged from the base.

**Fixed errors and their regression tests** (test failed before the fix):
- A number used to clear the mode — `a_refused_number_keeps_the_mode_armed`,
  `an_attach_on_a_free_port_goes_straight_to_the_backend`: `crates/neko-tui/src/app.rs`.
- A modal used to clear the mode — `a_modal_opening_keeps_the_mode_armed`,
  `a_window_opened_from_the_backend_path_keeps_the_mode_armed`: `crates/neko-tui/src/reducer.rs`,
  `crates/neko-tui/src/state.rs`.
- A failed arming used to be a footer notice — `a_row_without_a_channel_raises_a_modal_warning`,
  `the_zapret_view_raises_a_modal_warning`: `crates/neko-tui/src/reducer.rs`.
- The result cell used to lose its `⇉` with no ellipsis —
  `a_long_test_result_is_cut_with_an_ellipsis_and_keeps_the_chain_mark`:
  `crates/neko-tui/src/table.rs`.

## Commands

```bash
# build
cargo build -p nekotui

# tests
cargo test -p neko-tui --lib
cargo test -p neko-control --lib
cargo test -p neko-control --test mega_live -- --ignored
cargo test --workspace --exclude neko-runtime
cargo fmt --all -- --check
python3 scripts/verify-static.py

# run
dist/darwin-arm64/nekotui
```

**Manual verification:**
1. Start the bundle, turn chain mode on (`shift+c`), connect a Primary and an AUX channel, put the
   cursor on the AUX row and press `shift+m`.
2. The whole title bar turns yellow; the footer chip says `MEGA-CHAIN MANAGEMENT MODE FOR :2082`.
3. Press `[` / `]` and open the group manager: the bar stays yellow and the mode is still armed after
   the window closes.
4. Press `shift+1`, `shift+2`: each attaches a chain and the mode remains armed.
5. Move the cursor to a row that is not a connected AUX and press `shift+m`: a warning modal names
   the row's problem and the keys that fix it.
6. Press `]` into the `Zapret` view: the footer flashes
   `third-level chain arming off · the zapret view is not a server row …`.
7. Test a long report: a chained row at width ≥ 96 shows `…` and `⇉`; press `_` on a third-level
   exit — its mark becomes `=` and another device can use `socks://@<lan-ip>:<port>`.
8. Quit with `q`; `ps` shows no `sing-box`/`sing-box-lx` child under the runtime directory.

## Not done and limitations

none

## Notes for the next iteration

- The maintainer's machine carried 175 orphaned `sing-box-lx` WARP sidecars from a run 2.5 days old
  whose parent process was gone. The product's `stop_runtime` does clean them in a normal quit; the
  orphans came from a kill or crash, which no in-process path can repair. A future iteration could
  sweep a runtime directory whose owner no longer exists.
- A modal can now sit over an armed mode; if a future modal starts using digits, the mode's "numbers
  are free" premise must be re-checked.
- The live harness is repeatable again; keep the `stop_runtime` call and the port reservation when
  extending it.
