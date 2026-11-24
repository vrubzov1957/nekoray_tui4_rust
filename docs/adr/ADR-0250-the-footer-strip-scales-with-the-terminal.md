# ADR-0250: the footer test strip is one compact shape, scaled to the terminal

**Status:** accepted (revision 2, same iteration)
**Date:** 2026-11-24
**Iteration:** 97
**Extends:** `ADR-0245` decision 4 (the strip prints only what an operation measured) — the *form* of
that printing for several sweeps at once.

## Context

The footer's active-operation strip showed **two** operations, each with its full description:

```
 latency 15/133 · light 2 · full 4   speed 7/133 · light 3 · full 1
```

The `take(2)` was not a design decision anybody wrote down — it was a first cut from when one sweep
at a time was the normal case. A sweep is an operation **per group** (`LatencyTest`/`SpeedTest` with
a `group:` scope), so pressing the tester on three or four groups starts three or four operations,
and the strip silently dropped everything after the second. The maintainer ran into it directly:
"детали 2х тестов видим, но и может быть больше идти" — and the rest was invisible, with no sign
that anything had been left out.

The words are also expensive. Every sweep printed `latency`/`speed`, `light` and `full` again, and
those words are the same for all of them; the numbers are what changes. Two follow-ups from the
maintainer shaped the result: the terminal renders `⏱`/`⇅` two cells wide, so the first digit sat
under the glyph; and the first bundle's "one full description, the rest compact" split was not what
was asked for — one shape for every tester, the leftmost included.

## Decision

**1. Every tester prints the same compact entry.**

```
⏱ 15/133 (2+4)
```

There is no full-description entry any more: the leftmost tester is the newest and prints exactly
what the older ones print. The legacy form (`latency 15/133 · light 2 · full 4`) is gone.

**2. What an entry means — the glyph and the colours.**

```
⏱ 15/133 (2+4)
│ │       │ │
│ │       │ └─ full: `TestProgressSummary::available`, **green** — nodes that also passed the
│ │       │    strict probe (a real request through the node)
│ │       └─── light: `TestProgressSummary::reachable`, **blue** — nodes that answered the
│ │            relaxed probe
│ └─────────── probes finished / probes in the sweep
└───────────── the tester: `⏱` latency, `⇅` speed (`modal::test_icon`, shared with the group row)
```

The colours are not decoration: `light` and `full` are the two verdicts a sweep records, so a reader
sees how many nodes are merely reachable (blue) and how many actually carry traffic (green) without
opening anything. The same legend is written in `footer_strip`'s doc comment in
`crates/neko-tui/src/render.rs`, next to the code that builds the entry.

**3. The entries are separated by two spaces.**

No bar. The earlier `|` marked the step from the full description to the compact block, and that step
no longer exists; two spaces keep the line readable and do not turn it into a table.

**4. The number of entries is the terminal's, not a constant.**

The test entries take at most **three quarters** of the footer's width (`width * 3 / 4`). A wide
terminal shows more of what is running; a narrow one shows fewer. There is no "five tests" rule — a
fixed count would show five on a 240-column footer where eight fit, and would still overflow an
80-column one.

**5. What does not fit is counted at the right edge.**

```
 TESTING   ⏱ 11/133 (2+4)  ⏱ 10/133 (2+4)  …  ⏱ 3/133 (2+4)      3 tests hidden
```

The label is `N tests hidden` when the hidden set is only testers, and `N hidden` when a
message-bearing operation was dropped too — a hidden snapshot restore is not a test, and the strip
does not invent facts (`ADR-0245`). The count is what is **really** not drawn: the three-quarter
budget and the room the label itself needs both contribute, and the label is right-aligned in the
quarter the items do not use. A hidden entry is dropped from the **oldest** end, because the newest
sweep is the one the user just started.

**6. A message-bearing operation keeps its own form.**

A zapret sweep and a snapshot restore report through `message`, not `test_progress` (`ADR-0245`), so
they are not testers: they print their phase as before (`snapshot 3/6 · applied`), never receive a
`light`/`full` pair, and do not take a tester's place in the layout. They can be dropped for width
like anything else, and then the label says `N hidden`.

**7. Each block of the strip names itself with an inverted chip.**

```
 TESTING   ⏱ 15/133 (2+4)  ⏱ 9/133 (2+2)  ⇅ 7/133 (3+1)             3 tests hidden
 RESTORING   snapshot 3/6 · applied
 TESTING   ⏱ 15/133 (2+4)   RESTORING   snapshot 3/6 · applied
```

A chip opens its block in the footer's inverted-chip form — solid `theme::MUTED` grey with
`theme::BASE` text, the same *shape* as `CHAIN ACTIVE (2)` on the right:

- **`TESTING`** before the first sweep's compact entry;
- **`RESTORING`** before the restore's phase, so a transaction is never read as a sweep.

