# ADR-0218 — A WARP row says which colo its endpoint exits through

**Status:** Accepted (iteration 81). **Amended by `ADR-0219`:** the row's `colo` is the last
**observed** code — a test or the admitted session's own trace — while the live session's current
facts and endpoint are a separate, in-memory overlay.
**Date:** 2026-11-21
**Related:** `ADR-0113` (the node is its tunnel), `ADR-0215` (the service badge), `ADR-0217` (the
device/endpoint catalogues and the scan that measures the code), `ADR-0198` (`DB-perf`).

---

## Context

`ADR-0215` gave a WARP row a `svc` badge: what the node's own tunnel carried on its last speed test.
The badge answers "does this endpoint carry YouTube", but not "where does it exit". The laboratory
and the maintainer's own reports show those are different facts: two nodes on the same Cloudflare
address family can land on different colos, and a colo can be the difference between a video playing
and timing out. The code (`ARN`, `DME`, `WAW`) is what a user compares when deciding which endpoint to
keep, and before this iteration it existed only in log lines if it existed at all.

The acquisition panel can scan for the code (`ADR-0217`), but a row that has already been created is
what the user actually tests and uses. The maintainer asked for the code on that row, immediately
right of `svc` and left of the tester's columns, and asked for it to be re-measured by **both** the
speed test (`s`) and the latency test (`l`) because a provider can rebalance BGP routes and the code
can change within days.

## Decision

**1. The trace parser is a value, and the probe fills it.** `parse_trace_body` returns a `Trace`
with the verdict plus `colo`, `loc` and `ip`; `probe` puts them in `WarpProbeReport`. When the body
carries no `warp_latency`, the request's own elapsed milliseconds become the latency — endpoint
scanning and the row both need a number, and the trace did answer. `parse_trace` keeps its old
signature so every existing caller is unchanged.

**2. The row carries one nullable column.** Schema 29 adds `servers.colo TEXT`. It is a column and
not a join for the reason `ADR-0198` gives: the table reads a compact summary row and a 100k-row list
must not start carrying a second table. `ServerSummary.colo` and `ServerPatch.colo` are tri-state in
the same shape as `measured_via_chain`: `None` means "this write is not a colo observation" and
leaves the previous code alone; `Some(None)` clears.

**3. Both tests pay one trace, and neither pays the service suite twice.** The speed test already
runs the service suite through the node's sidecar (`ADR-0215`) and then asks for the trace; the
latency test makes the one trace request the maintainer accepted as the price of a fresh code. A
failed trace writes nothing: the last successful answer is still the last fact, and "not measured" is
not "no colo".

**4. The column is drawn only inside the WARP group, between `svc` and `test result`.** An ordinary
proxy has no Cloudflare colo, and a column of blanks would be a column a reader has to learn to
ignore. The width is four cells, inserted with the `svc` column rather than re-laying the table, so
every other breakpoint keeps the widths it had.

**5. A node is born with the code the scan measured.** Accepting a measured endpoint writes that
endpoint's `colo` onto the new row in the same transition, through the same store call the tester
uses. The scan had to carry the code to list the endpoint at all, so leaving the new node's row with
a dash was throwing away a fact the user had already paid a handshake for. The write is best effort:
the node exists after the insert, and failing the accept over a decoration would report a failure
for a create that succeeded — and the retry would then be refused as a duplicate. The tester still
re-measures on `s` and `l`, because a code is a fact about the last measurement and can move.

**6. Unwanted colos are red; the column never reorders.** The list is `warp_unwanted_colos` beside
`warp_masque_sni` in the configuration, uppercased on the way into the status snapshot and compared
case-insensitively in the interface. The acquire panel sorts such rows below every desirable one
(`ADR-0217`); the server table does not sort by colo at all, because its order is the user's order
and a measurement may not move a row under the cursor. Red is the whole warning: the endpoint is
probably working, and the laboratory saw the block move within a day.

## Consequences

* The code is a fact about the last measurement, not about the address. It can be stale for a few
  days if the row is not retested, and the table does not claim otherwise.
* The summary query grows one column; every reader that indexes past the summary (`spec_json`,
  `canonical_uri`, `dedupe_key`, `meta`) shifts by one, and the shift is asserted by the store's
  round-trip test rather than by counting columns at a call site.
* An older daemon's status payload parses with `colo = None` and an older TUI's payload with an empty
  policy list, so a mixed-version pair degrades to "not measured" rather than failing.
* The policy is in the configuration beside the MASQUE name, not in the database: it describes a
  network, not a device, and a backup restored onto another machine should carry it.
