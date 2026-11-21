# Iteration 82 — The table says which colo the live session exits, not just the last one measured

Status: **DONE** (2026-11-21)

## Intake

From the maintainer, after the laboratory report
`/Users/user/Dev/zapret-yt-lab-202611/docs/warp-dme-youtube-reblock-2026-11-21.md`:

> Now correct NekoTUI so there is no confusion with `colo` — update it from the supervisor, or make
> the tester measure what is actually returned, or however it is better to implement it, so that
> neither render, nor the database, nor the network load grows materially, and the user sees which
> colo is actually connected and through which endpoint the session works.

The laboratory found a live row whose stored endpoint is `162.159.192.10:2408` / `colo = ARN`, while
the sidecar the product itself started dials `162.159.195.200:5956` and exits through `DME`. The
connection path may fall back to another endpoint from the attempt table, but only the saved
endpoint and the last **measured** colo are visible.

Acceptance points:

1. The interface distinguishes **measured** colo (the row's persisted value) from **live** colo (the
   admitted session).
2. The user can see **which endpoint the live session actually dialled**, not only the saved one.
3. The live facts disappear when no session exists; they are not persisted as if they were settings.
4. No per-poll database write, no extra network request, no measurable render cost.
5. The WARP-group batch tester keeps its current semantics and does not mix rows.

## Recon

### What the code does today

| Place | Behaviour |
|---|---|
| `crates/neko-control/src/app.rs:4034` | `record_warp_colo` writes `servers.colo` after `s`/`l`, only when the probe answered `warp=on\|plus` |
| `crates/neko-control/src/warp.rs:1040` | `up_inner` puts the saved endpoint first, then `attempts_for` adds random endpoints from the pool |
| `crates/neko-control/src/warp.rs` | the winning attempt label (`wg:<address>:<port>`, `h2`, `h3`) is kept in memory as `last_ok`, not in the row |
| `crates/neko-control/src/app.rs:5613` | supervisor probes every live sidecar every `SIDECAR_PROBE_INTERVAL` (20 s), reads `colo` from the trace, and discards it |
| `crates/neko-tui/src/table.rs` | the `colo` cell paints `summary.colo` — the last measurement, even while a different endpoint is dialled |
| `crates/neko-tui/src/server_details.rs` | no colo and no live endpoint are shown at all |

### Data already available for free

* `up_inner` has the **admission** `WarpProbeReport` for the winning attempt: `colo` is already parsed,
  the attempt label is already built. No extra probe is needed.
* The supervisor's 20 s trace already returns `colo`; it is currently reduced to `is_success()`.
* `CatalogHandle` already owns the per-group snapshot and is the single writer the TUI reads.

The source-of-truth priority applies: the task asks for live facts, the code shows they are not
stored anywhere, and ADR-0217/0218 only describe the persisted measurement. This iteration extends
them rather than replacing them.

## Design

`servers.colo` becomes **the last colo observed**, whether by a tester or by the admitted session's own
trace. The live overlay is still a separate, in-memory fact set that describes the session:

```text
ServerLive { server_id, via, colo }
```

* `via` — the attempt that admitted the sidecar: `wg:<address>:<port>` for WireGuard, `h2`/`h3` for
  MASQUE.
* `colo` — the colo read at admission, refreshed by the supervisor when it answers `warp=on|plus`.

The overlay is **not** a database column and **not** a `ServerPatch`. It disappears when the session
does, and it must never bump `update_rev` or race a measurement patch. The **observed code**, unlike
the overlay, is a measurement and is written to the existing `servers.colo` column through one writer.

### Producers

1. **Admission** (`WarpActor::up_inner`): the winning `WarpProbeReport` already carries `colo`; store
   it in the actor's `Live` record beside the winning `label`. Reuse of a live sidecar returns the
   record unchanged, so a connect that starts nothing still has the facts.
2. **Supervisor** (`AppService::probe_live_sidecars`): after the existing 20 s probes, publish the
   complete live set for the applied plan. `CatalogHandle::set_live` compares the map and reports
   whether anything changed, so an unchanged probe emits no event.
3. **Plan boundary** (`retain_warp_sidecars`): after retain, republish the live set for exactly the
   keys that survived. This is also the clear path: a sidecar outside the plan is absent and its
   entry goes away, including the `retain(&[])` teardown.