The chips are grey, not accented: the word already says which block this is, the colours in the strip
belong to the **counters** (blue light, green full), and a third accent would compete with the numbers
the chip introduces. Grey also keeps a category from reading as a mode — the chain label is blue
because a mode is what it names.

`TESTING` rather than `TEST`, `TESTS` or `TESTERS`: the strip only ever shows **running** operations,
and the word says that without the counters having to explain themselves. A zapret sweep gets no chip:
it reports a strategy verdict through its own message and is neither a tester nor a restore, and a
label the operation did not earn is the invented fact `ADR-0245` removed.

## Revision

**Revision 2, same iteration (2026-11-24).** The first bundle shipped the "one full description,
rest of them compact" rule with a `|` before the compact block. Running it, the maintainer asked for
one shape for **every** tester, including the leftmost, and for the icon/colour meanings to be
written down. The words and the bar were removed, the legend above was added to the code and to this
record. `TestProgressSummary` did not change: the entry still prints what the sweep measured.

**Revision 3, same iteration (2026-11-24).** The maintainer then asked the line to say at its left
that these are tests — "или как-то так, может даже инвертированный вид-бейдж". Decision 7 is the
answer: a `TESTING` chip. It costs nine columns and is drawn only when a tester is in the strip, so a
restore still reads as a restore.

**Revision 4, same iteration (2026-11-24).** The same badge was then asked for the restore phase shown
by the strip ("перед snapshot 3/6 во время восстановления — бейдж RESTORING"). Decision 7 became
one chip **per block**: `TESTING` and `RESTORING`, each before the first entry of its kind, each
counted inside the three-quarter budget.

**Revision 5, same iteration (2026-11-24).** The maintainer then asked for both chips to be grey
("чтобы и restoring и testing эти бейджи имели серый фон а не желтый"). They use `theme::MUTED`, the
same neutral block for both; the accent colours stay with the counters, where they carry a meaning.

## Alternatives

- **Keep the newest tester in words.** The first draft. It costs ~20 columns on the entry the user
  starts most often and makes the newest sweep look like a different kind of fact from the rest.
- **A bar between the word form and the compact block.** It was meaningful only while two forms
  existed; with one shape it would separate nothing.
- **Shorten the words (`L 2 F 4`) instead of colours.** Still wider than `(2+4)`, and the colours
  already carry the meaning on every entry.
- **Hide without a count.** That is what the `take(2)` did, and it is the defect: a footer that shows
  two of six without saying so reads as "two are running".
- **Name the strip with the plain word `TEST` or a colon (`Testing:`).** A colon is a sentence
  fragment floating at the left edge, and `TEST` reads as a button next to the footer's real key
  hints. The inverted chip is the footer's existing way of naming a state, and `TESTING` says
  "running" in one word.
- **Make the count one more item in the line.** It would move with the entries instead of sitting
  where the footer's other status facts sit, and it would be dropped by the same budget that hides
  the tests — the count is the one thing that must survive.
- **A fixed five, as the first draft of this iteration did.** The maintainer corrected it in the
  same iteration: the width is the real constraint. Five is too many on 80 columns and too few on
  240.
- **Count only testers as hidden, and never drop a restore.** Then a restore and five sweeps can
  exceed the width with no way to say so; the label's wording is the cheaper honesty.

## Consequences

- Easier: the footer says how many sweeps are running and how far each has got, in one shape, on any
  terminal width, without a key press, and says at a glance that the numbers are tests.
- Easier: the glyph comes from `modal::test_icon`, the counters are the sweep's own
  `TestProgressSummary` fields, and both are written down in the code that draws them.
- Harder: the layout has two budgets (entries at three quarters, the label in what remains) and a
  loop that drops the oldest entry until the label fits; `footer_strip` is where that lives, and it
  returns a value so it can be tested without a terminal.
- Must be maintained: if a new operation kind joins the strip and reports a counter, it belongs in
  `is_counter_tester` and in the legend; otherwise it prints its message and keeps its own form.
- Verified by:
  `render::chain_footer_render_tests::every_tester_prints_the_compact_form_in_the_same_shape`,
  `the_compact_entries_are_separated_by_two_spaces`,
  `the_compact_counts_keep_their_meaning_colours`,
  `the_strip_spends_three_quarters_on_tests_and_counts_the_rest`,
  `the_hidden_count_sits_at_the_right_edge`,
  `the_strip_names_itself_testing_when_a_sweep_is_in_it`,
  `a_running_restore_gets_its_own_restoring_chip`,
  `each_block_gets_its_chip_and_a_zapret_sweep_gets_none`,
  `a_hidden_operation_that_is_not_a_tester_is_not_called_a_test`,
  `a_restore_strip_prints_its_phase_and_no_zeroed_measurement`, and
  `a_sweep_prints_the_compact_counters`.
- Not verified live in this iteration: a real session with four or five sweeps at two terminal
  widths. The layout is unit-tested at 80, 100, 200 and 400 columns; the manual step is in the
  report.
