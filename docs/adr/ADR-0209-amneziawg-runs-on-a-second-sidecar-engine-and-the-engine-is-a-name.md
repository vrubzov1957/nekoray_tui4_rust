# ADR-0209 — AmneziaWG runs on a second sidecar engine, and the engine is a name

**Status:** Accepted (iteration 78).
**Date:** 2026-11-21
**Related:** `ADR-0117` (a profile that needs another engine is reached through a loopback SOCKS
sidecar), `ADR-0113` (the plan dials SOCKS, never a protocol), `ADR-0203` (MASQUE rides the Xray
sidecar), `ADR-0207` (one WARP engine, and it is Xray), `ADR-0210` (an Xray-required AUX is a sidecar
with a hop), `ADR-0015` (a released product does not search `PATH` for a binary whose digest it did
not pin), `ADR-0031` (an engine with an unclear redistribution position is fetched, not bundled).

---

## Context

An AmneziaWG server does not speak plain WireGuard. The `.conf` carries parameters that change the
packet format itself: `Jc/Jmin/Jmax` (handshake junk), `S1…S4` (initiation/response padding),
`H1…H4` (header type numbers, as a value or a range), and in the 3.x generation `I1…I5` (a scripted
intro packet sequence), `HeaderProtectionKey` (header encryption), `ContentPaddingAddition`,
`RandomTrailers`, `DisableCookies` and the rekey/handshake timers. A peer that does not reproduce
those values either never completes a handshake or completes one that the server drops.

Before iteration 78 the product could not carry such a node at all:

- the importer refused any `.conf` whose `S` parameters were non-zero, because it was classifying
  "WireGuard with junk" (`Wgx`) rather than parsing a different protocol;
- `Wgx` renders Xray's `wireguard` outbound plus `streamSettings.finalmask`, which can send a fixed
  decoy chain — it has no field for header types, header encryption or per-datagram padding;
- stock `sing-box` 1.14.4 has no `wireguard` endpoint with those fields either (checked in the
  source tree, not only in the docs);
- Xray has no AmneziaWG transport, so "put it on the already-pinned Xray" was not available.

The maintainer asked for a second engine — `Leadaxe/sing-box-lx`, a downstream build of the same
`sing-box` — used **only** where stock `sing-box` and Xray both cannot go. It must sit beside the two
binaries the release already carries, and the product's architecture must not change: the plan's own
`sing-box` keeps the SOCKS listeners, routing, TUN and accounting; a node that needs another engine
is reached through a loopback SOCKS sidecar (`ADR-0117`).

Two live checks decided the shape (both repeatable, both recorded in the iteration working document):

- lx 1.14.4-lx.35 renders the real `tmp/amnezia_for_awg2.conf` parameters as a `wireguard` endpoint
  and carries traffic (`http=200` through its SOCKS listener);
- the same endpoint with `detour` pointed at a stock sing-box `chain-in` also carries traffic, and
  the base log shows a SOCKS5 UDP association — so AWG's UDP traversal works through the existing
  TCP-authenticated hop.

## Decision

**1. The engine is a name, not a WARP detail.** `WarpEngineKind` becomes
[`SidecarEngineKind`] `{ Xray, SingBoxLx }`. Each variant carries the three facts that must not
drift: the stored spelling (`"xray"`, `"sing_box_lx"`), the file name (`xray`, `sing-box-lx`) and
membership of `ALL`. The stored spelling of the existing variant is unchanged, so a `warp_profiles`
row, a snapshot and an incident record written by an older build still read correctly.

The type lives in `neko-domain::sidecar`, not in the runtime, because the badge, the store's
`runtime_backend` column, the importer's required-backend decision and the spawn all ask the same
question. Resolution (config path → environment → bundled `bin/`) remains I/O and lives in
`neko_runtime::sidecar::resolver`; rendering stays per engine.

**2. A node names the engine it needs.** `ProtocolKind::Awg`, `ServerSpec::Awg` and
`RequiredBackend::SingBoxLx` are added; `required_backend()` returns the new value for an AWG spec,
so nothing else in the pipeline has to learn the protocol. Migration `0025` widens
`servers.runtime_backend`'s CHECK to `('sing_box','xray','sing_box_lx')` and does **not** convert a
row: no existing node names the new engine, and an older build reading the same database still
understands every value it meets.

