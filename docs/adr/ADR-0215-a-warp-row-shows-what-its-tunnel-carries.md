# ADR-0215 — A WARP row shows what its own tunnel carries, measured once per speed test

**Status:** Accepted (iteration 80). **Amended by `ADR-0223`:** the display and the measurement are
compiled out by default (`WARP_SERVICE_SUITE_ENABLED = false`); the persistence, the summary fields
and the classifier remain for the future mode.
**Date:** 2026-11-21
**Related:** `ADR-0092` (the strategy test cell), `ADR-0095` (the reference and `harmful`), `ADR-0117`
(the WARP group), `ADR-0133` (`measured_via_chain`), `ADR-0198` (`DB-perf` §"summary columns"),
`ADR-0209` (the engine badge), `ADR-0214` (the `!` mark).

---

## Context

The product exists because some networks cut YouTube. A WARP node can be the difference between a
video playing and not: the same Cloudflare endpoint identity, with the same decoy, plays YouTube on a
Stockholm colo and times out on every YouTube-family SNI from Moscow — measured, not inferred
(`warp-youtube-filtering-2026-11-21`). A WARP row's existing `test result` cannot show that. It is a
speed/latency verdict, and a node pinned to a colo that cuts YouTube can be the *fastest* row in the
group.

The zapret strategy table already answers the adjacent question with a per-service degree:
`8/9 D+Y+g+c`, uppercase for a service that answered every endpoint, lowercase for one that answered
some. The maintainer asked for the same signal on a WARP row, rendered as a narrow extra column
immediately left of `test result`, and asked for it:

* to be about **Cloudflare, Google, Discord and YouTube through that node's endpoint** — not about
  the existing `warp=on` probe;
* to run during the **speed test (`s`)**, not the latency sweep, so `l` stays one probe per row;
* **only inside the WARP group** — an ordinary proxy row does not get such a column.

## Decision

**1. The suite is the zapret tester's, entered through one new door.** `ZapretTester::service_suite`
runs a single h1 pass over `MVP_TARGETS` on a caller-supplied `ProbeRoute` and returns a
`ZapretTestDegree`. The group classification was extracted to `degree_from_probes`, so the letter a
WARP row shows and the letter a strategy row shows cannot disagree. What the suite deliberately does
**not** do is the strategy-specific half: no cache (the answer is about a live tunnel), no h2 demotion
pass (it exists to separate "the strategy is bad" from "the network is bad", a question a WARP node
does not ask), and no control baseline (the tunnel *is* the path; there is no direct reference).

**2. It runs in `probe_speed_server`, after the speed sample, and only with a WARP sidecar.** The
speed test already spends bandwidth and already starts the node's sidecar, so the suite goes through
the port that sidecar published (`ProbeRoute::socks(port)`), which is also the path the user's
traffic will take. `probe_latency_row` is untouched: a latency sweep stays one probe per row and does
not pay nine extra requests.

**3. The degree is stored on the `servers` row.** Schema version 28 adds `test_answered`,
`test_total`, `test_clear_groups`, `test_partial_groups` — the same four columns `zapret_strategies`
has carried since migrations 6 and 13. A badge that vanished on restart would be a measurement the
table could not be read with, and a summary-time re-probe would make every list read a network
operation. `test_total = 0` is "never measured", which is why `ServerSummary::test_degree` is an
`Option` rather than a zeroed degree: the table renders `0/9` (nine endpoints tried, none answered)
differently from an empty cell (nothing was tried).

**4. A failed or cancelled suite writes nothing.** `service_suite` returns `None` when no pass
happened, and `record_service_suite` treats that as "no observation": the previous badge stays. The
speed verdict is already written and is what the user asked for by pressing `s`; failing the speed
test over an auxiliary badge would throw away a real observation. The two measurements are written
separately for the same reason — a slow but service-complete tunnel is a row the user needs to read
correctly.

**5. The column exists only in the WARP group.** `UiState::in_warp_group()` is the existing predicate
the `a` key and paste refusal already use. `server_table` inserts a `svc` cell between `name` and
`test result` and `responsive_widths` inserts its constraint at the same position; every other
breakpoint keeps the widths it had. An ordinary group's table is byte-for-byte what it was.

**6. The cell is letters only, plus the one count that has no letter.** `group_badge` supplies
`D+G+C+y`; the style is `zapret_degree_color`. A measured suite that answered nothing has no groups
to initialise, so that one state renders `0/9` — otherwise it would be an empty cell, the same thing
"never measured" renders.

## Consequences

- The WARP group now answers "does this endpoint carry YouTube" in the list, keyed to the row, without
  opening a details pane or switching to the zapret view.
- A speed test of a WARP node costs up to nine TLS handshakes more. It is attached to `s`, which the
  user invokes deliberately, and not to a latency sweep.
- The summary query grows by four columns (two integers, two short strings); the 100k contract is
  unchanged because none of them is `spec_json`.
- A WARP node that is a `Mx`/`Mu`/`WGx` row is measured the same way: the suite is about the tunnel,
  not the engine that built it.
- The degree is the tester's vocabulary, so a new target group appears in both badges at once.

## Alternatives considered

- **Reuse `ZapretTestReport` via `test()`.** It would need a `ZapretStrategyId` the WARP row does not
  have, populate a cache keyed on it, and run a reference pass that compares the tunnel with itself.
  The extracted classification is the part that was actually shared.
- **Measure during latency.** It keeps `s` unchanged but makes every `l` sweep pay nine extra
  requests per WARP row, which is the opposite of why latency exists.
- **Derive the badge at render time from the spec/endpoint.** It would need a live network call in a
  repaint or a second cache with no persistence; the number would disappear on restart.
- **Show the badge in every group.** An ordinary row's `test result` is the whole story, and a blank
  column in every other group is noise the maintainer explicitly did not ask for.
- **Write `0/0` for "not measured".** It is a number, and a reader has no way to tell it from a real
  failed suite. The `Option` on the summary is the distinction.
