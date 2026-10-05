# ADR-0079 — A WARP variant is a transport, not a host

**Status:** Accepted
**Date:** 2026-10-05
**Supersedes:** nothing. **Amends:** handbook §6.2's `WarpVariant` sketch **and** the argv formula in
§6.2 (`+ (H2 ⇒ "--http2")`) by the tunnel-family flags below; also closes the "open
decision" that `warp-w0-findings.md` §4 and iteration 23's report left on the table.
**Introduced by:** step W-2 of the zapret2 + WARP handbook
**Rule invoked:** §22.25 (an ADR is written in the step that introduces a decision, before code) and
§22.19 (the WARP port is computed, never configured).

---

## Context

Handbook §6.2 sketches the compile-time variant table as:

```rust
pub struct WarpVariant { pub id: &'static str, pub transport: WarpTransport, pub endpoint: &'static str, pub note: &'static str }
pub enum WarpTransport { H3, H2 }
```

and §2.2 W6 says the table holds "transport `h3`/`h2` × endpoint". W-0 read the pinned client's source
and established (`docs/architecture/warp-w0-findings.md` §4) that:

* both transports use **one and the same** SNI, `consumer-masque.cloudflareclient.com`, so a variant
  is not a distinct hostname;
* `--http2` selects TCP/HTTP-2 and its absence selects QUIC/HTTP-3;
* `config.SelectEndpointFromConfig` picks `endpoint_h2_v4` for the HTTP/2 transport and `endpoint_v4`
  for the HTTP/3 one, falling back to the client constant `162.159.198.2` when `endpoint_h2_v4` is
  empty.

W-1 then established (`ADR-0078` decision 1) that the account file holds `endpoint_v4` **and**
`endpoint_h2_v4` as two separate fields, and that `endpoint_h2_v4` is a *client constant written by
the client* while `endpoint_v4` is an *answer from the API* (`warp-w0-findings.md` §7.2).

## The decision

**A variant is the transport, and the transport names the account field to read.** The
`endpoint: &'static str` field does not exist. It is replaced by the pairing each transport already
implies:

```rust
pub struct WarpVariant { pub id: &'static str, pub transport: WarpTransport, pub note: &'static str }

impl WarpVariant {
    /// The account field this transport dials, or `None` when the account cannot supply it.
    pub fn endpoint_of<'a>(&self, account: &'a WarpAccount) -> Option<&'a str>;
}
```

`VARIANTS` stays the compile-time, ordered list it was always meant to be, but it now enumerates
transports (and, when the evidence justifies it, transport × address family), not hostnames.

## Why

1. **`&'static str` cannot be right.** `endpoint_v4` is a per-account answer from Cloudflare's
   registration response. A variant that pins an address as a `static` would either duplicate the
   account field (two sources of truth for one fact) or hardcode `162.159.198.2` and silently
   ignore the address the API actually handed out. Both are the class of bug this track exists to
   remove: an engine that starts, holds a queue, and connects to the wrong place while reporting no
   error.

2. **The transport is the only thing that actually varies.** W-0 measured one SNI for both
   transports. So the meaningful axis of choice is QUIC-over-UDP vs TCP-over-TLS, and that is what a
   user on a hostile network is choosing between: some networks drop UDP/443 outright, which is the
   entire reason the H2 path exists.

3. **It makes the empty-table rule survive.** W-0 says `VARIANTS` contains only variants that
   produced `warp=on` at least once, and no variant has been measured. With `endpoint` living in the
   account, a hypothetical future entry is `{id, transport}` — it cannot carry a stale address from
   the day it was written.

## Consequences

* **`warp up` on an empty `VARIANTS` returns `WarpUnreachable`** with a `detail` that says the table
  is empty because no variant has been measured, rather than trying one and reporting `warp=off`.
  This is a test, not a hope (gate G-8).
* **A variant whose endpoint the account does not carry is skipped, not defaulted.** An account with
  an empty `endpoint_h2_v4` cannot run the H2 variant even though upstream would fall back to its
  constant: W-1 already writes that constant, so an empty value here means the file is corrupt, and
  silently substituting an address would hide the corruption.
* **`WarpTransport` gains an `H3`/`H2` pair only.** IPv6 as a separate variant (`--ipv6`) stays out
  of MVP: it is a flag, not an endpoint, and the account's `endpoint_v6` is empty on hosts that
  cannot use it. Adding it later is additive.
* **`spec::render` becomes a pure function of `(account, variant, port)`** — which is what handbook
  §6.2 already claimed and what could not have been true while a variant carried an address of its
  own.
* **The argv carries `-F`/`-S` when the account has no address in that family, and refuses when it has
  neither.** Handbook §6.2 writes the launch as
  `["socks", "-b", "127.0.0.1", "-p", <port>, "-c", <config>] + (H2 ⇒ "--http2")`, and for an account
  with both tunnel addresses that is still exactly what is emitted. It was written before the engine
  was run with the file: `warp-w0-findings.md` §8.2 measures that `usque` parses `ipv4` **and** `ipv6`
  before it listens, so an empty one is a start-up exit (`Failed to parse IPv6 address:
  ParseAddr("")`) rather than a tunnel that quietly runs v4-only, and that `-F/--no-tunnel-ipv4` and
  `-S/--no-tunnel-ipv6` are the flags for it. The choice is to disable the missing family — measured
  to start — rather than to refuse an account the API may legitimately answer without an IPv6, and
  never to write an address the API did not give. Both flags are pinned by
  `a_family_the_account_cannot_supply_is_disabled_and_not_invented`, which also asserts the config
  still carries the account unchanged.

## Alternatives rejected

| Alternative | Why not |
|---|---|
| Keep `endpoint: &'static str`, fill it from `DEFAULT_ENDPOINT_H2_V4` | Duplicates the account field and re-introduces the "constant drifts from the API answer" defect that iteration 23 found (`warp-w0-findings.md` §7.2). |
| Drop the variant table entirely; always try H3 then H2 in code | The table is what makes "this variant worked, remember it in `warp_state.last_ok_variant`" expressible (handbook §7.2). Encoding the order in control flow makes the order unobservable and untestable. |
| Make variants user-editable (handbook §3.2 defers this) | Deferred explicitly. A user-entered endpoint with no validation is a silent dead tunnel. |