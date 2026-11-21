# ADR-0213 — The stored backend is the engine, and the repair moves only what cannot run

**Status:** Accepted (iteration 79).
**Date:** 2026-11-21
**Related:** `ADR-0212` (XHTTP moves to lx), `ADR-0209` (the engine seam and `RequiredBackend`),
`ADR-0015` (the auxiliary-fallback boundary), `ADR-0117` (a node that needs another engine is a
loopback SOCKS sidecar), `ADR-0018`/`ADR-0203` (the stored engine is a compatibility contract).

---

## Context

Iteration 79 makes `required_backend()` answer `SingBoxLx` for every XHTTP transport, because Xray 26
cannot start the no-TLS VLESS shape 281 rows in the live catalogue carry. That answer is correct for
a **new** import and wrong as a retroactive verdict for an **existing** row:

* the 745 XHTTP rows with TLS or REALITY already run on Xray, and moving them would change a working
  engine with no measured defect;
* a row's engine is visible in its badge and its runtime behaviour; a renderer that reads the spec
  alone would silently re-engine those rows on the next connect, and the log would disagree with the
  database.

The opposite mistake is equally real. A row written by an older build can carry a stored engine that
cannot render its own spec: `0003` derived `runtime_backend` from a classifier that has changed since,
and a database restored from a backup is not re-imported. Those rows are red today and no amount of
retrying fixes them.

There are therefore three questions, and they need three different answers:

1. Which engine should a **new** node use? → the classifier (`required_backend()`).
2. Which engine should an **existing** row use? → the stored backend.
3. When may the stored value be **repaired**? → only when no engine can render the row as stored.

## Decision

**1. The stored backend is the engine.** `sidecar_job_for(spec, stored_backend, is_primary)` and
`ensure_sidecar_for` take the row's `runtime_backend` with the spec. A compatibility row stored as
`xray` keeps the Xray sidecar (or the coordinator's Xray Primary) even though the classifier now says
`sing_box_lx`. Its badge stays `*x`; the stored value is the one fact the TUI, the log and the process
all agree on.

**2. A new import is classified by the spec.** `StoredServer::from_draft` writes
`draft.spec.required_backend()`, so a new XHTTP row arrives as `sing_box_lx` and shows `*lx`.

**3. The repair is one data step, and it moves nothing that works.** Schema version 26
(`apply_xhttp_backend_migration`) walks `servers` and changes a backend only in these two cases:

| stored | condition | new value |
|---|---|---|
| `sing_box` | classifier says `sing_box_lx` | `sing_box_lx` |
| `xray` | `!spec.xray_can_render()` | the classifier's answer (`sing_box` or `sing_box_lx`) |

Everything else is left alone, including an `xray` row Xray can render. The step is idempotent: it
reads specs every time and writes only rows that still fail their stored engine, so a second run — or
a database that already ran it — is a no-op. It is **data, not schema**: `0025` already widened the
`runtime_backend` CHECK, so there is no SQL file and no table rebuild, and `CURRENT_SCHEMA_VERSION`
moves to 26 only to record that the repair ran.

**4. "Xray cannot render it" is one measured predicate, not a second classifier.**
`ServerSpec::xray_can_render()` answers `false` only for a VLESS spec whose TLS mode is `Disabled`:

```
infra/conf: failed to build outbound config with tag proxy
> vless without TLS or other encryption is prohibited unless the server address is a private IP or domain
```

reproduced with `xray run -test` on Xray 26.10.31, while the same config on VMess validates. The check
is at the spec level, not the transport level, because the refusal is the engine's: the live no-TLS
VLESS rows are XHTTP, but a no-TLS `tcp`/`ws` VLESS row written by an old build fails identically.
When the pinned Xray changes, this function changes in one place and the next migration is written
against the new measurement.

**5. There is no render-time fallback.** A row that Xray cannot render and that the migration did not
move (because it was written after the migration by a build with the old classifier) fails with the
engine's own message. Falling back silently would make the badge and the log lie; a repair is a
database operation with a version, not a branch in a renderer.

## Consequences

- On the live copy (1 729 rows, schema 25): `xray` **1 157 → 876**, `xray`+XHTTP **1 026 → 745**,
  `sing_box_lx` **0 → 281**, and **zero** VLESS rows remain on Xray without TLS. The step took 0.24 s
  and a second run wrote nothing.
- The 745 working XHTTP rows keep Xray, their `x` badge and their measured behaviour.
- A Primary on `sing_box_lx` is bridged by `ensure_sidecar_for` like AWG (`is_primary = true`), so the
  coordinator's Xray-Primary path does not need an lx arm.
- The tester chooses the engine from `required_backend()` for a direct measurement; the application
  path supplies the node's sidecar port, and both end in the same `synthetic_socks_spec` bridge.
- A future engine swap is two operations in a fixed order: change the classifier for new imports, then
  write a data step for the rows the old engine can no longer render.

## Alternatives considered

- **Read `spec.required_backend()` everywhere and re-engine every row.** It silently moves 745
  working rows to a fork on the next connect, and the badge changes under a user who did nothing.
- **Read only the stored backend and never repair.** The 281 no-TLS rows stay red forever, and a
  fresh import that the classifier routes correctly can never coexist with an old row that it does
  not. A backup restored from a version whose classifier disagreed would be permanently stuck.
- **Migrate every XHTTP row to lx.** The maintainer's answer was per-row capability: Xray is the
  reference implementation for a working row, and a bulk move is a behavioural change with no
  measured defect to justify it.
- **A render-time fallback from Xray to lx.** See decision 5.
