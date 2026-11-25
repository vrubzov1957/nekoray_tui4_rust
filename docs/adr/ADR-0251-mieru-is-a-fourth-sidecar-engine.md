# ADR-0251: `mieru` is a fourth sidecar engine, and its links are decoded locally

**Status:** accepted
**Date:** 2026-11-25
**Iteration:** 98

## Context

**The request.** Add the `mieru` protocol. The design brief is `tmp/mieru-integration-design-ru.md`;
the pinned upstream source is `/Users/user/Dev/mieru` at `v3.40.0` (`9812207`), where `mieru` is the
client and `mita` is the server.

**What the existing graph can carry.** `sing-box` (stock and `sing-box-lx`) and Xray have no `mieru`
inbound or outbound. The protocol's transport, its cipher and its traffic-pattern padding are
implemented by the upstream client itself, and upstream publishes a single static binary per
platform. Re-implementing any of that in Rust would be a new protocol implementation with its own
interoperability risk, and the brief's §0 explicitly rejects it.

**What the product already knows how to do.** Three sidecars are already owned this way: a bridge
node is a loopback SOCKS5 dial to a process the coordinator starts, and the plan, the readiness
probe, the pid record, the sweep and the UI all read that shape. WARP, AmneziaWG and `sing-box-lx`
ride it.

## Decision

**1. `mieru` is one more sidecar engine, not a protocol renderer.**

The plan gains `RequiredBackend::Mieru` / `SidecarEngineKind::Mieru`, and a `mieru` node is a
loopback SOCKS5 bridge exactly like a WARP node. `crates/neko-runtime/src/sidecar/mieru.rs` renders
the client's JSON `ClientConfig` and launches `mieru run`; the coordinator owns the process with the
same readiness probe, `0600` pid record and orphan sweep as every other sidecar.

**2. The client is driven by environment, and its stdout is captured.**

`mieru` reads `MIERU_CONFIG_JSON_FILE` and has no `-c`. `SidecarLaunch` therefore gained `env` and
`capture_stdout`. Before the launch's variables are applied the process owner clears both
`MIERU_CONFIG_FILE` (the protobuf path, which upstream checks *first*) and
`MIERU_CONFIG_JSON_FILE`, so an inherited value cannot win over the file this run wrote. `mieru`
writes `FATAL` and its `[metrics]` lines to stdout; those are drained into the sidecar's own
`engine.log` and, redacted, into tracing. Every other engine logs to stderr.

**3. `mieru://` and `mierus://` are decoded locally, never by running the binary.**

`mieru://` is an opaque base64 protobuf `ClientConfig`, and a `mierus://` link may carry a protobuf
`TrafficPattern`. A small wire-format reader in `neko-import` and `neko-domain` reads those fields.
The obvious alternative — `mieru explain` — would put the profile's password in the process list of
the user's machine, which is the brief's residual risk and is not acceptable for an import path.

**4. A `mieru` bridge forwards destination names; it is not pre-resolved.**

`ADR-0164` requires a WireGuard/MASQUE bridge to be handed an **address**, because Xray resolves a
name on the local resolver before the packet enters the tunnel. `mieru` hands the destination name to
`mita`, which resolves it on the far side. The compiler therefore takes a second list,
`name_forwarding_sidecars`, and emits no `action:"resolve"` rule for a member on it. Resolving here
would lose the remote resolver's geo/split-DNS and add a DoH round trip the protocol does not need.
The WARP/AWG arm is unchanged.

**5. The binary is pinned and redistributed like the others.**

`upstream/mieru.toml` pins the per-target archive by the GitHub release API's own SHA-256 digest;
`just mieru` / `xtask mieru` fetch and verify it, and the bundle carries `bin/mieru`. The licence is
GPL-3.0 (`LICENSES/mieru.txt`, `THIRD_PARTY_NOTICES`). The resolver looks for the bundled file, then
`NEKOTUI_MIERU`, and reports `SidecarEngineUnavailable` with the same sentence as the other engines.

**6. A stored row can name the engine.**

Migration `0036` widens `servers.runtime_backend` to admit `mieru`. The rebuild restates every column
added after `0025` — the encryption bit, the four WARP test-degree columns and `colo` — because a
`CREATE TABLE … SELECT` that forgot one would upgrade the database and silently drop user data. No
row is converted: the step only widens what is legal.

## Alternatives

- **A native Rust implementation of the protocol.** Rejected by the brief and by the risk profile: it
  is a new transport, cipher and padding scheme whose only test would be interoperability with
  `mita`, while the upstream client is already the reference.
- **Run `mieru explain` to decode a link.** It is the shortest path, and it leaks the password into
  `ps` while the child runs. The protobuf fields needed here are a handful of varints and
  length-delimited strings.
- **Pre-resolve like WARP.** It works, but it defeats a documented property of the protocol and adds
  a lookup the remote side already performs. The compiler already had the shape of the exception
  (`sidecar_nodes` versus the new list); only the list was missing.
- **An `httpProxyPort` or a UDP setting in the rendered config.** The brief records both as
  unsupported for this integration; the sidecar is a SOCKS5 dial, and TUN's UDP path is not part of
  this iteration.

## Consequences

- One more engine in the resolver, the badge, the details panel, the import/export path and the
  bundle. A `mieru` node behaves like any other sidecar-backed node in the plan.
- The process owner has an environment channel and a stdout drain it did not have before. Both are
  inert for the engines that do not use them.
- The compiler has a named exception to `ADR-0164`. A future sidecar that forwards names adds itself
  to the same list instead of growing a second special case.
- A protobuf reader now exists in the import path. It is deliberately narrow: unknown fields are
  skipped, and a link that does not parse is refused rather than guessed.
