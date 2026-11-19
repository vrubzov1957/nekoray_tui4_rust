# ADR-0099 — a transport chooses the engine, and the engine is a property of a profile

**Status:** **Superseded** by `ADR-0203` (MASQUE moves to the Xray sidecar) and `ADR-0207` (the
second engine is removed). It was Accepted while the product ran two binaries.
**Date:** 2026-10-08
**Introduced by:** iteration 35. The user asked to «оживить WARP» and reported that the current
implementation «блоуируется провайдером dpi туннель, не верно устаналиваем». `docs/architecture/warp-w0-findings.md`
§9–§11 measured that the MASQUE path (`usque`, HTTP/3 and HTTP/2) does not tunnel on the target network,
and iteration 35's WG-0 (§12 there) measured that the WireGuard path through the already-bundled Xray does.
**Rules invoked:** §22.18 (the interface may not claim a state the subsystem is not in), §22.22 (WARP is a
sidecar; `ADR-0080`), `ADR-0078` (the WARP account and its registration), `ADR-0083` (the variant table),
`ADR-0084` (the subsystem behind a default-off feature).

---

## Context

Until this iteration WARP had exactly one transport and one engine bound together in the type of its
account: `WarpAccount` is `usque`'s ten-field document, and `WarpVariant` is a MASQUE transport (`h3`,
`h2`). The handler, the snapshot, the probe and the incident table all named a *variant* and understood it
to be a transport.

Two facts broke that model:

* **Cloudflare stores one key type per device.** The registration API takes a `curve25519`/`wireguard`
  device or a `secp256r1`/`masque` device, and `usque`'s enrolment *replaces* the first with the second
  (`ADR-0078` decision 2). So the transport is fixed when the device is registered, not when the tunnel
  is started. A fallback from MASQUE to WireGuard is not a retry; it is a second registration.
* **The two transports are carried by two different programs.** MASQUE is `usque`; WireGuard is Xray with
  the release's `finalmask` noise. Neither is fetched at run time — both are already shipped — but the
  binary to spawn depends on the transport.

The superseded framing (`handbook §22.22`: «the engine is `usque`») therefore conflated three axes: how a
profile was obtained, what its tunnel speaks, and which program runs it.

## Decision

1. **The transport is a property of the registration** (`WarpTunnelKind`: `WireGuard` or `Masque`).
   Creating a profile of a transport registers a device of that transport; having both transports means two
   profiles.
2. **The engine is derived from the transport** (`WarpTunnelKind::engine`), never typed in by a caller and
   never stored independently. `WireGuard → Xray`, `Masque → Usque`. A profile whose engine cannot speak
   its transport is unrepresentable.
3. **A profile is an entity** (`ADR-0100`), and its secrets materialise as `WarpSecrets::{Masque, WireGuard}`.
   The launcher renders from `WarpSecrets`, not from a global account, so the engine a run needs is decided
   before a binary is looked for.
4. **The sidecar is chosen per run.** `WarpEngineContext` resolves both binaries (`UsqueResolver`,
   `XrayResolver`); `Actor::binary(engine)` returns the one the profile needs. The legacy single
   `account.json` materialises into a MASQUE profile so older installs keep working.
5. **`singbox_ext`** (the opt-in AmneziaWG engine the supplement defers) is named in the vocabulary but not
   shipped; see `ADR-0103`.

## Consequences

* The snapshot's attempt labels are now engine-agnostic strings: `h3`/`h2` for MASQUE (unchanged, so an
  existing `warp_state.last_ok_variant` keeps meaning what it meant) and `wg:<address>:<port>` for
  WireGuard.
* `doctor` and the engine-availability pre-check consult the profile's transport: a WireGuard profile does
  not require `usque`, and a missing `xray` is named when the WireGuard profile is started.
* `WarpService::prerequisites` calls `TunnelEngine::engine_available()` only for the MASQUE case; the
  WireGuard binary is resolved by the actor, which reports `WarpEngineUnavailable` with the binary's name.
* A new engine can be added without changing the snapshot, the probe or the incident table — the label is
  already opaque to them — provided the transport→engine mapping is extended in one place.
