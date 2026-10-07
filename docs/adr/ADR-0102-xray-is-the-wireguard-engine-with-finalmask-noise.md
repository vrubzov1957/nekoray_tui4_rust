# ADR-0102 — Xray is the WireGuard engine, with `finalmask` noise and `noKernelTun`

**Status:** Accepted
**Date:** 2026-10-08
**Introduced by:** iteration 35. The WG-0 measurement (`docs/architecture/warp-w0-findings.md` §12) found
that the bundled Xray 26.3.27 carries WireGuard WARP to `warp=on` on the blocked egress **only** when the
decoy recipe is present, and that two details of the config are load-bearing.
**Rules invoked:** `ADR-0015` (the product's own Xray owns routing table `10230`), `ADR-0080` (the sidecar
has a pid file, not a process-name search), `ADR-0088` (an exit is identified by what it runs), `ADR-0099`
(the engine is a property of the transport).

---

## Context

Xray's own documentation for the `wireguard` outbound says `streamSettings` is not supported there. It is,
on the pinned version, and the release notes themselves call WireGuard + Finalmask the stronger WG masking
path. The measurement:

| config | masked | result |
|---|---|---|
| `XrayWARP_11.json` (2025 style, `dialerProxy` + `freedom.noises`) + `noKernelTun` | yes | 8/8 `warp=on`, 0.30–0.42 s |
| the same, mask removed | no | 0/8, hard hang at the 10 s budget |
| our `finalmask` render of `WARP4501618.conf` | yes | 8/8, 0.21–0.36 s |
| `finalmask` with an **empty** noise list | no | 0/8 |

Two further facts: `finalmask.packet` is **base64**, not hex (hex is rejected with `illegal base64 data`),
and `noKernelTun: true` is required because the product's own Xray outbound already owns routing table
`10230` (`ADR-0015`) — the second process loses the table and disturbs the first.

## Decision

1. **Xray is the WireGuard engine**, pinned 26.3.27 (`upstream/xray.toml`). No new binary is shipped for
   T1. `sing-box-extended` remains opt-in and deferred (`ADR-0103`).
2. **The renderer emits `streamSettings.finalmask.udp[noise]`** from the profile's decoy recipe: the `I`
   chain as `packet` entries (base64) followed by `Jc × rand(Jmin–Jmax)`. A recipe that is effectively
   empty is **refused**, not rendered as an empty `noise` list — measured, an empty list tunnels as badly
   as no `finalmask` at all.
3. **`noKernelTun: true` is always emitted** and is not a variant axis. Without it the sidecar would fight
   the product's own Xray for the routing table.
4. **The endpoint must be a literal `IP:port`.** A host name is refused by the renderer, citing the pool,
   before a process is started. `engage.cloudflareclient.com` is the measured blocked name.
5. **The pid file is per role** (`warp_run_pid_file`), so the orphan sweep distinguishes the WARP Xray from
   the product's own Xray by pid, never by process name (`ADR-0088`).
6. **A version allowlist** for WireGuard: Xray `26.3.27`. A different version is reported by `doctor`; the
   `dialerProxy` + `freedom.noises` fallback (the 2025 style, measured working) is documented but not the
   default.

## Consequences

* A WireGuard profile works with zero new downloads: the engine is already in the release bundle.
* The hand-written `noKernelTun` and base64 details are the difference between "works" and "hangs for the
  whole probe budget", so they are asserted by golden render tests and must be re-measured whenever the
  Xray pin moves.
* The renderer's refusal of a host-name endpoint means an imported `.conf` that named one gets a pool
  address and a note, rather than a tunnel that silently dials a blocked name.
