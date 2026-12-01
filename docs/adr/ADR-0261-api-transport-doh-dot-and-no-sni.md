# ADR-0261 — One API transport: DoH/DoT resolution and no-SNI TLS through the engine

**Status:** Accepted (iteration 105)
**Date:** 2026-12-01
**Related:** `ADR-0004` (Rust control plane, engine data plane), `ADR-0027` (engines are not
rewritten in Rust), `ADR-0050` (the probe uses the platform TLS stack), `ADR-0117` (the sidecar is a
loopback SOCKS boundary), `ADR-0203` (SNI is data, TLS is the engine's), `ADR-0164` (the sidecar
bridge's DoH path), `ADR-0260` (the acquisition modal and the Proton `Via`), `ADR-0004`'s implementation
handbook §25.1, `tmp/proton-api-transport-assessment.md` (the deferred assessment this implements).

---

## Context

Iteration 104 made ProtonVPN acquisition work, but only through a `Via`: Proton's API host
(`vpn-api.proton.me`) is cut by SNI on the reference network, and the product's answer at the time was
"connect a node first, then use its loopback SOCKS". That is a real limitation: the acquisition modal
exists to make the first node, and asking the user to have one already is a bootstrap problem.

The deferred assessment measured the direct alternative:

- **DoH alone does not help.** It fixes a poisoned resolver, not a cut SNI. The reference network
  answers `SERVFAIL` from Cloudflare's DoH for `proton.me`, `NOERROR` from Google and Quad9, and the
  direct TLS still times out with a normal SNI.
- **True no-SNI works.** Xray's `freedom` outbound with `streamSettings.tls`,
  `verifyPeerCertByName: "vpn-api.proton.me"` and **no** `serverName` sends `SNI=None`, still verifies
  the certificate by name, and the real API answered `GET /vpn/v2` with `401` and
  `POST /auth/v4/sessions` with `Code 1000`. A wrong `verifyPeerCertByName` failed the handshake, so
  this is not an insecure shortcut.
- **Cloudflare is a different question.** Its registration works directly and is measured. It should
  share the mechanism so a future network can switch the same knobs on, but it must not change
  behaviour today.

Two other API consumers are plausible (another provider, a future subscription fetch), so a
Proton-only bootstrap would be a second implementation waiting to happen.

## Decision

**One provider-neutral transport module resolves an API host over DoH/DoT and, when asked, reaches it
through the existing engine with the TLS shape the caller selected.**

1. **The module is `neko_runtime::api_transport`.** It exposes `Manipulation`
   (`None` / `NoSni` / `FakeSni(name)`), `TransportSpec`, `TransportSettings`, `ApiTarget` and
   `ApiRoute`. Callers consume a base URL, an optional `Host` header and an optional proxy; they do
   not know how the route was built.
2. **DNS is resolved in Rust, over IP-literal providers.** Three DoH providers
   (`cloudflare-dns.com`/`1.1.1.1`, `dns.google`/`8.8.8.8`, `dns.quad9.net`/`9.9.9.9`) are tried in
   order, then the same three over DoT (port 853). The first `NOERROR` answer with an `A` record wins;
   every failure is named. The local resolver is never consulted. DoT is a length-prefixed DNS message
   on a TLS stream, so `native_tls`/`tokio-native-tls` carry it — both were already in the graph
   through `reqwest`'s `native-tls` feature (`ADR-0050` chose that stack).
3. **TLS is the engine's job.** For `NoSni`, the module starts an ephemeral Xray with a loopback SOCKS
   inbounds and a `freedom` TLS outbound: `verifyPeerCertByName: <host>`, no `serverName`,
   `alpn: ["http/1.1"]`. The request is made as `http://<resolved ip>:443` with `Host: <host>` through
   that SOCKS. This is exactly the measured config, and it keeps the rule "Rust does not implement
   proxy transports" (`ADR-0004`, handbook §25.1).
4. **Fake-SNI exists as a reserve, not a default.** `Manipulation::FakeSni(name)` sets `serverName`
   while keeping `verifyPeerCertByName`. True no-SNI measured working and is not domain fronting;
   fake-SNI is closer to it, so the product does not turn it on.
5. **One ephemeral engine per acquire, not per request.** `ApiTarget` owns the process; a Proton
   acquire starts it once and reuses it for the account, the certificate and the catalogue.
   `shutdown()` stops it on every result path; `Drop` is a best-effort second net.
6. **A `via` always wins over manipulation.** A selected `Via` is already an encrypted tunnel, so the
   local network never sees the target SNI. Chaining the ephemeral Xray through that tunnel would add
   a process and a hop for no measured benefit, and it would give a working path a new way to fail.
   The route is recorded as `Via`, not inferred at the call site. If a provider's **exit** ever cuts
   the SNI, the change is a `dialerProxy` from the ephemeral Xray to the `via`; it is not a redesign.
7. **Proton uses `NoSni` on the direct path.** `Via = —` means "no node yet", and that is exactly the
   bootstrap case. `Via` selected keeps iteration 104's behaviour. `NEKOTUI_PROTON_API_NO_SNI=0`
   turns the direct manipulation off for a support run; it does not affect the `Via` path.
8. **Cloudflare uses `Manipulation::None` today.** Registration still sends the ordinary HTTPS request
   (or its `--via`) — byte-for-byte the measured path. The switch is
   `NEKOTUI_WARP_API_NO_SNI=1`, which hands the same transport `NoSni` plus the Xray path. The value is
   the flag; a second registration implementation is not.
9. **Failures are named at the layer that failed.** "Cannot resolve over DoH or DoT" lists the
   providers; "cannot reach the Proton API" includes the route; a missing Xray for a manipulated route
   is `SidecarEngineUnavailable` with the `Via` selector as the remedy. The sidecar's own start error is
   re-worded so a Proton failure does not say "WARP sidecar".

## Consequences

- **The direct Proton path works without a node.** An installation with no connected node can create
  its first Proton node on a network that cuts the Proton SNI, provided Xray is present (the bundle
  carries it) and at least one DoH/DoT provider answers.
- **Cloudflare is not changed.** Its tests still answer from a loopback server over plain HTTP, its
  `--via` still applies, and no request differs in the default configuration. The switch is the only
  new surface, and it is off.
- **No new network stack for no-SNI.** The TLS-without-SNI implementation remains Xray's. DoT adds
  direct use of `native-tls`, which `reqwest` already links; `Cargo.lock` gained no new crate.
- **The mechanism is reusable.** A future provider calls `ApiTarget::prepare` with the host, port and
  manipulation it wants. The caller supplies the Xray binary and a runtime root; nothing in the module
  knows Proton or Cloudflare.
- **Lifecycle is bounded.** The config lives under `runtime_dir/api-transport/attempt-<uuid>`, is
  written `0600`, and is removed on stop. The ephemeral process is not a Primary, is not in any plan,
  and is not visible to TUN routing or the chain compiler.
- **TUN and another VPN are not changed.** The module changes no route, DNS setting, firewall rule or
  VPN configuration. Loopback SOCKS is not captured by TUN; the outbound TCP follows the current
  default route, so a working full tunnel helps and a dead one times out. The error suggests `Via`
  rather than pretending the transport failed for a Proton reason (`assessment §10`).
- **DoH/DoT availability is now part of the direct path's contract.** If every provider is blocked, the
  error says DNS is unavailable; it does not blame Proton. That is a deliberate diagnostic split.

## Alternatives rejected

- **A native Rust TLS/HTTP client with no SNI.** It would duplicate the engine, add a new sensitive
  network layer, and violate the control-plane/data-plane rule for the same result. The assessment
  estimated more code and more risk than the engine path.
- **A helper binary.** Another artifact to build, sign and package, another control plane, and secrets
  crossing a process boundary. It solves a problem this workspace does not have while Xray is bundled.
- **sing-box `disable_sni`.** Measured: `direct` has no TLS, and `naive`/`http` are proxy protocols, not
  a raw origin client. It would need an engine patch.
- **A `noSNI` pseudo-entry in `Via`.** `Via` is a real listening port (`Option<u16>`); a pseudo-entry
  would spread an enum through the TUI, API, control and WARP form for a behaviour that can be
  automatic when `Via` is empty.
- **Manipulation through a `via`.** Unnecessary for the current providers (the tunnel already hides the
  SNI) and one more process/hop to break a working path.
- **Enabling Cloudflare manipulation now.** No measured need; the direct path works. The switch is
  enough.
