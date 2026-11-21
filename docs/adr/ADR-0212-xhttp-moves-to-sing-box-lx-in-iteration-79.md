# ADR-0212 — XHTTP moves to `sing-box-lx` in iteration 79

**Status:** Accepted and implemented (iteration 79).
**Date:** 2026-11-21
**Related:** `ADR-0210` (an Xray-required AUX is a sidecar with a hop; its "XHTTP stays on Xray"
alternative is superseded here), `ADR-0209` (the lx engine seam), `ADR-0015` (auxiliary-fallback
boundary), `ADR-0117` (a node that needs another engine is a loopback SOCKS sidecar).

---

## Context

Iteration 78 made Xray-required AUX nodes chainable and fixed the hop. The live sweep then exposed a
limit that is not about chaining at all: **Xray 26 refuses a VLESS outbound without TLS** —

```
infra/conf: failed to build outbound config with tag proxy
> vless without TLS or other encryption is prohibited unless the server address is a private IP or domain
```

The rows that hit it are VLESS + **XHTTP without TLS** (h2c), a common shape in subscription
catalogues. Across the live database copy: **1 026 XHTTP rows** — 447 with TLS, 271 with REALITY and
**284 without TLS** (281 of them currently carry a red `error`). The refusal is the engine's, not the
transport's: stock sing-box and `sing-box-lx` both allow VLESS without TLS.

`sing-box-lx` was evaluated against its source tree (`/Users/user/Dev/sing-box-lx`, pin
`1.14.4-lx.35`) and against its own `check`:

- XHTTP in all four modes (`auto`, `packet-up`, `stream-up`, `stream-one`), over TLS, REALITY or h2c;
- REALITY with the hybrid post-quantum key share that current Xray requires;
- VLESS `encryption`, ClientHello fragmentation, MASQUE, AWG 2.0/3.x;
- the uTLS preset list includes `chrome`, `firefox`, `safari`, `edge`, `ios`, `android`, `360`, `qq`,
  `random`, `randomized` — but **not** `unsafe`, `randomizednoalpn` or `hello*`;
- a first-class `chain` outbound, and the sing-box `detour` hop the sidecar layer already emits.

A failing no-TLS XHTTP spec was rendered as a plain sing-box `xhttp` outbound and
`sing-box-lx check -c` **accepted** it, where `xray run` had just refused it.

The maintainer's decision: **all XHTTP nodes move to lx**; nodes on other Xray-only features move
where lx can express them; existing rows keep their backend unless Xray cannot render them.

## Decision

**1. `required_backend()` returns `SingBoxLx` for every XHTTP transport**, for every protocol that
can carry one. `Xray` remains for the three fingerprints lx cannot express (`unsafe`,
`randomizednoalpn`, `hello*`) and for nothing else on the ordinary-node path.

**2. A second sidecar job renders a node on lx.** `SidecarJob` gains the ordinary-node lx variant, and
the renderer reuses the stock sing-box outbound builder with an XHTTP arm enabled. That keeps one
description of a VLESS/VMess/Trojan outbound for both engines instead of a second Xray-shaped
renderer. The chain hop is the existing `chain::set_detour`, so an lx AUX has the same lifecycle,
port, digest and sweep as every other sidecar.

**3. Per-row compatibility, migration only for rows Xray cannot render.**
- An existing `runtime_backend = 'xray'` row keeps Xray **if Xray can render it** (TLS/REALITY XHTTP,
  `unsafe` uTLS, vision-udp443). Its badge stays `*x`.
- An existing `xray` row whose spec Xray refuses is migrated to the backend the classifier names and
  its badge follows (`*lx` or no suffix). On the live catalogue this is exactly the no-TLS VLESS class:
  the measured refusal is `vless without TLS`, and the rows that carry it are XHTTP. A working row —
  TLS/REALITY XHTTP, `unsafe`, vision-udp443 — is never moved (`ADR-0213`).
- New imports are classified by the XHTTP rule above and therefore arrive as `*lx`.

This needs the sidecar decision to read the **stored** backend, not only `spec.required_backend()`:
otherwise a compatibility row would silently change engine. `sidecar_job_for` and
`ensure_sidecar_for` take the stored `required_backend` with the spec.

**4. A Primary on lx uses the control-layer bridge, like AWG.** An XHTTP Primary is started by
`ensure_sidecar_for` (`is_primary = true`) and reaches the plan as `synthetic_socks_spec`; the
coordinator's Xray-primary path is not extended. Existing Xray primaries keep the coordinator path.

**5. The badge names the engine.** `protocol_badge` appends `lx` for `SingBoxLx` and `x` for `Xray`
(iteration 79's badge work made the lx suffix two letters); no third suffix is invented.

## Consequences

- 281 red no-TLS rows can carry traffic after the migration; the remaining XHTTP rows keep the
  badge and engine they had.
- Two engines now serve ordinary nodes, so `tester.rs` must choose the engine from the sidecar job
  (the same decision the plan makes), not from `required_backend()` alone.
- `sing-box-lx` becomes load-bearing for the bulk of `*x` traffic. It is GPL-3.0-or-later and already
  shipped in the bundle; the risk is accepted by the maintainer with the compatibility row split.
- `unsafe`, `randomizednoalpn` and `hello*` keep Xray. The `edge`/`ios`/`android`/`360`/`qq`
  fingerprints carry no hybrid post-quantum share against Xray ≥ 26.9.8 — the fork documents the same
  boundary as Xray, so those nodes are moved for their transport, not for a fingerprint promise.
- The migration is data, not schema: `runtime_backend` already allows `sing_box_lx` (schema 25). It
  must be idempotent and must leave FK-enforced tables untouched.

## Implementation (iteration 79)

- `required_backend()` returns `SingBoxLx` for every XHTTP transport. Xray still answers for
  `xtls-rprx-vision-udp443` and for the three ClientHello names lx cannot express; those outrank the
  transport, so a node carrying both keeps Xray.
- `sidecar::lx::render` is the stock sing-box outbound builder with the XHTTP arm enabled, wrapped in
  a loopback SOCKS listener. `SidecarJob::Lx` names `sing-box-lx`, is admitted on its listener like
  the Xray AUX, and carries the same `detour` + `chain-hop` pair in chain mode.
- The stored backend is the engine (`ADR-0213`); schema 26 is the data repair for rows that cannot
  run. On the live copy it moved **281** rows and left **745** working XHTTP rows on Xray.
- Live proof: a no-TLS VLESS/XHTTP node served by **Xray 26.10.31** measured through the product's own
  `lx` renderer, sidecar, synthetic SOCKS bridge and tester — **available, 244 ms, no error**. The
  same config through a local `chain-in` answered **204**. `sing-box-lx check` accepts the rendered
  sidecar config; `xray run -test` refuses the equivalent client outbound.
- The WARP transports were assessed for the same move and are **not** part of this iteration; the
  mapping and live comparison are in the iteration-79 working document §4.

## Alternatives considered

- **Keep XHTTP on Xray and refuse no-TLS nodes.** That is the current state: 281 rows that neither
  the engine nor the product can run, with no explanation better than a red error.
- **Move all `*x` rows to lx including `unsafe`/`randomizednoalpn`/`hello*`.** lx has no preset for
  them; the move would silently change the ClientHello. Those rows stay on Xray.
- **Fallback at render time from Xray to lx.** A silent engine switch makes the badge and the log
  disagree with the process. The choice belongs in the stored backend and the classifier.
- **Wait for stock sing-box XHTTP.** Stock 1.14.4 has no XHTTP; the product already ships an lx
  binary for AWG, and the pinned fork is the engine the maintainer chose for these transports.
