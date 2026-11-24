# Working document: iteration 97 — the test strip says how many, and at what size

> Document status: implementation complete and verified offline (iteration 97)
> Started: 2026-11-24 · Last updated: 2026-11-24
> This is the iteration's memory. After context compaction, re-read it in full and compare it with
> `git status`. It describes the working tree, not intentions.

## 1. Task

The maintainer's message, in their words: the footer shows the details of two tests, but more can be
running; the entries must use the compact form — `⏱ 15/133 (2+4)` for latency, `⇅ 15/133 (2+4)` for
speed, the `light` count blue and the `full` count green. The number of entries is **not** a fixed
five: the test items take at most **three quarters** of the footer's width, and everything that does
not fit is hidden and counted at the right edge (`2 tests hidden` when two are left out). *(Two
corrections from the maintainer in the same iteration: the first draft used a cap of five, the width
budget replaced it; the second draft kept the newest tester in words and put a `|` before the compact
block, and the maintainer asked for one shape for every tester, the leftmost included, plus the
icon/colour legend in code and docs; finally the strip was asked to name itself — a `TESTING` chip at
its left, "может даже инвертированный вид-бейдж", which is decision 7 of ADR-0250.)*

| # | Task item | Acceptance criterion (verifiable) | State | Evidence |
|---|---|---|---|---|
| 0 | Commit iteration 96 before starting | `git log -1` is the iteration 96 commit; the tree is clean | done | `6d2caf9 feat: iteration 96 — a chain that cannot leak, and a boot that keeps trying` |
| 1 | Every test prints the compact description, the leftmost included | Each tester prints `⏱ 15/133 (2+4)` / `⇅ 7/133 (3+1)`: glyph, `finished/total`, then the coloured pair; no `latency`/`light`/`full` words remain anywhere in the strip, and entries keep two spaces between them | done | `render::chain_footer_render_tests::every_tester_prints_the_compact_form_in_the_same_shape`, `the_compact_entries_are_separated_by_two_spaces` |
| 2 | The compact pair keeps its colours | The `light` number is `theme::BLUE`, the `full` number `theme::GREEN`, in the compact form as in the full one | done | `the_compact_counts_keep_the_colours_of_the_full_pair` |
| 3 | The tests take at most three quarters of the footer | Items are laid out until the next one would pass `width * 3 / 4`; a wide terminal shows more tests than a narrow one, a narrow one fewer | done | `the_strip_spends_three_quarters_on_tests_and_counts_the_rest` (12 sweeps at 200 and 400 columns) |
| 4 | Hidden tests are counted at the right edge | Whatever did not fit — by the three-quarter budget or by the room the count itself needs — is counted at the right edge (`2 tests hidden`); the count is the real number, never a guess | done | `the_hidden_count_sits_at_the_right_edge` (the count is drawn in the last quarter) |
| 5 | The strip stays honest about what it drops | A message-bearing operation (zapret sweep, snapshot restore) keeps its own form; the label says `hidden` rather than `tests hidden` when a non-test was dropped | done | `a_hidden_operation_that_is_not_a_tester_is_not_called_a_test`, `a_restore_strip_prints_its_phase_and_no_zeroed_measurement` |
| 7 | Each block of the strip names itself with an inverted chip | A solid grey `TESTING` chip opens the sweep block and the same grey `RESTORING` chip opens the snapshot phase; a zapret sweep gets none; each chip is drawn before the first entry of its kind and counted inside the 3/4 budget | done | `the_strip_names_itself_testing_when_a_sweep_is_in_it`, `a_running_restore_gets_its_own_restoring_chip`, `each_block_gets_its_chip_and_a_zapret_sweep_gets_none`, `a_restore_strip_prints_its_phase_and_no_zeroed_measurement` |
| 6 | The icon and the colours are written down where they are drawn | `footer_strip`'s doc comment and `ADR-0250` state that `⏱` is latency, `⇅` speed, `finished/total` is the sweep's progress, **blue** is *light* (`TestProgressSummary::reachable`) and **green** is *full* (`available`) — the two verdicts the sweep records | done | `crates/neko-tui/src/render.rs` (`footer_strip`, `compact_item`), `ADR-0250` decision 2 |

States: `not started` · `in progress` · `partial (remaining: …)` · `done` · `unclear (question: …)` · `not done (reason: …)`

## 2. Initial repository state

- Branch and commit at start: `main` at `6d2caf9` (iteration 96, committed in this session at the
  maintainer's request); tree clean.
- Iteration 96's report is `PARTIAL`: the two live checks (a real `VLESS-lx` third level, a real
  offline boot) still need the maintainer's network. Nothing about iteration 97 depends on them.
- The footer strip is `render_footer` in `crates/neko-tui/src/render.rs`: it filters the running
  `LatencyTest`/`SpeedTest`/`ZapretTest`/`LayerRestore` operations, newest first, and `.take(2)`.

## 3. Code map

