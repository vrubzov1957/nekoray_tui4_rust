# ADR-0224 — A one-port WARP registration still shows its live colo, and the supervisor keeps the code it saw

**Status:** Accepted (iteration 84).
**Date:** 2026-11-22
**Related:** `ADR-0154` (the liveness question is the link's), `ADR-0219` (the live colo overlay),
`ADR-0218` (the measured colo), `ADR-0217` (device + endpoint), `ADR-0108` (port 854 measured
`warp=off`),
`crates/neko-runtime/src/warp/profile.rs::is_warp_registration`,
`crates/neko-control/src/warp.rs` (`observe_colo`, `SetColos`),
`crates/neko-control/src/app.rs::probe_live_sidecars`.

---

## Context

After iteration 82 a live WARP session shows its current colo in bold, and the supervisor is supposed
to refresh it every 20 s (`ADR-0219`). The maintainer reported that some rows never become bold: a
node at `162.159.192.10` did, and a node at `188.114.97.196` did not.

The real database and the running build gave the two causes.

1. **A one-port registration has no trace at all.** `WarpSecrets::requires_warp_probe` treats a
   WireGuard account with exactly one endpoint port as a plain `wireguard://` link (`ADR-0154`), so
   admission and supervision ask it the generic `upstream::probe`, which carries no colo. The
   `192.10` row stores a four-entry registration pool and therefore asks `cdn-cgi/trace`; the
   `97.196` row is a Cloudflare registration pinned to one port (`endpoint_ports = [854]`) with a
   non-empty device id and access token, and was classified as a plain link. The admission log shows
   `wg:188.114.97.196:854` and no trace. The `192.10` session fell back to
   `wg:8.39.125.126:943`, so its admission trace was where the visible code came from.
2. **The supervisor threw the fresh code away.** `probe_live_sidecars` read `report.colo` from the
   20 s trace, kept only `(carrying, verdict)`, and then called `sync_live_sidecars`, which re-read
   `Live.colo` from the actor — still the admission value. The refresh `ADR-0219` promises was
   therefore never implemented.

The obvious fix — classify a one-port registration as WARP and ask it `warp=on` — is **not safe**.
`ADR-0108` measured port 854 at `0 of 1` for `warp=on`; asking a working tunnel a question it cannot
answer is exactly the restart loop `ADR-0154` removed. The reported node works, so its liveness
question must stay the generic one.

## Decision

**1. Liveness and colo are two different questions.** `WarpSecrets::requires_warp_probe` is
unchanged: MASQUE and a port list that is not exactly one entry ask `warp=on|plus`; a one-port link
asks only whether traffic passes. A new `WarpSecrets::is_warp_registration` names the account
identity: a non-empty Cloudflare device id or access token. A generated registration pinned to one
port is a registration; a plain `wireguard://` link is not.

**2. The registration's edge is observed separately from liveness.** `Live` and `LiveSidecar` carry
`observe_colo = requires_warp_probe || is_warp_registration`. When `requires_warp_probe` is already
true the WARP trace is the liveness probe; when it is false and `observe_colo` is true, the trace runs
**beside** the generic probe (`tokio::join!`) and only its `colo` is used. A `warp=off` answer is not
a dead tunnel in that branch — the generic probe owns that verdict. A plain link has
`observe_colo = false` and gains no request.

**3. The supervisor records the code it observed.** A new actor command, `SetColos`, takes one batch
of `(key, code)` for keys that are still live and replaces `Live.colo`.
`probe_live_sidecars` collects the codes and sends the batch **before** `sync_live_sidecars` reads
the records. For a WARP-probed sidecar only a tunnelled trace counts (`warp=off` is some other
path's edge, the same rule `record_warp_colo` applies); for an auxiliary observation the trace's
`colo` is used whenever the body carried one. A key whose sidecar has gone is ignored.

**4. No schema change, no new column.** Persisted colo still flows through the existing
`store_warp_colo`/`persist_live_colo` gate, so an unchanged code still costs zero database writes.
The auxiliary trace is paid only by a registration that is already connected or admitted; a speed
test's service suite stays compiled out (`ADR-0223`).

## Consequences

- A WARP registration pinned to one endpoint gets a live, bold colo at admission and keeps it
  refreshed. The reported `*.97.196` row is that case.
- Its liveness remains the generic question, so a `warp=off` endpoint that carries traffic keeps
  working and is not restarted for failing Cloudflare's WARP claim.
- A multi-port registration now refreshes its live code on the supervisor's 20 s trace instead of
  keeping the admission code; the persisted code follows once when it changes.
- A plain `wireguard://` link is unchanged: generic liveness, no colo, no extra request.
- The actor gains one command and one batch update. The command queue is unchanged; the batch is sent
  through the existing waiting door so an observed code is not dropped.
- One extra trace per supervision pass only for a one-port WARP registration. It runs concurrently
  with the liveness probe, so it does not add the two timeouts together.

## Alternatives considered

- **Flip `requires_warp_probe` for a one-port registration.** Rejected: port 854 measured `warp=off`
  (`ADR-0108`), so this would condemn a working tunnel and restart it forever.
- **Run only the WARP trace and use it for liveness too.** Rejected for the same reason.
- **Derive the colo from the endpoint address.** Rejected: the prefix-to-colo mapping is BGP state at
  one moment; the measurement that matters is what Cloudflare says after the tunnel is up.
- **Republish from the probe reports without updating the actor.** Rejected: the next pass would
  re-read the admission value and revert the row, which is exactly the bug.
