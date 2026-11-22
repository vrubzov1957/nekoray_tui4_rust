# ADR-0221 — A group row carries its last tester, and a running tester is not stored

**Status:** Accepted (iteration 83; decision 6 added in iteration 87).
**Date:** 2026-11-22
**Related:** `ADR-0049` (the group list is a sorted view), `ADR-0198` (`DB-perf`),
`crates/neko-tui/src/modal/mod.rs::group_manager_rows`.

---

## Context

The group manager lists one row per group with name, kind, server count and revision. A user could
not tell which groups had a latency or speed sweep running, nor when the group was last measured. The
temptation is a `MAX(servers.last_test_at)` per row, which puts a scan of every server behind every
refresh — unacceptable for the 50 000-server catalogue the product advertises.

## Decision

1. **The last measurement is an aggregate on `groups`.** Migration `0030` adds
   `last_test_at`/`last_test_kind`. The write that records a server measurement also updates its
   group in the same transaction, and only for a terminal status: the `Running` status a sweep writes
   on the way in is not a measurement. A group list read is therefore still one row per group.
2. **A running tester is read from operations and never persisted.** The group row asks the existing
   in-memory operation list for `LatencyTest`/`SpeedTest` with scope `group:<id>` or `all-groups`;
   the mark disappears with the operation, on the same event that updates the list.
3. **The row always carries the type icon, then the state.** `⏱` (latency) or `⇅` (speed) is drawn
   on every row. While an operation holds the group it is followed by yellow `testing...`; otherwise
   by the local wall-clock time of the last measurement (`YYYY-MM-DD HH:MM`), or `never` when there
   is none. The clock is the neutral default for a pre-migration time whose kind the old schema did
   not record, so the icon never claims a speed run that was not recorded.
4. **The row's colours are information.** Only the name is white; the position, kind, `srv`, `rev`
   and tester state are muted; the server **count** itself is yellow. The cursor is a full-width
   `SELECTION` background (the WARP panel's idiom) rather than a `>` glyph, and a selected row is
   padded to a whole number of viewport lines so a wrapped name stays inside the highlight.
5. **The backfill is the time only.** `0030` copies `MAX(last_test_at)` from servers and leaves the
   kind `NULL`; inventing a type would be a claim the database cannot support.
6. **A running tester shows the operation's own progress (iteration 87).** The mark is
   `⏱ testing... (42/324)`, where the pair is the same `completed`/`total` an
   `OperationSnapshot` carries and the footer already prints (`latency 42/324`). No
   extra event, query or persisted column is added: the row reads the operation list it already
   walks. The pair is omitted when `total` is `None`, so a sweep that does not know its size keeps
   the plain `testing...`. A group row therefore says how far a long sweep has got instead of only
   that one is running.

## Consequences

- Two extra columns and one small `UPDATE` per completed measurement; no join, no scan, no new
  network call and no event was added.
- `GroupSummary` grows two serde-default fields, so an older client still decodes a newer snapshot.
- The virtual `Zapret` row is a view over a different table and shows no tester mark.
