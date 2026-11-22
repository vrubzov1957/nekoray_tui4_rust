# ADR-0223 — The WARP service suite is a compile-time mode, off by default

**Status:** Accepted (iteration 84).
**Date:** 2026-11-22
**Related:** `ADR-0215` (the `svc` column and the speed-test suite), `ADR-0217` (the `colo`
column), `crates/neko-domain/src/warp.rs::WARP_SERVICE_SUITE_ENABLED`,
`crates/neko-tui/src/table.rs::server_table`,
`crates/neko-control/src/app.rs::probe_speed_server`.

---

## Context

Iteration 80 added a per-service availability column to the WARP group: `D+Y+G+C` for Discord,
YouTube, Google and Cloudflare, measured by a nine-endpoint h1 sweep after every WARP speed test
(`ADR-0215`). In use it turned out to be a weak signal beside the `colo` column: what a WARP node is
chosen for is the edge it exits through, and the letter badge costs nine extra TLS handshakes on the
speed test the user already waits for. The maintainer asked to remove both the display and the
measurement, but to keep the mode behind a compile-time switch so it can be enabled later without a
rewrite.

## Decision

**1. The switch is a `pub const bool`, not a Cargo feature and not a runtime key.**
`neko_domain::WARP_SERVICE_SUITE_ENABLED` is `false` in this build. The domain crate is already
shared by the TUI and the control plane, which are the only two places that must agree about the
mode, so one constant reaches both without a new dependency edge.

**2. The table gates only the `svc` column.** `server_table` keeps `in_warp` (the `colo` column and
the live/bold code) separate from `show_svc` (`in_warp && WARP_SERVICE_SUITE_ENABLED`). With the
constant off, the WARP group still has `colo`; `responsive_widths` takes both flags so the enabled
build inserts the badge at index 7 and `colo` at 8, while the ordinary build inserts `colo` at 7.

**3. The speed test gates only the suite request.** `probe_speed_server` always runs
`record_warp_colo`, because the colo is the fact this group is read for; it calls
`record_service_suite` only inside `if WARP_SERVICE_SUITE_ENABLED`. With the constant off, a WARP
speed test makes no service requests at all.

**4. The storage and the classifier stay.** Migration `0028`'s four columns, `ServerSummary::
test_degree`, `patch_test_degree`, `ZapretTester::service_suite` and `degree_from_probes` remain. A
future `true` therefore needs no migration, no summary-query change and no second classifier. The
already-persisted degrees are measurements; hiding the column does not make them false, and clearing
them would be a destructive answer to a reversible preference.

## Consequences

- The default build's WARP group has no `svc` column and a speed test no longer pays the nine-probe
  suite. The `colo` column is untouched.
- Flipping the constant restores the column and the measurement without touching a call site, a
  schema or a configuration file.
- The dead branch is compiled away by the optimizer; the call sites remain syntactically reachable,
  so no `dead_code` allow is needed.
- The state on disk can be newer than the interface: a row measured by an earlier build still carries
  a degree that this build does not show. That is the same direction as any summary field that a
  view chooses not to render.
- `scripts/verify-static.py` pins the constant at `false` and both gates, so a later edit cannot
  silently re-enable the request or the column without changing the invariant and this ADR.

## Alternatives considered

- **A Cargo feature.** It would free the optimizer just as well, but it changes the build matrix
  (every checked combination, every packaged binary) for a mode that only needs one boolean. A
  constant is the narrower mechanism the request named; a feature can wrap it later.
- **Delete the suite entirely.** It would remove the schema and a working measurement with no way
  back, and the request explicitly asked for the mode to remain available.
- **Keep the column but stop measuring.** The column would then only ever show old data, which is
  worse than not showing it: a reader has no way to know the cells are frozen.
- **Clear the persisted degrees when the mode is off.** That destroys observations to express a
  display preference and would write to every WARP row on the first start.
