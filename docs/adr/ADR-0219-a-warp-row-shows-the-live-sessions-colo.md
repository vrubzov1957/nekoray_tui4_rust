# ADR-0219 — A WARP row shows the live session's own colo and endpoint

**Status:** Accepted (iteration 82). **Amended by `ADR-0224`:** the supervisor now writes the code
its 20 s trace observes back to the live record, and a one-port WARP registration is asked that trace
at all.
**Date:** 2026-11-21
**Related:** `ADR-0113` (the node is its tunnel), `ADR-0118` (the sidecar owns its port), `ADR-0154`
(the sidecar is asked the WARP question), `ADR-0217` (device and endpoint catalogues), `ADR-0218`
(the row's measured colo), `ADR-0198` (`DB-perf`).

---

## Context

`ADR-0218` gave a WARP row a `colo` column and defined it as **the last measurement on the configured
endpoint**. That definition is still right for the column's original purpose — comparing endpoints
before choosing one — but it is not an answer to "where is the traffic going right now".

The connection path may not use the configured endpoint at all. `up_inner` puts the saved
`tunnel.host:port` first (`ADR-0217`) and, when it does not come up, `attempts_for` adds random
addresses and ports from the pool. The attempt that finally tunnels is remembered only in the actor's
volatile `last_ok`; the row keeps the saved endpoint and the last measured colo. A user therefore
reads "ARN" on a row whose live sidecar dials another address and exits through `DME`.

The laboratory reproduced exactly that on 21 November 2026
(`zapret-yt-lab-202611/docs/warp-dme-youtube-reblock-2026-11-21.md` §2): row `162.159.192.10:2408` /
`colo = ARN`, live sidecar `162.159.195.200:5956` → `colo = DME`. It also observed rows whose stored
colo was stale in the other direction, because `record_warp_colo` writes only after `s`/`l` and only
when the trace answered.

Two facts were already being paid for and thrown away:

* the **admission** `WarpProbeReport` in `up_inner` carries `colo`, and the winning attempt label is
  already built there;
* the supervisor's `SIDECAR_PROBE_INTERVAL` (20 s) trace reads `colo` and keeps only
  `is_success()`/`verdict`.

## Decision

**1. Persisted `colo` becomes the last colo observed, from a test or a live session.** `servers.colo`
is still written by the two testers (`ADR-0218`) and by endpoint acceptance (`ADR-0217`), and now also
by the live path when the admitted session's trace reports a different code. That is the fix for the
reported "connect shows DME, switching away reverts to an older ARN": the observation is a real
measurement of the node's session, so it belongs on the row. The write is gated by an in-memory
`server → last written code` map, so a healthy session costs **zero** writes on the 20 s supervision
pass and a connect costs at most one.

**2. A live overlay describes the session.** A new domain value:

```text
ServerLive { server_id, via, colo }
```

* `via` is the attempt that admitted the sidecar — `wg:<address>:<port>` for WireGuard, `h2`/`h3`
  for MASQUE (`WarpAttempt::label`);
* `colo` is the admission trace's code, refreshed by the supervisor.

`CatalogSnapshot` gains `live: Vec<ServerLive>` (`serde(default)`), and `Event::ServerLive` carries
the complete set. The **overlay itself** is not a column, not a `ServerPatch`, and has no
`update_rev`: it describes a process, not a row, and a write path through the measurement patch would
create a second writer of the same table row for facts that must vanish with the process. The
**observed code** is different: it is a measurement, so it is written to the existing `servers.colo`
column through the one `store_warp_colo` writer, with the in-memory gate above.

**3. The actor stores the facts once, at admission.** `Live` gains `via` and `colo`; `up_inner`
copies the winning label and the admission report's `colo`. Reusing a live sidecar returns the
record unchanged, so a connect that starts nothing still has the facts. `live_ports` returns a named
`LiveSidecar` instead of a tuple and includes both fields.

**4. Three publishers, no extra network, and one gated database write.**

* **Plan boundary** — `retain_warp_sidecars(keep)` republishes the live set for exactly the keys
  that survived, including the empty `retain(&[])` teardown. This is the connect path's publisher:
  every connect ends in a plan apply.
* **Supervisor** — after the existing 20 s probes, `probe_live_sidecars` republishes the set for the
  applied plan. `CatalogHandle::set_live` compares maps and answers whether anything changed, so an
  edge that keeps answering the same code emits no event and causes no repaint.
* **Bootstrap/resync** — the facts ride in `CatalogSnapshot`, so a fresh TUI connection or a group
  switch has them without a separate request.

The only cost is one in-memory actor round trip on those boundaries, plus one database write when a
**new** code is observed. A session that keeps the same edge pays nothing after the first write.

**5. The interface shows both, and never blends them.**

* `colo` column: the live code when a session exists, bold; otherwise the last observed code, plain.
  An undesired live code is red exactly like an undesired stored one.
* `address` column: a WireGuard session whose live endpoint differs from the saved one shows the
  live `host:port` with a trailing `~`. An unchanged endpoint is byte-for-byte what it was, and a
  MASQUE label (`h2`/`h3`) carries no address.
* details panel: `Colo` (the last observed code, when present), `Live via` and `Live colo` (when a
  session exists). The saved address row stays the saved address, so the panel spells out both
  values.

The live overlay is kept in `UiState` beside the catalogue, not inside it: a group switch replaces
the displayed rows, and a session on a row in another group is still running.

## Consequences

* A user can see that a row's saved endpoint and its live endpoint differ, and which colo the live
  tunnel exits through, without changing the endpoint or running a test.
* Disconnecting a node leaves the **last observed** code on the row instead of falling back to an
  older measurement, so a DME session does not turn back into ARN merely because the tunnel stopped.
  A later connect that really exits through ARN writes ARN, because that is the new observation.
* The testers keep meaning "measurement", so `s`/`l` results and the live overlay cannot contradict
  each other's provenance. A tester never publishes the overlay, and the overlay never writes the
  row; both write the observed code through one function.
* An endpoint fallback is now visible instead of silent, but the fallback itself is unchanged. Making
  it a refusal or a different attempt order is a separate product decision.
* The same-device parallel test issue the laboratory raised (§9: two `037f` rows share one key) is
  **not** addressed here. This iteration adds no new tunnel and no new handshake; it only reads
  facts the product already had.
* No schema bump, no migration, and no new configuration key.

## Alternatives rejected

* **Write `colo` and the live endpoint to `servers` on every connect, unconditionally.** The code is
  written, but only when it changed and only the code: rewriting an unchanged value would bump the
  revision and repaint for no observation, and rewriting the endpoint would turn a display fact into
  a configuration change.
* **Use `ServerPatch` for the live facts.** The patch path is guarded by `update_rev` and is shared
  with measurements; a live fact has no revision and would either be dropped or fight a real write.
* **Probe again from the interface.** The admission probe and the supervisor already pay for the
  trace. A third request per row would be pure load for a fact that is already in memory.
* **Show only the live value.** A session that is not running would then have no colo at all, and
  the pre-connect comparison the column exists for would disappear.
