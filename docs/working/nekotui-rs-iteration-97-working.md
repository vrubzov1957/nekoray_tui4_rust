# Working document: iteration 97 — the test strip says how many, and at what size

> Document status: implementation complete and verified offline (iteration 97)
> Started: 2026-11-24 · Last updated: 2026-11-24
> This is the iteration's memory. After context compaction, re-read it in full and compare it with
> `git status`. It describes the working tree, not intentions.

## 1. Task

The maintainer's message, in their words: the footer shows the details of two tests, but more can be
running; one entry must keep the full description (`latency 15/133 light 2 full 4`), every following
one must be compact — `⏱ 15/133 (2+4)` for latency, `⇅ 15/133 (2+4)` for speed, the `light` count blue
and the `full` count green. The number of entries is **not** a fixed five: the test items take at
most **three quarters** of the footer's width, and everything that does not fit is hidden and counted
at the right edge (`2 tests hidden` when two are left out). *(Corrected by the maintainer in the same
iteration: the first draft used a cap of five, the width budget replaced it.)*

| # | Task item | Acceptance criterion (verifiable) | State | Evidence |
|---|---|---|---|---|
| 0 | Commit iteration 96 before starting | `git log -1` is the iteration 96 commit; the tree is clean | done | `6d2caf9 feat: iteration 96 — a chain that cannot leak, and a boot that keeps trying` |
| 1 | At most one test keeps the full description | Exactly the first (newest) tester prints `latency 15/133 · light 2 · full 4`; every later one prints `⏱ 15/133 (2+4)` / `⇅ 15/133 (2+4)`, and one `|` marks the step down between the full description and the compact block (the compact entries keep two spaces) | done | `render::chain_footer_render_tests::only_the_newest_tester_keeps_the_words_and_the_older_ones_are_compact`, `the_full_description_is_separated_from_the_compact_block_by_one_bar` |
| 2 | The compact pair keeps its colours | The `light` number is `theme::BLUE`, the `full` number `theme::GREEN`, in the compact form as in the full one | done | `the_compact_counts_keep_the_colours_of_the_full_pair` |
| 3 | The tests take at most three quarters of the footer | Items are laid out until the next one would pass `width * 3 / 4`; a wide terminal shows more tests than a narrow one, a narrow one fewer | done | `the_strip_spends_three_quarters_on_tests_and_counts_the_rest` (12 sweeps at 200 and 400 columns) |
| 4 | Hidden tests are counted at the right edge | Whatever did not fit — by the three-quarter budget or by the room the count itself needs — is counted at the right edge (`2 tests hidden`); the count is the real number, never a guess | done | `the_hidden_count_sits_at_the_right_edge` (the count is drawn in the last quarter) |
| 5 | The strip stays honest about what it drops | A message-bearing operation (zapret sweep, snapshot restore) keeps its own form; the label says `hidden` rather than `tests hidden` when a non-test was dropped | done | `a_hidden_operation_that_is_not_a_tester_is_not_called_a_test`, `a_restore_strip_prints_its_phase_and_no_zeroed_measurement` |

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
- Decision: the **full** entry is the newest tester (the list is already newest-first); "subsequent"
  means older, so the reading order is "now, then the rest" (ADR-0250).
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
| 2026-11-24 | `cargo test -p neko-tui` | passed | 474 tests (468 + 6 new strip tests) |
| 2026-11-24 | `cargo test -p neko-tui chain_footer_render_tests` | passed | 14 tests |
| 2026-11-24 | `cargo fmt --all -- --check` | passed | — |
| 2026-11-24 | `cargo clippy -p neko-tui --all-targets` | no new findings | the base's warnings remain |
| 2026-11-24 | `cargo test --workspace --no-fail-fast` | passed except the four known `zapret::lan_relay` failures | — |
| 2026-11-24 | `python3 scripts/verify-static.py` | passed | 308 passed, 0 failed, 1 warned (pre-existing) |
| 2026-11-24 | `python3 .../check_report.py docs/iteration_reports/nekotui-rs-iteration-97-report.md` | passed | status SUCCESS, no contradictions |
| 2026-11-24 | `just package-macos` | passed | `dist/darwin-arm64/nekotui` and `nekotuid`, version `0.1.97`, no source newer than the binaries |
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