The badge follows the engine: `protocol_badge` appends `lx` for `SingBoxLx`, which makes an
AmneziaWG node read **`AWGlx`**. The rule is "the suffix names the engine", not "the suffix names
WireGuard": a future non-WG lx node reads `…lx` for the same reason. (The suffix was the single
letter `l` when this ADR was written; iteration 79 renamed it to `lx` — see the addendum below.)

**3. Obfuscation is stored verbatim.** `WgRange` keeps "a number or an inclusive `min-max` range" as
a validated canonical string (`"3-7"` has no numeric equivalent, and dropping half of it would be a
silent downgrade). `AwgObfuscation` keeps every field, including the `I1…I5` tag strings, which are
a small language (`<b 0x…>`, `<r N>`, `<t>`, `<c>`) that this product does not need to re-parse. One
parser (`neko-domain::wgconf`) validates the `.conf` grammar; one renderer projects it to JSON.

An AWG peer must be a **literal address**, refused at import and again at render: the sidecar dials
the peer before a tunnel exists, so a hostname would be resolved outside the tunnel and the tunnel
would then be built from whatever that resolution returned. `ErrorCode::InvalidArgument` names the
offending endpoint.

A `.vpn://` export is a **container list**, not one connection, and the two sides share neither a
file name nor a payload: a container may hold an Xray outbound or an AWG `last_config`, and the
3.1 client writes that `last_config` as a JSON string whose `config` member is the `wg-quick` text.
Selection is therefore by "which side has a client config", and classification of the selected
config is by its fields — `S`/`H`/3.x for AWG, everything else for vanilla WireGuard — never by the
container's name or the file's extension. A `wireguard://` link cannot carry those fields in a
standard form, so a link naming one is refused with a pointer to the `.conf`/`vpn://` import instead
of being silently de-obfuscated.

**4. One sidecar layer, moved out of `warp`.** The process owner (`process`), the engine-to-binary
resolver (`resolver`), the job vocabulary and the render dispatch (`SidecarJob`, `render`) move to
`neko_runtime::sidecar`; the WARP renderers stay in `warp`. The control actor keeps its public name
(`WarpEngineHandle`, `WarpEngineContext`, `WarpAcquire`): renaming it would touch six test
constructors and every call site for a cosmetic gain, and the actor's job is still "own the sidecar
process", whatever the job inside it is. What it starts is decided by `SidecarJob::engine()`, not by
a WARP branch.

This is the seam the maintainer asked for: a fourth engine is one `SidecarEngineKind` variant, one
renderer and one resolver entry. The actor, the per-node port policy, the `0600` config, the pid
identity, readiness, `SIGTERM`→kill and the orphan sweep do not change.

**5. The renderer is an lx plan, not an Xray outbound with more fields.** `sidecar::awg::render`
emits `endpoints[0]` (`type: "wireguard"`, `system: false`, mtu, addresses, private key, every AWG
field, one peer, `allowed_ips`, keepalive) plus a loopback SOCKS inbound and a `route.final` of
`direct`. In chain mode it adds `detour: "chain-hop"` to the endpoint and a `socks` outbound under
that tag pointing at the Primary's `chain-in`; without a hop the key and the outbound are absent and
the config is the ordinary one. The AWG endpoint is the only thing in the plan, which is why
`final` is `direct` rather than the endpoint.

**6. Missing or broken is a refusal, never a fallback.** A missing `sing-box-lx` answers
`ErrorCode::SidecarEngineUnavailable` and names the binary; it never downgrades to Xray or to plain
WireGuard, because a silent downgrade would be a tunnel that never comes up. A sidecar that starts
but carries nothing answers `ErrorCode::SidecarUnreachable` — the generic sibling of
`WarpUnreachable`, for the same reason the engine type was generalized. Only a WARP job is asked
WARP's own `warp=on` probe (`ADR-0154`); asking it of an AWG tunnel would condemn a working tunnel.

**7. Packaging treats it as a first-class engine.** `upstream/sing-box-lx.toml` pins
`v1.14.4-lx.35` for all five targets with the GitHub release API's own digests; `xtask sing-box-lx`
and `just sing-box-lx` fetch it; the bundle requires `bin/sing-box-lx`, both installers install and
export it as `NEKOTUI_SING_BOX_LX`, and the archive/bundle verifiers fail when it is missing. The
resolver's precedence is the same for every engine (config path, environment, bundled `bin/`), so a
machine that fetched it with `just upstreams` runs it without being told.

