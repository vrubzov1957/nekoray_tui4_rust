# ADR-0065: Opening the virtual `Zapret` group is a read, not a wait

Status: Accepted
Date: 2026-10-01

Relates to: **ADR-0037** (the raw tier's UI must not claim a state it is not in). That ADR established
that the engine snapshot and the catalog are re-read after a transition; this one says *when* those reads
may happen relative to the keystroke, which is the difference between a correct screen and a correct screen
that takes half a second to appear.

## Context

The user:

> A small detail — when we switch to the virtual zapret group, for some reason the interface switch is
> delayed by more than half a second, which looks suspicious and says something is not optimal, since
> switching between ordinary groups is under 100 ms. Check and fix.

`enter_zapret_view` called `refresh_zapret_state` **synchronously** before flipping `zapret_view`, and
`refresh_zapret_state` is two `rt.block_on(client.…)` calls — `zapret_catalog()` (a store query plus a
catalog read) and `zapret_engine()`. The keystroke waited for both round trips, which on a large corpus is
where the half second went.

The rule this violated was already written down two functions away: the container-router check is
requested *asynchronously* precisely because "opening the `Zapret` view must not wait for that". An
ordinary group switch is a single `set_current_group` call, which is why it is under 100 ms — that is the
budget this path has to meet.

## Decision — flip the view first, land the reads asynchronously

`enter_zapret_view` now calls `request_zapret_read` and flips `zapret_view` immediately. The read runs on
the Tokio runtime in a `PendingZapret`, polled from `run_blocking` in the same place `PendingImport`,
`PendingPlane` and `PendingRouter` are polled — the existing pattern, not a new one.

The two halves are folded into **one task** returning `ZapretReads { catalog, engine }`, so a finished read
writes the two surfaces together rather than at two different moments. Both halves are best-effort
(`Option`, not `Result`): the catalog is what supplies a strategy for the toggle, the engine snapshot
decides which way the toggle goes, and either arriving on its own is useful. A transient failure must not
stop the view from opening — that is the same reason `refresh_zapret_state` was best-effort.

The cursor is placed by a shared `place_zapret_cursor`, called both on entry (from whatever the TUI already
holds) and when a late catalog arrives. It is a no-op when a cursor already exists, which is what makes the
two call sites safe: a catalog that was already loaded places the cursor on the keystroke, and a catalog
that arrives afterwards places it then.

The startup read in `run_blocking` stays synchronous, deliberately: it happens once, before the first frame,
where there is no frame to delay. What this ADR forbids is a *keystroke* waiting for a read.

## Consequences

**Positive.** Opening the virtual group is now bounded by the same work an ordinary group switch is — the
view flips on the keypress, and the catalog and engine arrive a frame or two later.

**Positive.** No new mechanism: `PendingZapret` is the fourth occupant of a slot that already exists, and
the poll site is the one place results are applied.

**Neutral.** The first frame after the keypress is drawn from the TUI's previously-held catalog, which is
empty on a session that never read it. The view therefore opens empty for an instant and fills in, rather
than opening late with content. That is the intended trade: the keypress is acknowledged immediately.

## References

* `crates/neko-tui/src/app.rs` — `PendingZapret`, `ZapretReads`, `request_zapret_read`,
  `apply_pending_zapret`, `place_zapret_cursor`, `enter_zapret_view`, the poll in `run_blocking`.
* `scripts/verify-static.py` — the invariant that the view entry requests the read rather than awaiting it.
* ADR-0037 (the raw-tier UI re-reads after a transition).