| File / module | Responsibility | What to change | What to verify |
|---|---|---|---|
| `crates/neko-tui/src/render.rs` | `render_footer` builds the active-test strip inline | Extract a pure `footer_strip(operations, budget)` → items + hidden label; first tester full, later ones compact, five-test cap, right-aligned count | rendered-buffer tests in `chain_footer_render_tests` |
| `crates/neko-tui/src/modal/mod.rs` | `test_icon` is the one place the two tester glyphs are written | Make it `pub(crate)` and let the footer use it, so the glyphs cannot drift | `modal` tests unchanged; the compact form shows the same glyphs as a group row |
| `crates/neko-domain/src/operation.rs` | `OperationSnapshot.completed/total/test_progress` | No change — the compact form reads the same fields the full one does | — |
| `CHANGELOG.md`, `Cargo.toml`, `Cargo.lock` | iteration records | 97 entry, `0.1.97` | static checks |
| `docs/adr/ADR-0250-…` | the strip's rule | new record, amends `ADR-0245` decision 4 | `check_report.py` for the report |

## 4. Hypotheses and checks

| # | Hypothesis about the cause | How to check | Result | Conclusion |
|---|---|---|---|---|
| H1 | "details of 2 tests" is the footer's `.take(2)` | read `render_footer` | confirmed: `.take(2)` on the filtered list | the cap, not the data, hides the rest |
| H2 | More than two tests can be running at once | `status.operations` holds every operation (capped at 64) and each group's sweep is its own `LatencyTest`/`SpeedTest` operation | confirmed: `app.rs` keeps 64, per-group sweeps are separate operations | 3–7 concurrent sweeps are a real state |
| H3 | `test_progress` carries what the compact form needs | `TestProgressSummary { reachable, available, … }`, published by both sweeps | confirmed | `(reachable+available)` is the pair; `completed/total` is the progress |
| H4 | Non-test operations share the strip | the filter accepts `ZapretTest`/`LayerRestore`, which never fill `test_progress` | confirmed (`ADR-0245`) | they keep their message form; the count must not call them tests |

## 5. Work plan

- [x] Step 0 — commit iteration 96
- [x] Step 1 — extract the strip into a pure function (`footer_strip`) and add the full/compact
  rules, the three-quarter width budget and the right-aligned hidden count
- [x] Step 2 — share the tester glyphs with `modal::test_icon` (now `pub(crate)`)
- [x] Step 3 — rendered-buffer tests: full-then-compact, colours, three-quarter budget, right-edge
  count, the label's wording for a non-test
- [x] Step 4 — ADR-0250, CHANGELOG, version `0.1.97`
- [x] Step 5 — checks run (see §8), report written (`SUCCESS`, `check_report.py` OK), package built:
  `dist/darwin-arm64` at version `0.1.97`, binaries newer than every source

## 6. Decisions, risks, must-not-break

- The record is `docs/adr/ADR-0250-the-footer-strip-scales-with-the-terminal.md`; it extends
  `ADR-0245` decision 4, which is annotated in place.
- Decision: **one shape for every tester**, the leftmost (newest) included; the words are gone and
  the entries are separated by two spaces. The earlier "one full description + compact rest" and its
  `|` bar were dropped at the maintainer's request in the same iteration (ADR-0250, revision 2).
- Decision: the entry's legend lives next to the code that draws it and in the ADR: `⏱` latency,
  `⇅` speed, `finished/total` progress, **blue** *light* (`reachable`), **green** *full*
  (`available`).
- Decision: the tests' width budget is **three quarters of the footer** (`width * 3 / 4`), not a
  number of entries: the strip scales with the terminal, and a wide footer shows more of what is
  running. The remaining quarter belongs to the hidden count, which is right-aligned (ADR-0250).
- Decision: a zapret sweep or a restore is not one of "such tests" and is always offered; it can
  still be dropped for width, and then the label says `N hidden` instead of `N tests hidden`
  (ADR-0250).
- Decision: the hidden count is what is really not shown — the three-quarter budget and the room the
  count itself needs both contribute, so the number never lies on a narrow terminal.
- Risk: the right-aligned label consumes width the strip used to spend on items; items are laid out
  against three quarters of the footer, and the loop drops the **oldest** item until the label fits.
- Must not break: the restore's phase (`snapshot 3/6 · applied`) and the zapret sweep's message keep
  their form and are never rendered as counts (`ADR-0245`).
- Must not break: a strip with one test looks the same as it did before this iteration.

## 7. Open questions

- Question: should the hidden label be translated ("скрыто")? → resolved: the interface is English
  everywhere and the maintainer's own example says `2 tests hidden`, so it stays English.

## 8. Verification log