## Consequences

- An AmneziaWG `.conf` imports as a node, shows `AWGlx`, connects, and can be measured. Both the
  `.conf` grammar and the AmneziaVPN `vpn://` last-config path reach the same `ServerSpec::Awg`.
- The product ships **three** external engines. That is a real cost: three pins, three binaries in
  the archive, three "not found" messages. It is accepted only because the two established engines
  cannot express AWG, and the release already requires a download for its engines.
- The fork is GPL-3.0-or-later, like stock `sing-box`, and is fetched rather than built from source;
  `THIRD_PARTY_NOTICES` and `docs/upstream-pinning.md` record the pin and the licence, and
  `docs/adr/ADR-0015`'s rule (no `PATH` search for an unpinned binary) still holds.
- If `sing-box-lx` loses maintenance, the seam is a resolver entry plus a renderer: nothing in the
  actor, the plan compiler or the chain session protocol names the fork. An AWG node would fail with
  a named error in the meantime, not with a mystery tunnel.
- AWG is a UDP tunnel inside a chain that is TCP at the hop. It works (UDP `ASSOCIATE`), but it is
  the one place a sidecar's data path is not TCP end to end; a future hop that cannot carry UDP
  must refuse the chain rather than half-open it.
- `ChainBlock::XrayRequired` retires with this iteration (`ADR-0210`), so the chain table is again
  purely about protocols.

## Alternatives considered

- **Render AWG through Xray's `finalmask`.** Rejected: `finalmask` sends junk and a fixed decoy
  chain; it cannot express `S1…S4`, `H1…H4`, header encryption or per-datagram padding. The result
  would look like a valid config and never complete a handshake.
- **Move the plan itself, or all sidecars, to lx.** Rejected: that makes a third-party fork the
  accounting and routing path for ~1 700 nodes and every chain, for a feature only AWG needs.
- **Use `sing-box-lx` for every Xray-required node in chain mode.** Rejected on measurement
  (`ADR-0210`): Xray's own `dialerProxy` carries XHTTP, VLESS/REALITY and Vision, so moving ~1 000
  live rows to the fork would be a behavioural change with no chain benefit.
- **Build lx from source at install time.** Rejected for the same reason `ADR-0031` gives: the
  release bundles a pinned binary whose digest is checked, and a source build would need a Go
  toolchain on every user's machine.

## Addendum (iteration 79): the suffix is `lx`, and WARP's labels are exempt

Two clarifications from the badge work of iteration 79 (`ADR-0213`, `ADR-0214`). They change the
spelling of a badge and make the rule explicit; they do not change which engine runs a node.

**1. `lx`, not `l`.** The maintainer's request was that a row on the lx build ends with the engine's
name, as a row on Xray ends with `x`. The suffix is therefore the two letters `lx`: an AmneziaWG node
reads **`AWGlx`**, an ordinary XHTTP node on the fork reads **`VLESSlx`**, and the warning mark of
`ADR-0214` comes last — `VLESSlx!`. The protocol column is nine cells wide, which is exactly
`TROJANlx!`.

**2. The suffix is the *stored* backend, so it changes only when the stored value does.** This is
the rule `ADR-0213` makes possible: the badge is not a fresh classification of the URI. A row that
migration 26 moved from `xray` to `sing_box_lx` reads `lx` from the next list load; a row Xray can
still render keeps `x` even though the classifier now sends a new import of the same URI to lx. The
badge, the log line and the process therefore agree on one field, and a legacy database is repaired
once — by the migration — rather than reinterpreted at render time.

**3. WARP's labels are not protocols, so they are not suffixed.** `Wgx`, `Mx` and the read-only
legacy `Mu` (`ADR-0203`) are the product's names for **WireGuard through the Xray sidecar** and
**MASQUE through the Xray sidecar**: each label is already the pair "protocol + the one engine that
runs it". `SidecarJob::Warp` selects Xray by construction, and their `required_backend` is `SingBox`
only because no sidecar is selected from that field — so the stored value must never relabel them.
Appending the suffix would either print `WGxx` or claim an `lx` WARP path this build does not have;
the badge function leaves the three labels alone and the test pins both cases. `AWG` is the
counter-example: it names a protocol, its engine really is lx, and it becomes `AWGlx`.