The only new network work is none: the admission trace and the supervision trace were already paid
for. The database cost is one write when a **new** code is observed, gated by an in-memory
`server → last written code` map; an unchanged 20 s pass writes nothing. The actor round trip is the
same one the supervisor already makes.

### Consumers

* `CatalogSnapshot.live: Vec<ServerLive>` — so a bootstrap or group switch carries the facts too.
* `Event::ServerLive { entries }` — a complete replacement, emitted only when the map changed.
* TUI `UiState.live` — a map next to `catalog`; replaced from the snapshot/bootstrap and the event.

### Display

* `colo` column: live colo when the row has a session, bold (`Modifier::BOLD`); otherwise the last
  observed value, plain. An undesired live colo is red exactly like an undesired stored one.
* `address` column: for a WireGuard session whose live endpoint differs from the saved one, show the
  live `host:port` with a trailing `~`; otherwise the saved value unchanged.
* details panel: `Colo` (measured, when present), then `Live via` and `Live colo` for an admitted
  session. The saved address row stays the saved address, so the panel shows both.

`~` is the one glyph: it means "this is the live endpoint, the saved value is different". The details
panel spells both out, so the glyph never has to carry the whole meaning.

### Deliberately unchanged

* The batch tester. It still writes `servers.colo` keyed by `server_id`; two rows of one device key
  still run as two sidecars. The overlay is not a test result and is not written by tests. This
  iteration does not serialize same-device rows — the laboratory recommends it, but it is a separate
  behaviour change and would need its own measurement.
* `attempts_for` and the fallback itself. This iteration makes the fallback **visible**, not silent.
* No schema migration, no new column, no config key.

## Assumptions

* A sidecar's colo is stable for its lifetime; the supervisor only refreshes it in case the edge
  changes its answer. Selection changes stop and restart the sidecar, which re-admits, refreshes
  the live facts and writes the observed code when it changed.
* `via` labels are already stable and are what diagnostics store (`WarpAttempt::label`).
* A `ServerLive` is only meaningful for a running sidecar; `live_ports` is the authority, so a dead
  process removes its entry on the next sync rather than leaving a claim.

## Verification plan

* Unit: `CatalogHandle::set_live` replaces and reports change; no `update_rev` movement; snapshot
  carries the entries.
* Unit: table renders live colo bold, measured colo plain, and the `~` address only for a differing
  WireGuard endpoint.
* Unit: details renders measured and live rows, and the live rows only when a session exists.
* `cargo fmt`, `cargo check --workspace --all-targets`, the affected crate tests,
  `scripts/verify-static.py`.
* Read-only live check on the running 0.1.81 instance: confirm the observed row's sidecar endpoint and
  colo so the report can compare before/after.

## Result

Implemented as designed; `ADR-0219` records it.

- Domain: `ServerLive` and `CatalogSnapshot.live` (serde default), `Event::ServerLive`.
- Catalogue: a group-independent live map, `Cmd::Live`/`set_live` with a changed answer, no revision
  movement, sorted snapshot.
- Actor: `Live { via, colo }`; admission copies the winning label and the trace's `colo`; `live_ports`
  returns a named `LiveSidecar`.
- Control: `sync_live_sidecars` publishes the running subset at every plan boundary (including the
  empty teardown) and after the existing 20 s supervision probes; `set_live` suppresses unchanged
  events. The same pass persists a **changed** observed code through `store_warp_colo`, gated by an
  in-memory last-written map, so disconnecting does not revert the row to an older value.
- TUI: `UiState.live` is replaced from bootstrap and `Event::ServerLive`; the table prefers a bold
  live colo and shows a differing live WireGuard endpoint with `~`; details show `Colo`, `Live via`
  and `Live colo`.
- Tests: catalogue overlay semantics, live-vs-measured colo, address marker, details rows, and the
  write gate.
- Verification: `cargo fmt --all`, `cargo check --workspace --all-targets`, the three affected crates'
  tests with and without default features, `scripts/verify-static.py`.

No live 0.1.82 instance was started: the running application and its database stay read-only, and the
laboratory's 0.1.81 observation (saved `162.159.192.10:2408`/ARN, sidecar
`162.159.195.200:5956`/DME) is the before-state this change makes visible.

