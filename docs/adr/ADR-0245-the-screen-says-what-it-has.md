# ADR-0245 — The screen says what it has: a group row's two facts, a cut cell, and a strip that invents no number

**Status:** Accepted (iteration 93).
**Date:** 2026-11-23
**Related:** `ADR-0217` (the group list), `ADR-0243` (operations and the footer strip),
`crates/neko-tui/src/table.rs::{fit_cell,table_columns}`,
`crates/neko-tui/src/modal/mod.rs::{group_manager_rows,AddServers}`,
`crates/neko-tui/src/render.rs`, `crates/neko-store/migrations/0032_group_row_facts.sql`.

---

## Context

Five of the maintainer's reports against the 0.1.88 bundle are one complaint in different places:
the screen shows a number or a value it did not measure.

1. A clipped table cell simply stops at the edge. `birchbark.gerqix.online:` reads as a host whose
   name ends in a colon, not as a value that was cut.
2. The virtual `Zapret` row printed its strategy count in `muted`, while every real group prints
   `srv` in yellow. It is the same kind of count and should look like it.
3. A subscription group showed the **surviving** server count but not the count its last refresh
   produced. A reader pruning dead rows by hand cannot tell a subscription that lost 12 of 12 from
   one that lost 12 of 700.
4. A group that was tested and never opened since looks exactly like one whose result has been read.
   The fact exists in the database (`last_test_at`) but the missing half — `last_opened_at` — was
   neither stored nor shown.
5. The `a` modal drew an empty box in an ordinary group. The input and its import path work; the
   body said nothing, which reads as a broken modal.
6. A snapshot restore shares the footer strip with the testers and printed `light 0 · full 0`: a
   measurement the restore never made.

## Decision

**1. A group row carries two new facts, both nullable.** Migration `0032` adds
`subscriptions.valid_count` and `groups.last_opened_at`.

- `valid_count` is written by every subscription refresh and is the number of servers the import
  kept after deduplication and rejection — the denominator the surviving count is compared to. It is
  deliberately not `COUNT(servers)`, and `NULL` means "not refreshed since the column existed", not
  zero.
- `last_opened_at` is written by `set_current_group`, at most once per 30 seconds for the same group,
  so `[`/`]` is not one database write per keystroke.

`GroupSummary` gains `subscription_valid: Option<u32>` and `last_opened_at_ms: Option<i64>` with
serde defaults, so an older database reads "unknown" rather than a fabricated zero.

**2. The row prints them the way it prints the facts it already had.** `Subscription (325)` prints
the kind muted and the count yellow, the same yellow as `srv`, and the virtual `Zapret` row's
strategy count uses that yellow too. A yellow `•` follows the measured-at date when the last test is
newer than the last open (or when the group was never opened), i.e. "tested, and you have not read
the result yet".

**3. A cell that is cut says so.** `fit_cell(text, width)` truncates by **display width** and puts
`…` in the last visible cell. `table_columns` computes each column's width with the same
`Layout::horizontal(...).flex(Flex::Start).spacing(1)` the widget uses, on the block's inner width,
so the two cannot disagree about where the edge is. A value that fits is returned untouched.

**4. The footer strip prints only what the operation measured.** The `light`/`full` pair appears only
when the operation carries `test_progress`; every other kind prints its own `message`. A zapret
sweep already reported through its message, and a restore now reads `snapshot 3/6 · applied`. A
future operation kind cannot inherit a zeroed counter by accident. *(Extended by `ADR-0250`,
iteration 97: every sweep prints one compact entry — `⏱ 15/133 (2+4)`, with the light count blue and
the full count green — and the strip is bounded by three quarters of the terminal's width rather than
by two entries. The wording of the pair and the legend are recorded there.)*

**5. The `a` modal explains itself while it is empty.** With an empty input the body lists the
accepted link schemes, the "one node or a list" rule and the keys; with any input it draws the input
itself. This is a hint over the existing `request_import` path, not a second mechanism.

## Consequences

- A reader can judge a subscription against its own refresh yield without opening it, and can see
  which groups carry an unread measurement.
- `set_current_group` now writes at most once per 30 seconds per group, so opening groups stays a
  read in the common case.
- Every table in the TUI that calls `fit_cell` ends a cut value with `…`; the strategy name uses the
  same helper. Columns not yet converted keep the old clipping behaviour until they are.
- The strip no longer shows a counter for an operation that has none. The change is in the render,
  not in the data: an operation that does carry `test_progress` still prints it.
- Two existing migration rewinds (`layer.rs`'s additivity tests and the 0026 data-step test) now drop
  the new columns and name `subscriptions` among the tables a later step alters. That upkeep is the
  price of the "nothing else moved" property and is recorded in the iteration's report.

## Alternatives considered

- **Compute `valid_count` as `COUNT(servers)`.** That is the number already printed, and it answers a
  different question. The stored value is the refresh's yield, including the rows the importer
  dropped.
- **Write `last_opened_at` on every switch.** Correct and noisy: flipping groups would rewrite the
  row on every key. The dot only needs "read after the test", and a 30-second debounce preserves that.
- **Cut by `chars().take(width)`.** It cuts a CJK name at the wrong display column and makes the
  table disagree with the widget's own layout.
- **Add a `last_test_progress` column for the footer.** No: the pair is already on the operation.
  The bug was the renderer printing a pair that was absent.
