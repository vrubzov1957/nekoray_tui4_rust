# nekotui-rs — iteration 13 report

**Status: RECONSTRUCTED (TODO)**  
**Date:** 2026-09-28 (commit date; see `git show d3e6e04`)  
**Project id:** `nekotui-rs`  
**Commit:** `d3e6e04` — `feat(zapret, tui): arm the tier on `z`, and let the AUX keys start an exit`

> **TODO — reconstruct from commits and documents.** Same gap as iteration 12: the series stops at 11 and
> this iteration's report was never written. What follows is recovered from the commit,
> `CHANGELOG.md` (`## Unreleased — iteration 13`), ADR-0045 and ADR-0040; it is a skeleton, not the
> report.

## 1. What the iteration did

The virtual `Zapret` group stopped activating a strategy nobody named, `Enter` started refusing instead
of starting one, and the AUX keys were given something to start (ADR-0045, superseding ADR-0040
decision 2). Four reports from one session; the first is a **reversal**:

- **The remembered strategy is gone, and so is the first-row fallback.**
  `active_zapret_selector` is now "the cursor's row, else the row the engine reports as active, else
  `None`". ADR-0040's reasoning stopped holding when ADR-0044 changed what activating a strategy *is*:
  enabling one now starts a container exit, so a plane that picks a strategy on the user's behalf picks
  a **path** on their behalf. `None` is an answer rather than a failure, and the notice distinguishes an
  empty catalog from a catalog nobody has chosen from.
- **`Enter` on a strategy row refuses, with a modal naming the keys that work** — a zapret exit is
  AUX-only (ADR-0042 decision 1), and `Enter` means "make this the Primary", so keeping it as a working
  alias would have made the one key that must never promote a strategy the quickest way to start one.
  The modal is dismissed by `Enter` as well as `Esc`.
- **`+` and `shift+<n>` in the view start and stop a container exit**, meaning on a strategy row what
  they mean on a server row. The mapping is `neko_control::exit_slot_port`, and `exit_up` refuses a
  caller-supplied port outside the range.
- **The AUX keys were dead code inside the view** they were written for: `is_server_row_action`'s guard
  runs before the dispatch, so `+`/`shift+<n>` answered "that acts on a server row". They were removed
  from the list.
- **`z` now arms the tier rather than activating a strategy, and `z`-off stops every exit.**
  `ZapretEngineStatus::Armed` names the state (persisted; `0008` widens the `status` CHECK), and
  `zapret_enabled()` (wide) is separated from `zapret_active()` (narrow) so the virtual group does not
  vanish the instant it is armed. Arming verifies the container-router subsystem and refuses with
  `ZapretExitStatus::advice` when it cannot serve, and it starts no exit and names no strategy.
- **Repaired a migration that deleted a column, and the version counter that was never bumped.** `0008`
  rebuilt `zapret_engine_state` and silently dropped `last_strategy_id`; `CURRENT_SCHEMA_VERSION` was
  left at 7 when `0008` was added, so the pre-migration backup was skipped. `0008` is corrected, the
  version is now **9**, and `repairs/0009_zapret_last_strategy_restored.sql` adds the column back behind
  a `PRAGMA table_info` probe for databases that already ran the broken migration.
- **The `m` window's AUX list now carries the exits**, as `AUX 127.0.0.1:<port> → <strategy>`.

## 2. Decisions the iteration records

- **ADR-0045** — a strategy is never auto-activated, and the AUX keys start an exit (supersedes
  ADR-0040 decision 2). Its decision 3 (the dedicated pinned-port range) is superseded by ADR-0047 in
  iteration 14.

## 3. Verification recorded in the changelog

`cargo fmt --all -- --check` clean; `cargo check --workspace --all-targets --all-features --locked`
warning-free; `cargo test --workspace --locked --no-fail-fast` **650 passed / 0 failed / 1 ignored**;
`scripts/verify-static.py` 79 passed with its one pre-existing build-cache failure. The suite was **red**
when the work started (six `neko-store` tests, on the missing column and the un-bumped version), so the
650 is a repair rather than a recount.

## 4. TODO

- [ ] Reconstruct the full report from `git show d3e6e04`, `CHANGELOG.md` `## Unreleased — iteration 13`
      and ADR-0045.
- [ ] Confirm the 650/79 numbers above against a re-run at that commit rather than trusting the
      changelog's own line.
