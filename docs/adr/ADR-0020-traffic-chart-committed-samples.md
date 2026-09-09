# ADR-0020: Committed one-second traffic chart samples and cached connection header

Status: Accepted
Date: 2026-09-10

## Context

Iteration 11 added the Primary/All braille traffic graph, but the first Rust implementation still
mixed two different time domains: cumulative Clash `/connections` counters were observed every
250 ms for accounting, while the TUI treated any published point in the current wall-clock second
as replaceable graph state. Under controller latency, AUX recovery or duplicate/replayed telemetry,
that allowed the right-most point to change after it had already become visible. Because the graph
scale and the `↑` / `↓` labels are calculated from the visible samples, one provisional point could
briefly change both the displayed peak and the heights of older braille columns.

The Go reference gets graph rates from sing-box's `/traffic` rate stream and computes the header
peak and braille scale from the exact same `width * 2` visible sample window. The Rust handbook,
however, already assigns the fast cumulative controller polling to `TrafficCollector`, requires a
bounded 600-point history per scope, and prohibits coupling graph rendering to catalog-size work.
Adding another controller stream solely to imitate the transport mechanism would duplicate
telemetry in iteration 11 without fixing the ownership error.

## Decision

1. Keep the existing 250 ms cumulative `/connections` observation because it is already shared with
   traffic accounting and AUX attribution. Do not add a second WebSocket dependency or a second
   high-frequency controller request for the chart.
2. `TrafficGraphSampler` is the only owner of provisional counter observations. It publishes at most
   one completed rate point after at least one real second has elapsed, and divides byte deltas by
   the actual monotonic elapsed duration rather than assuming four 250 ms polls equal one second.
3. Primary and AUX keep independent baselines. A recovered AUX stream must accumulate a complete
   one-second baseline before it may contribute to `All`; a short recovery fragment is never
   extrapolated into a one-second rate. TUN remains excluded from the sum because proxy-bound TUN
   bytes already traverse Primary.
4. A published `TrafficSample` is an immutable closed graph bucket. `TrafficHistory` normalizes its
   timestamp to a second, appends strictly newer buckets, and ignores duplicate/out-of-order buckets
   instead of rewriting the visible tail. Primary and All remain separate bounded 600-point rings.
5. Rendering builds one `TrafficWindow` from exactly the last `width * 2` samples. The raw visible
   maximum used by the `↑` / `↓` labels and the values used for the braille smart scale come from
   that same window. Off-screen history cannot affect either label.
6. The graph header mirrors the reference priority: endpoint, `[COUNTRY, City]`, and a group name
   compacted to seven display cells. Primary server metadata is resolved on runtime/catalog/group
   changes and cached in `UiState`; rendering performs no server lookup or catalog scan.
7. The wide overlay remains four log-panel rows. Traffic-only invalidation occurs only when a new
   closed visible bucket is appended, so controller polling does not force unrelated TUI redraws.

## Consequences

The right-most graph point cannot be revised several times inside one second, and a transient AUX
recovery cannot create a one-frame false maximum. A historical point stays byte-for-byte immutable
until it ages out of the ring; the visible label remains the maximum of the currently displayed
window until that peak leaves the window.

Braille heights can still legitimately be re-scaled when a *new completed one-second sample* enters
or an old sample leaves the visible window, because the Go-compatible smart scale is intentionally
window-relative. They no longer change between committed samples due to provisional data. The
solution preserves the handbook's O(1)-with-respect-to-catalog traffic path and avoids a new runtime
dependency in a follow-up that cannot be native-compiled in the current agent environment.
