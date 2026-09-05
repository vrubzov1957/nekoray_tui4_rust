# ADR-0013: Bounded runtime process-attribution observer

Status: Accepted  
Date: 2026-09-05

## Context

The foundation handbook keeps the full `/connections` live-flow surface on demand while the
Connections modal is open. The Go reference also has a separate low-frequency semantic
connection logger: while a runtime plane is active it polls the sing-box Clash API, attributes a
new connection to the originating OS process, and emits one `conn:` event per connection identity.
This is operationally useful outside the modal and is required for NekoTUI parity.

sing-box `route.find_process` is supported on Linux, Windows and macOS and supplies process
metadata for logging when process-matching rules do not otherwise force process lookup. The TUN
sidecar is the attribution authority for captured OS traffic; the Primary plane sees the internal
`tun-bridge-in` handoff and must not emit a duplicate semantic event for that bridge.

## Decision

Add a narrow observer in `neko-control` with these constraints:

- it runs only while a runtime slot is both Applied `Running` and Observed `ready`;
- Primary/TUN cadence is 2 seconds; AUX attribution reuses the existing 250 ms traffic-accounting
  `/connections` snapshot so the large JSON payload is not fetched/decoded a second time;
- it reads only the stock local Clash `/connections` API already exposed by owned sing-box
  processes;
- it retains only bounded connection identities (`<= 2048` before pruning) and never persists live
  flow payloads to SQLite;
- each connection identity generates at most one public `conn:` event per runtime generation;
- TUN is queried before Primary and Primary `tun-bridge-in` flows are suppressed;
- process display prefers the API `process` field, then the basename of `processPath`, then the
  source endpoint;
- controller errors are rate-limited in the public log;
- the Connections modal remains an on-demand 1-second live-flow view and owns no runtime process.

This is a deliberate, bounded exception to the handbook's general rule that *live flow lists* are
queried only while the modal is open. The exception is limited to semantic once-per-flow process
attribution and does not turn the background observer into a connection-history subsystem.

## Consequences

The event log can identify which local process opened a proxied connection even when the
Connections modal is closed. Primary/TUN add one bounded JSON snapshot per ready plane every two
seconds. AUX adds no extra controller request because semantic attribution shares its existing
traffic snapshot. Very short Primary/TUN connections that open and close entirely between snapshots
can still be absent; solving that would require a different upstream telemetry surface and is not
part of this iteration.
