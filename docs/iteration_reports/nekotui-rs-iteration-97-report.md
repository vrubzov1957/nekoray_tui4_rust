# Iteration 97 report: the footer test strip fits any terminal and says what it hid

**Project:** NekoTUI · **Date:** 2026-11-24 · **Working document:** `docs/working/nekotui-rs-iteration-97-working.md`

## Status

**SUCCESS** — all five items are implemented and pinned by rendered-buffer tests at four terminal
widths. The only remaining step is an optional live eyeball with several sweeps running, which the
tests already cover through `ratatui`'s own backend.

## What was done

1. **One full description, the rest compact** — **done**. The footer strip now renders the newest
   tester with the words it always had (`latency 15/133 · light 2 · full 4`); every older tester
   prints `⏱ 15/133 (2+4)` (or `⇅ 7/133 (3+1)` for speed), because the words are identical for all of
   them and the numbers are not. A **space** separates the glyph from the counters (terminals draw
   `⏱`/`⇅` two cells wide, so without it the mark sat on the first digit), and a single `|` separates
   the full description from the compact block — the compact entries keep two spaces, so the bar marks
   the step down in detail rather than a table's cells. Both were the maintainer's fixes after running
   the bundle. Evidence:
   `render::chain_footer_render_tests::only_the_newest_tester_keeps_the_words_and_the_older_ones_are_compact`
   asserts the full substring once and both compact forms, and counts the `light`/`full` words on the
   rendered line (exactly one of each);
   `the_full_description_is_separated_from_the_compact_block_by_one_bar` pins the bar, the two spaces
   between compacts, and the absence of a bar when only one tester runs.
2. **The compact pair keeps the full form's colours** — **done**. The `light` count is
   `theme::BLUE`, the `full` count `theme::GREEN`, both bold; the parentheses and the `+` are muted;
   the glyph is `theme::YELLOW`. Evidence:
   `the_compact_counts_keep_the_colours_of_the_full_pair` reads the styles out of the laid-out strip.
3. **The test items take at most three quarters of the footer** — **done**. `footer_strip` lays items
   out until the next one would pass `width * 3 / 4`, so a wide terminal shows more sweeps and a
   narrow one fewer; the fixed two-entry `take(2)` is gone, and so is the first draft's five-entry
   cap. Evidence: `the_strip_spends_three_quarters_on_tests_and_counts_the_rest` (twelve sweeps: the
   items stay inside three quarters at 200 columns and all twelve fit at 400).
4. **Hidden tests are counted at the right edge** — **done**. Anything not drawn — because of the
   three-quarter budget or because the count itself needed the room — is counted right-aligned in the
   quarter the items do not use: `3 tests hidden` for the twelve-sweep case at 200 columns, `2 tests
   hidden` for the maintainer's example of seven. Evidence: `the_hidden_count_sits_at_the_right_edge`
   asserts the rendered line ends with the label and the label starts past column 75 of a 100-column
   footer; the three-quarter test reparses the number and checks `shown + hidden == total`.
5. **The strip stays honest about what it drops** — **done**. A snapshot restore and a zapret sweep
   carry a message, so they keep their `snapshot 3/6 · applied` form, never push a tester into the
   compact shape, and never consume the one full description; when one of them is the hidden item the
   label says `N hidden` instead of `N tests hidden`. Evidence:
   `a_hidden_operation_that_is_not_a_tester_is_not_called_a_test`,
   `a_restore_strip_prints_its_phase_and_no_zeroed_measurement`.

The maintainer's correction to the first draft (a five-entry cap) is honoured: the width is the
budget, the count is the only constant.

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-tui/src/render.rs` | modified | `render_footer`'s inline strip replaced by the pure `footer_strip`; `FooterStrip`; full/compact/message item builders; the three-quarter budget and the right-aligned count; five rendered-buffer tests |
| `crates/neko-tui/src/modal/mod.rs` | modified | `test_icon` is `pub(crate)` so the footer's compact entries use the same glyphs as the group row |
| `docs/adr/ADR-0250-the-footer-strip-scales-with-the-terminal.md` | new | the decision, its alternatives and its maintenance rule |
| `docs/adr/ADR-0245-the-screen-says-what-it-has.md` | modified | decision 4 annotated as extended by `ADR-0250` |
| `CHANGELOG.md`, `Cargo.toml`, `Cargo.lock` | modified | iteration 97 entry, version `0.1.97` |
| `docs/working/nekotui-rs-iteration-97-working.md` | new | this iteration's memory |
| `docs/iteration_reports/nekotui-rs-iteration-97-report.md` | new | this report |

## Key decisions

- **One tester keeps the words; older ones are compact.** Repeating `latency`/`light`/`full` costs
  about 20 columns per entry and says nothing new. ADR-0250.
- **The budget is three quarters of the terminal, not a count.** A fixed five is too many on 80
  columns and too few on 240; the width is the real constraint (the maintainer's correction of this
  iteration's first draft). ADR-0250.
- **The count is at the right edge and counts what is really missing.** Dropping items silently is
  the defect being fixed; the label includes width drops as well as the budget's. ADR-0250.
- **A restore is not a test.** The label says `N hidden` when the dropped operation is a restore or a
  zapret sweep, and those operations keep their own form — the `ADR-0245` rule that the screen shows
  only what it measured. ADR-0250.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo test -p neko-tui` | passed | 474 tests (468 before + 6 new strip tests) |