| Date and time | Command | Result | Notes |
|---|---|---|---|
| 2026-11-24 | `git log -1 --oneline` after the iteration 96 commit | passed | `6d2caf9` |
| 2026-11-24 | `cargo test -p neko-tui` | passed | 477 tests (468 + 9 new strip tests), re-run after the one-shape, `TESTING` and `RESTORING` changes |
| 2026-11-24 | `cargo test -p neko-tui chain_footer_render_tests` | passed | 14 tests |
| 2026-11-24 | `cargo fmt --all -- --check` | passed | — |
| 2026-11-24 | `cargo clippy -p neko-tui --all-targets` | no new findings | the base's warnings remain |
| 2026-11-24 | `cargo test --workspace --no-fail-fast` | passed except the four known `zapret::lan_relay` failures | — |
| 2026-11-24 | `python3 scripts/verify-static.py` | passed | 308 passed, 0 failed, 1 warned (pre-existing) |
| 2026-11-24 | `python3 .../check_report.py docs/iteration_reports/nekotui-rs-iteration-97-report.md` | passed | status SUCCESS, no contradictions |
| 2026-11-24 | `just package-macos` | passed | `dist/darwin-arm64/nekotui` and `nekotuid`, version `0.1.97`, no source newer than the binaries |
| 2026-11-24 | `just package-macos` after the one-shape change | passed | `dist/darwin-arm64` rebuilt at 21:52, `0.1.97`; engines re-fetched by the packaging step |
| 2026-11-24 | `cargo test -p neko-tui chain_footer_render_tests` after the space fix | passed | 14 tests; the compact forms are asserted as `⏱ 9/133 (2+2)` and `⇅ 7/133 (3+1)`, and the bar as `full 4 | ⏱ 9/133` |

## 9. Step log

- 2026-11-24 — iteration 96 committed at the maintainer's request (`6d2caf9`).
- 2026-11-24 — read the strip: `.take(2)`, inline in `render_footer`; the operations hold
  `completed/total` and `test_progress`. Working document written.
- 2026-11-24 — maintainer's correction: no five-entry cap, the width budget is three quarters of the
  footer. Document updated before the code.
- 2026-11-24 — `footer_strip` extracted and the three rules implemented; `test_icon` shared;
  five tests added. An eyeball of the rendered line at 200/120/80 columns confirms the label is at
  the right edge and the items stop inside three quarters.
- 2026-11-24 — ADR-0250 written, ADR-0245 annotated, CHANGELOG and version `0.1.97`. Next: full
  checks, report, package.
- 2026-11-24 — checks green, report `SUCCESS`, package built (`0.1.97`).
- 2026-11-24 — maintainer's fix after running the bundle: the glyph sat on the first digit, because
  terminals draw `⏱`/`⇅` two cells wide while their measured width is one. A space now separates the
  glyph from the counters (`⏱ 15/133 (2+4)`); the tests and all four documents use the new form,
  and the bundle is rebuilt (`dist/darwin-arm64`, `0.1.97`, no source newer than the binaries).
- 2026-11-24 — maintainer's second fix: the full description and the compact block are separated by
  one `|`; the compact entries keep their two spaces. `footer_strip` now lays each item with its own
  separator (`LaidStripItem.lead`), and a test pins both the bar and the absence of one on a single
  tester. 474 TUI tests; the bundle is rebuilt (`dist/darwin-arm64`, `0.1.97`, no source newer than
  the binaries).
- 2026-11-24 — maintainer's third request: one shape for **all** testers, the leftmost too, and the
  icon/colour meanings written down in code and docs. The full-description form and the `|` bar were
  removed; `message_item` is now only for zapret/snapshot; the legend is in `footer_strip`'s doc
  comment and in ADR-0250 (revision 2). 474 TUI tests (same count: the full/compact and bar tests
  became the one-shape and two-space tests).
- 2026-11-24 — bundle rebuilt (`dist/darwin-arm64`, `0.1.97`, 21:52, no source newer than the
  binaries). The build recompiled the workspace and re-fetched the three engines; nothing was
  changed by hand to cause it.
- 2026-11-24 — maintainer's fourth request: name the strip at its left ("Testing: / Test: / TEST",
  possibly an inverted badge). Chose the footer's inverted-chip form with `TESTING`; the chip is
  drawn only when a tester is in the strip, and its width is inside the three-quarter budget. (The
  colour became grey in the next step, at the maintainer's request.) ADR-0250 decision 7 / revision 3. 475 TUI tests; the bundle is rebuilt
  (`dist/darwin-arm64`, `0.1.97`, 22:08, no source newer than the binaries).
- 2026-11-24 — maintainer's fifth request: the same badge for the restore phase — `RESTORING` before
  `snapshot 3/6`. Decision 7 became one chip per block, each before its first entry; a zapret sweep
  gets neither. Revision 4. 477 TUI tests (17 in the footer module).
- 2026-11-24 — maintainer's sixth request: both chips grey, not yellow. `StripBadge::style` now paints
  `theme::MUTED` with `theme::BASE` text for both; the accent colours stay on the counters. Revision 5.
  Bundle rebuilt (`dist/darwin-arm64`, `0.1.97`, 22:44, no source newer than the binaries).
