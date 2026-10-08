# ADR-0101 — a WireGuard registration keeps its own X25519 key

**Status:** Accepted
**Date:** 2026-10-08
**Introduced by:** iteration 35. The WireGuard path was the one measured to tunnel on the target network
(`docs/architecture/warp-w0-findings.md` §12); it needed a registration that produces a device the product
can actually connect, which the MASQUE enrolment does not.
**Rules invoked:** `ADR-0078` decisions 2–5 (the registration client, the key encoding, the account file),
`ADR-0099` (the transport is a property of the registration), supplement C5/C8 (a new dependency decision;
the TOS gate is on our registration only).

---

## Context

`ADR-0078` decision 3 recorded that the step-1 WireGuard key could be **32 random bytes**, because the
pinned client immediately replaced it in step 2 with a P-256 key and never used it as a curve scalar. That
reasoning is sound for a MASQUE device and does not transfer to a WireGuard one: for a WireGuard device the
private key **is** the scalar, Cloudflare hands back the peer for the public half it was sent, and a secret
that does not match that public half is a tunnel that handshakes to nothing.

The registered answer also has a shape the MASQUE path never saw: measured on the blocked egress, `POST
/v0a4471/reg` with a real X25519 key answers `200` with the device **at the root** (no
`{"success":…,"result":…}` wrapper), `config.interface.addresses` is an object `{v4,v6}` without prefix
lengths, `config.peers[0].endpoint.v4` is an address with a placeholder port of `0`, the real ports are in
`endpoint.ports`, and `endpoint.host` is `engage.cloudflareclient.com` — the name measured blocked on that
network and never to be dialled.

## Decision

1. **The WireGuard registration stops after step 1.** No `PATCH`, no key replacement: the device keeps the
   X25519 key this product generated. `tunnel_type` stays `wireguard`, `key_type` stays `curve25519`.
2. **The key is real.** `register_wg` generates a `StaticSecret` from the workspace's `rand` and sends the
   base64 of its `PublicKey`; the private half is stored (base64 of the 32-byte scalar) in the profile's
   secrets file. New dependency: `x25519-dalek` 2.0.1, `default-features = false`,
   `features = ["static_secrets", "zeroize"]` — `getrandom` stays off because the seed comes from the
   existing `rand`, which keeps `ADR-0078` decision 3's promise that this subsystem adds no second
   `rand_core`.
3. **The answer is parsed without an unwrapping heuristic.** An answer with a wrapper is not a device and is
   reported as such. `client_id` becomes `reserved` **only** when it decodes to exactly three bytes; a value
   of another length is dropped rather than truncated.
4. **The endpoint is an address, never the name.** `register_wg` returns the address from `endpoint.v4`
   (Cloudflare's `endpoint.host` is read only to be *reported* as replaced), and it returns a
   `WgRegistration { account, endpoint, notes }` so the caller can record that replacement.

   > **Amended by `ADR-0108` (iteration 37).** The address this decision returns is *one draw from the same
   > pool* the sweep draws from, not a privileged endpoint — measured, and the reason the sweep is bounded
   > rather than exhaustive. The address still comes from `endpoint.v4` and is still never the name; what
   > `ADR-0108` adds is that the sweep is not `this address × every advertised port`, because the port is
   > nearly constant across registrations (50 once, 4 twice) and the address is what varies.

5. **The TOS gate is on our registration.** `register_wg` refuses without `--accept-tos`, before any request.
   Adding a profile writes `warp_state.tos_accepted_at`, which is what `prerequisites` reads.

## Consequences

* A generated WireGuard profile is a real, connectable device: its key matches the peer, its address is a
  literal, and its ports come from the registration.
* The MASQUE path (`register`, two steps) is unchanged, and the legacy `account.json` it wrote stays valid.
* An imported `.conf` has no device here: it carries `third_party_key = true` and an empty
  `access_token`, so it can never be re-registered or deleted server-side. The interface says so.
* The dependency addition is deliberate and recorded: the alternative (hand-rolled X25519) is a
  cryptographically sensitive re-implementation for no benefit, and `x25519-dalek` is the same `curve25519`
  family already pulled in by `p256`'s ecosystem.
