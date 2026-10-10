# ADR-0131 — a chained AUX resolves no name of its own

**Status:** Accepted (implemented in iteration 43, verified in iteration 44)
**Date:** 2026-10-10
**Numbering:** the chain handbook reserves ADR-0124…0133 for chain decisions; this is the ADR-0131
the handbook names for `CD-08`.
**Introduced by:** the chain implementation handbook §4.4 and §4.5.

---

## Context

An AUX's outbound names its server (`"server": "example.net"`). sing-box resolves that name **before**
it dials, and the resolution happens on the machine's own resolver unless the dialer is told
otherwise — so an AUX whose traffic is chained would still ask the local DNS who `example.net` is.
The destination sees the Primary's address; the local resolver sees every server the user connects
to. That is a leak the mode exists to prevent, and it is invisible in the connection's own logs
because the connection does work.

The same leak exists in **ordinary** mode (`R5` in the chain handbook). It is deliberately left in
place until after 0.2.0, because removing it changes every existing configuration and the change is
not what chain mode is for.

## Decision

1. Chain-mode configs remove `domain_resolver` from the proxy outbound. The **value** is not
   changed, the **key** is removed (`strip_domain_resolver`). A key that is absent cannot be
   consulted by accident.
2. Non-chain configs are not passed through that function. `CD-08`'s second sentence is the
   contract: the ordinary DNS leak stays until a separate change removes it.
3. It is one function in `neko-runtime/src/chain.rs`, and `scripts/verify-static.py` enforces that
   the chain builders never *write* the key — the only permitted mention in the builder half of that
   module is the removal itself, and a second check fails if the removal disappears.
4. Gate `S1` measures both halves on the pin: sing-box 1.14.3 accepts the AUX config **with** the key
   and **without** it. The removal is therefore a policy choice, not a schema requirement — which is
   what makes the handbook's `S1` fallback ("set the resolver to one reachable through the hop")
   unnecessary rather than merely untaken.

## Consequences

- A chained AUX's server name is resolved by the Primary, or not at all. Nothing on the local
  resolver learns it.
- The handbook's `S1` fallback is not used, so no chain-reachable resolver is configured and no DNS
  traffic is added to the hop.
- The static check is textual and coarse: it can see that the builder does not write the key, not
  that the emitted JSON lacks it. The unit tests in `neko-runtime/src/chain.rs` and `S1` are the
  evidence; the static check is the guard that keeps a future edit from quietly re-adding it.
- The second half of `S1` — zero queries on `udp/53` — needs a packet capture on a live run and is
  recorded as `not-run`. Until it runs, the *mechanism* is confirmed and the *absence of queries* is
  inferred from it.

## Alternatives rejected

- **Set `domain_resolver` to a resolver reachable through the hop.** That is the handbook's `S1`
  fallback, and it is only needed if `check` requires a resolver. It does not, so this would add a
  DNS round trip through the chain to solve a problem that does not exist.
- **Leave the key and rely on `detour` suppressing the lookup.** `detour` is what the mechanism is
  built on, and the handbook's reading of `common/dialer/dialer.go` says the lookup is skipped only
  when the resolver is absent or is itself on the detour. Trusting a condition that has to be read
  from a source snapshot is weaker than removing the key.
- **Fix the ordinary-mode leak in the same release.** It changes every existing configuration and is
  unrelated to the mode being added. Deferred by `CD-08` and listed in the handbook §15.2.
