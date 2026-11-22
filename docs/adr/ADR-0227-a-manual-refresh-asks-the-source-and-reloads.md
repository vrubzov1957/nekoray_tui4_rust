# ADR-0227 — A manual subscription refresh is answered by the source and always reloads the table

**Status:** Accepted (iteration 86).
**Date:** 2026-11-22
**Related:** `ADR-0211` (sidecar admission), `ADR-0225` (an event lag resyncs), `ADR-0198` (the
compact summary list), `crates/neko-control/src/subscription_service.rs`,
`crates/neko-control/src/app.rs::refresh_subscription_inner`.

---

## Context

Pressing `U` on `converted.txt` (2,156 rows before a `drop unavailable`, 890 after it) reported a
finished refresh and changed nothing on screen. The same was reported for `podpiska.txt`. The footer
line was visible for about a second and read as "updated".

Three independent paths can produce exactly that reading, and the live data showed all three are
real:

1. **A cached answer.** GitHub's raw endpoint advertises `cache-control: max-age=300`. The refresh
   sent the stored `If-None-Match`, so an intermediary could answer `304 Not Modified` from its own
   freshness window while the source had already changed. A `304` then takes the empty-body branch:
   the operation finishes, the row's `last_update_at` moves, and nothing else does.
2. **A reload that was never asked for.** After a successful replacement the catalogue was reloaded
   only when `db.current_group()` — the **persisted** selection — equalled the refreshed group. The
   interface's current group is a UI fact and can differ from that row (a refresh-all walks several
   groups, and a selection write and a refresh can straddle the same moment). When they differed, the
   database was replaced and no `CatalogInvalidated` event was emitted, so the table kept painting
   the old rows until the next group switch. That is the same visible symptom as `ADR-0225`, from a
   different cause.
3. **A failure with no record.** `parse_import_body` and `replace_subscription` were called with
   `?`. A parse or database refusal ended the operation and left `subscriptions.last_error` at its
   previous value — usually `NULL`. The user saw a short flash and no explanation, and the next
   attempt had no evidence to inspect.

Measured on 2026-11-22 21:59 local, the source itself is reachable directly and through all four
local SOCKS listeners (2080, 2081, 2082, 2084): every request returned `200` with a **new** ETag
(`"03a91127…"`, stored `W/"7762c0d3…"`) and 1,638,521 bytes. The importer reads that body as
`found=4343 imported=2141 invalid=112 duplicates=2090`, so a refresh now has 1,251 rows to restore.
The link is not broken.

## Decision

**1. `U` asks the source for its current body.** A manual refresh passes no validators to
`fetch_cancellable` (no `If-None-Match`, no `If-Modified-Since`) and the request carries
`Cache-Control: no-cache`. The stored ETag and `Last-Modified` are still recorded from a `200`, but
they are not a condition on a deliberate refresh. Bandwidth is bounded by the existing 32 MiB wire /
64 MiB decoded limits, and 1.6 MB is not worth a wrong answer.

**2. A successful replacement always reloads its group.** `refresh_subscription_inner` calls
`reload_catalog(group_id, CatalogReason::SubscriptionRefresh)` unconditionally and emits
`GroupsChanged`. `CatalogInvalidated` already carries the group id, so the interface decides whether
the event concerns the table it is painting; the backend no longer needs a second, database-side
guess about which group is "current". `GroupsChanged` keeps the sidebar's count and the group's
`last_update_at` in step with the rows.

**3. A refresh failure is recorded on the subscription row.** A parse failure and a database
refusal both call `mark_subscription_result(group_id, None, None, Some(message))` before returning;
a `Conflict` from losing a concurrent refresh is the exception, because the winner's successful
replacement is the current truth and a stale `last_error` would outlive it. `COALESCE` keeps the last
known validators; the error text replaces `last_error` and the next successful replacement clears
it. The operation still fails, but the reason is now inspectable after the flash is gone.

**4. The completion message names the change.** The footer reads
`subscription refreshed: +N ~M -K`, or `subscription unchanged` when the response was empty. A
one-word "refreshed" cannot distinguish a changed source from an identical one, which is precisely
the ambiguity this iteration had to remove.

The conditional-fetch path remains in `subscription_service::fetch_cancellable` and is covered by a
test: callers that have validators can still use them, and a `304` is a no-op with the stored
metadata rather than an empty-subscription error. The manual path simply does not use it.

## Consequences

- `U` on a source that changed restores its rows, and the table repaints without a group switch.
- `U` on a source that did not change re-downloads it and reports the counts of the replacement; the
  rows are updated in place, keeping their observed telemetry (`preserve_observed_server_state`).
- A parse or write refusal leaves `last_error` on the subscription, so a later report can say why.
- The sidebar count and the group's last-update time follow the rows on every refresh.
- `R` (refresh all) uses the same inner path, so every group in the walk gets the same guarantees.
- The `304` branch is now reachable only from a caller that explicitly passes validators; it is not
  the manual path.

## Alternatives considered

- **Keep the conditional request and only add `Cache-Control: no-cache`.** It would make an honest
  intermediary revalidate, but it still leaves the answer to `304` in the hands of a cache for a
  request the user made deliberately. A manual refresh is cheap; certainty is worth 1.6 MB.
- **Reload only the group the interface reports as current.** The backend does not own that fact,
  and the attempt to derive it from `app_state` is the defect. The event already carries the group
  id; filtering belongs where the table is.
- **Treat a parse failure as "unchanged".** That hides a broken source and leaves `last_error` empty,
  which is the silent failure this ADR removes.
- **Raise the footer lifetime.** The flash already lives ten seconds (`FOOTER_EVENT_TTL`); the
  problem was what it said and what was (not) reloaded behind it, not how long it stayed.
