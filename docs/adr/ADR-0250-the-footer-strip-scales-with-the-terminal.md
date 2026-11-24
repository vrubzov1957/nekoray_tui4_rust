# ADR-0250: the footer strip scales with the terminal and counts what it hides

**Status:** accepted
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

The full form is also expensive. Every sweep prints the words `latency`/`speed`, `light` and `full`
again, and those words are the same for all of them; the numbers are what changes.

## Decision

**1. Exactly one tester keeps the full description.**

The newest sweep prints the form the strip already had:

```
 latency 15/133 · light 2 · full 4
```

Every older sweep prints a compact form, and the step down in detail is marked with one `|` — the
compact entries keep two spaces between them, because the bar separates two kinds of entry, not a
table's cells:

```
 latency 15/133 · light 2 · full 4 | ⏱ 9/133 (2+2)  ⇅ 7/133 (3+1)
```

The pair is `light+full` — the same two numbers, in the same colours: the `light` count
`theme::BLUE`, the `full` count `theme::GREEN`, the numbers bold as before. The glyph is the tester's
own mark, taken from `modal::test_icon` rather than copied, so the group row and the footer cannot
drift; it is painted `theme::YELLOW`, the colour the running tester mark already has.

**2. The number of entries is the terminal's, not a constant.**

The test items take at most **three quarters** of the footer's width (`width * 3 / 4`). A wide
terminal shows more of what is running; a narrow one shows fewer. There is no "five tests" rule — a
fixed count would show five on a 240-column footer where eight fit, and would still overflow an
80-column one.

**3. What does not fit is counted at the right edge.**

```
 latency 11/133 · light 2 · full 4 | ⏱ 10/133 (2+4)  …  ⏱ 3/133 (2+4)      3 tests hidden
```

The label is `N tests hidden` when the hidden set is only testers, and `N hidden` when a
message-bearing operation was dropped too — a hidden snapshot restore is not a test, and the strip
does not invent facts (`ADR-0245`). The count is what is **really** not drawn: the three-quarter
budget and the room the label itself needs both contribute, and the label is right-aligned in the
quarter the items do not use. A hidden item is dropped from the **oldest** end, because the newest
sweep is the one the user just started.

**4. A message-bearing operation keeps its own form and does not consume the full slot.**

A zapret sweep and a snapshot restore report through `message`, not `test_progress` (`ADR-0245`), so
they are not one of "such tests": they print their phase as before (`snapshot 3/6 · applied`), they
do not make the newest tester compact, and they are offered a place even when the test items are at
their budget. They can be dropped for width like anything else, and then the label says `N hidden`.

## Alternatives

- **A cap of five, as the first draft of this iteration did.** The maintainer corrected it in the
  same iteration: the width is the real constraint. Five is too many on 80 columns and too few on
  240.
- **Keep the words on every entry.** Three sweeps then spend ~100 columns repeating `latency`,
  `light` and `full`; the compact form spends ~14 per entry on the same information.
- **Hide without a count.** That is what the `take(2)` did, and it is the defect: a footer that shows
  two of six without saying so reads as "two are running".
- **Make the count one more item in the line.** It would move with the items instead of sitting where
  the footer's other status facts sit, and it would be dropped by the same budget that hides the
  tests — the count is the one thing that must survive.
- **Scroll or marquee the strip.** A footer is a status line, not a list; motion in it competes with
  the log above.
- **Count only testers as hidden, and never drop a restore.** Then a restore and five tests can
  exceed the width with no way to say so; the label's wording is the cheaper honesty.

## Consequences

- Easier: the footer says how many sweeps are running and how far each has got, on any terminal
  width, without a key press.
- Easier: the compact and the full form read the same `test_progress`, and the glyph comes from the
  same function the group row uses, so the two surfaces cannot disagree.
- Harder: the layout has two budgets (items at three quarters, the label in what remains) and a loop
  that drops the oldest item until the label fits; `footer_strip` is where that lives, and it returns
  a value so it can be tested without a terminal.
- Must be maintained: if a new operation kind joins the strip and reports a counter, it belongs in
  `is_counter_tester`; otherwise it prints its message and keeps its own form.
- Verified by: `render::chain_footer_render_tests::only_the_newest_tester_keeps_the_words_and_the_older_ones_are_compact`,
  `the_full_description_is_separated_from_the_compact_block_by_one_bar`,
  `the_compact_counts_keep_the_colours_of_the_full_pair`,
  `the_strip_spends_three_quarters_on_tests_and_counts_the_rest`,
  `the_hidden_count_sits_at_the_right_edge`, and
  `a_hidden_operation_that_is_not_a_tester_is_not_called_a_test`.
- Not verified live in this iteration: a real session with four or five sweeps at two terminal
  widths. The layout is unit-tested at 80, 100, 200 and 400 columns; the manual step is in the
  report.
