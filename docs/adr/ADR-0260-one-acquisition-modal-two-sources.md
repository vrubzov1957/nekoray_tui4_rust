# ADR-0260 — One acquisition modal, two sources

**Status:** Accepted (iteration 104)
**Date:** 2026-12-01
**Related:** `ADR-0104` (the `a` modal), `ADR-0117` (WARP is an ordinary group), `ADR-0154` (the
WARP endpoint probe), `ADR-0164` (the sidecar-bridge DoH path), `ADR-0254` (WARP is a product
feature), `docs/working/nekotui-rs-iteration-104-working.md`, `tmp/proton-vpn-generator-research.md`
(research, not a shipped document).

---

## Context

The `a` modal on the WARP group already answered one question: which Cloudflare device and which
measured endpoint become a node. ProtonVPN's free tier can produce a very similar node — an ordinary
WireGuard peer with an AmneziaWG 1.5 signature — but its facts come from a different place: a guest
account, a certificate, and the official catalogue, not a Cloudflare registration and a scan.

Putting Proton in a second modal, a second group or a second subscription would duplicate the one
thing the product already has: a place where WireGuard nodes live. Putting it in the *same code
path* as the WARP form would make the two providers share fields that only one of them owns, and
would keep the old falsehood that every `Wg` row is Cloudflare.

Three defects made the shape of the decision concrete:

- `is_warp_node` treated every `Wg`/`Masque` row as WARP, so a Proton or imported node told the user
  to wait for a Cloudflare subsystem that was never involved.
- An imported `.conf` lost its `Endpoint` port: the parser left `endpoint_ports` empty and the
  connect path copied only the host.
- `I` sent a `.conf` path to the JSON-backup reader, which accepts only `.json`.

## Decision

**The existing `a` modal gains a `Source` selector; the source decides the form, the node stays an
ordinary group row.**

1. `Source` is the panel's first row and the default is `WARP`, so an untouched panel is the old
   panel. `←`/`→` (or `[`/`]`) switch to `ProtonVPN (free)` without closing it.
2. The Proton half is a **horizontal** form over the account and the official catalogue:
   `Account`, `Via`, `Country`, `Server`, `Port`, `Create node`. It has no endpoint scanner and no
   measured-row list: the official catalogue already names the entry address, and a scan would be a
   second, worse source of truth.
3. `Enter` on `Account` is the one network action: it creates a guest account when there is none and
   refreshes an existing one otherwise, fetching the catalogue in the same request path. It never
   loops on a CAPTCHA.
4. Both sources write `servers` rows into the existing `warp_label=1` group. A Proton row carries
   `SourceKind::Proton` and `ImportFormat::ProtonWg` in its `SourceMeta`; that provenance, not the
   group, is what distinguishes it. No group, subscription or table is added.
5. Proton reuses the existing mechanisms that are provider-neutral: the sidecar bridge for the
   node's DNS path (`ADR-0164`), the `xray_wg` renderer, the `wgconf` grammar and the group writer.
   It does **not** reuse the Cloudflare endpoint scanner, whose addresses and probe answer for a
   provider Proton is not.
6. One `Via` SOCKS port carries both the account/certificate requests and the catalogue request, as
   `socks5h`, so the local resolver is not consulted. Direct is attempted only when `Via = —`; the
   fake-SNI bootstrap from the research is a later, additive path.
7. A node name is compact: `Proton <country> <server> (est. YYYY-MM-DD)`. Plan and connection limits
   stay in the panel's account summary, because they are identical for every node made from one
   account. The date is the certificate expiry — the one fact that says when the node stops working.
8. The sidecar notice names the **engine** (`WireGuard`, `MASQUE`, `AmneziaWG`, `mieru`), not a
   provider. `needs_sidecar` replaces `is_warp_node`.
9. **WARP is a service, not a protocol.** The transport is WireGuard (`Wg`); Cloudflare is one peer.
   The control layer identifies it from the peer key/registration (`WarpSecrets::is_cloudflare`) and
   reserves the WARP probe, the colo observation, the WARP error code and WARP wording for it. A
   Proton or imported server `.conf` is an ordinary WireGuard sidecar: its failure is
   `SidecarUnreachable`, its message names the endpoint and the route (`directly` / `through the
   chain`), and nothing asks a Cloudflare trace endpoint about it. `SidecarJob::Warp` keeps its
   historical name because it carries both WireGuard and MASQUE; it does not mean "Cloudflare".
10. **The Proton default is random, not the first row.** Selecting the Proton source and every
    catalogue fetch/refresh draw a random country and a random server inside it (`ProtonPanel`'s
    `randomize(seed)`), so installations that accept the default do not all point at one free
    endpoint. The panel stores indices and takes a seed rather than keeping a clock, so the choice
    is testable; an explicit arrow key still overrides it.

## Consequences

- **The WARP half is unchanged.** The source row is an addition at the top; no WARP key, renderer
  field or probe moved. An untouched `a` still creates the same device and node.
- **A Proton node is an ordinary row.** It appears in the same group, connects through the same
  sidecar, exports through the same renderer and dies with the same delete. Nothing downstream needs
  a Proton-specific branch.
- **The two providers stay separable in code.** `neko-control` owns the Proton decisions
  (create/refresh, cache TTL, which catalogue row, what name), `neko-runtime` owns the API and the
  account file, `neko-domain` owns the vocabulary. No provider-specific network code enters the TUI.
- **Provenance is stored, not inferred.** A future rule that applies to Proton only can read
  `source.source_kind`; it does not have to guess from the endpoint address or the group.
- **An imported and an acquired WireGuard node behave the same.** Both are `Wg` sidecars with a
  peer, a key and a decoy; both report a dead peer as unavailable, and neither is asked for a
  Cloudflare colo. Only the Cloudflare peer key/registration enters the WARP-specific paths, so the
  `warp_label` group stays a storage and acquisition surface rather than a claim about the peer.
- **The direct Proton path remains best-effort.** On a hostile network the user has to choose a
  working `Via` first. That is a known limitation, not a hidden fallback: the transport error says
  so and names the selector.
- **The `.conf` fixes are independent.** The port is preserved for every imported profile and the
  non-WARP fallback recovers old rows without changing WARP's multi-port probe behaviour.

## Alternatives rejected

- **A second group (`ProtonVPN`).** Duplicates the group writer, the connect path and the deletion
  rules for no user-visible gain; the user asked for Proton to appear where WARP nodes appear.
- **A separate modal.** Two modals for one question ("make me a WireGuard node") and a second place
  to keep the sidecar and group semantics consistent.
- **A Cloudflare-style endpoint scan for Proton.** The catalogue is authoritative and small; a scan
  would multiply requests and could pick an address the provider does not currently serve.
- **A boolean `is_warp`.** Rejected by the defect that motivated the change: the property that
  matters for the notice is "this node needs a sidecar", not "this node is WARP".