| `cargo test -p neko-tui chain_footer_render_tests` | passed | 14 tests in the footer's rendered-buffer module (re-run after the glyph-space and bar fixes) |
| `cargo test --workspace --no-fail-fast` | passed except the four known `zapret::lan_relay` failures | 544 runtime lib (4 failed), 205 control lib, 24 layer, 18 chain, 11 warp, 7 zapret, 6 LAN, 2 recovery, 474 TUI, 69 store, 219 domain, 273 import, 141 platform, 20 API, 16/10/5 binaries, 21 xtask; `mega_live` ignored |
| `cargo fmt --all -- --check` | passed | — |
| `cargo clippy -p neko-domain -p neko-control -p neko-api -p neko-runtime -p neko-tui --all-targets` | no new findings | the base's warnings remain (`tokio-stream`, `authors`, `repository`, `similar_names`, …) |
| `python3 scripts/verify-static.py` | passed | 308 passed, 0 failed, 1 warned (build caches, pre-existing) |
| `cargo test -p neko-tui the_strip_spends_three -- --nocapture` (with temporary prints) | passed | at 200, 120 and 80 columns the items stop inside three quarters and the label ends at the right edge; the prints were removed before the final run |
| `cargo test -p neko-tui chain_footer_render_tests` | passed | 14 tests; the strip is asserted on the rendered buffer, not on a value |

**Pre-existing errors** (not regressions):
- Four `zapret::lan_relay` tests bind `127.0.0.2`, which this machine refuses with `os error 49`
  (`AddrNotAvailable`): `a_forwarder_carries_a_connection_to_the_loopback_port`,
  `dropping_a_forwarder_frees_the_port`, and the two publisher tests.
- `verify-static.py` keeps its one pre-existing warning about generated build caches.

**Fixed errors and their regression tests** (the behaviour failed before the fix):
- A sixth running sweep was dropped with no indication — `the_strip_spends_three_quarters_on_tests_and_counts_the_rest`.
- Every sweep repeated the same words — `only_the_newest_tester_keeps_the_words_and_the_older_ones_are_compact`.

## Commands

```bash
# build
just package-macos

# tests
cargo test -p neko-tui
cargo test --workspace --no-fail-fast
cargo fmt --all -- --check
cargo clippy -p neko-domain -p neko-control -p neko-api -p neko-runtime -p neko-tui --all-targets
python3 scripts/verify-static.py

# run
just run-package
```

**Manual verification:**
1. Build the bundle (`just package-macos`) and run it (`just run-package`).
2. Start a latency sweep on the current group (`t`), then on two or three other groups (switch with
   `[`/`]`, `t` again), and a speed sweep on one of them.
3. The footer must show the newest sweep in full (`latency 15/133 · light 2 · full 4`) and the older
   ones as `⏱ 15/133 (2+4)` / `⇅…`.
4. Narrow the terminal (or resize it below ~120 columns): fewer entries fit, and the right edge says
   `N tests hidden`; widen it and the count shrinks or disappears.
5. Restore a snapshot (`shift+f`) while a sweep runs: the restore reads `snapshot n/m · phase`, and
   the newest sweep is still the only full test description.

## Not done and limitations

none

## Notes for the next iteration

- The strip is a pure render over `OperationSnapshot`s, and `ratatui`'s `TestBackend` is the same
  render path the terminal uses, so the rendered-buffer tests at 80, 100, 200 and 400 columns are
  direct evidence rather than a proxy. A live session with several sweeps (steps 2–4 above) is the
  recommended confirmation.
- The label's wording branch (`N tests hidden` vs `N hidden`) is the only place that knows which
  operation kinds are "tests"; a new counter kind must be added to `is_counter_tester` **and** to
  the `all_tests` check in `hidden_label`, or the compact form will not be used for it.
- `footer_strip` is pure and returns its spans, so a later change to the strip's shape (an entry
  per sweep with a progress bar, say) can keep the same tests.
- Iteration 96's report remains `PARTIAL` on its two live checks; nothing here depends on them.
