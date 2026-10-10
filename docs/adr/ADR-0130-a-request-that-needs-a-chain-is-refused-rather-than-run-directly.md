# ADR-0130 — a request that needs a chain is refused rather than run directly

**Status:** Accepted (implemented in iteration 44)
**Date:** 2026-10-10
**Numbering:** the chain handbook reserves ADR-0124…0133 for chain decisions; this is the ADR-0130
the handbook names for `CD-12` and handbook §8.2.
**Introduced by:** the chain implementation handbook §5.2, §8.1, and gate `S5`.

---

## Context

Chain mode exists to put a second server between the user and the destination. The one outcome the
user switched it on to prevent is the traffic leaving from their own address — and that is exactly
the outcome a fallback produces. So there are two places where "it broke" could silently become
"it works, from the wrong place":

1. **The engine's routing.** When the hop or the Primary's own proxy is dead, does sing-box send the
   request out of the local interface instead of failing it? If it does, no amount of application
   code can put the address back in the box.
2. **The application's decisions.** An AUX connect or a measurement that needs an applied chain and
   finds none must refuse. Running the node directly would be a successful operation with the wrong
   meaning.

The handbook calls the second half a release blocker and names gate `S5` for the first.

## Decision

1. A new code, `ErrorCode::ChainRequiresPrimary`. An AUX connection or a node measurement that
   requires an applied chain is refused with it; it is never satisfied by running the node directly.
   The message tells the user to connect the primary first and names none of the machinery (`R15`).
2. The code maps to HTTP `409 Conflict` (`neko-api/src/server.rs`), not to the catch-all `500`. The
   request is well formed and the runtime is in a state that cannot serve it — the same family as
   `RuntimeConflict` and `PortBusy`. A `500` would tell a client to retry a decision only the user
   can change.
3. **The engine's half is measured, not assumed.** Gate `S5` passes on the pin: with `chain-in`
   routed to a `proxy` outbound pointing at a closed port and `direct` still declared, a request
   through `chain-in` **fails** and the engine stays alive. sing-box 1.14.3 does not fall back.
   The measurement carries two controls, because a test that cannot fail for the wrong reason is not
   evidence: a plain SOCKS inbound routed to `direct` must succeed, and the same `chain-in` must
   succeed when `proxy` is replaced by a working `direct` outbound — which is what proves the
   credentials are accepted and the rule sends the traffic where it says.
4. `scripts/verify-static.py` refuses a `tracing` call that names a password, so the refusal path
   cannot log the credential it is protecting.

## Consequences

- The refusal is visible: the user sees "connect the primary first" rather than a connection that
  works from the wrong address. That is the whole point of the mode.
- `S5`'s answer is a property of **sing-box 1.14.3**, so it is re-measured on every pin upgrade
  (`R13`, handbook §14.3). The command is the same one; no new work.
- The application-level half of `S5` — an AUX whose hop is dead — cannot be measured before PR A
  exists, because there is no AUX in a chain yet. What is measured now is the layer that carries the
  traffic, which is the layer a fallback would have to come from.
- `ChainRequiresPrimary` is defined before anything produces it. That is deliberate: it is named in
  the handbook's error table, and adding it now means the PR that first refuses something does not
  also have to decide what the refusal is called.

## Alternatives rejected

- **Enforce fail-closed only in the application.** The application can refuse to *start* an AUX, but
  once a chain is applied and its hop dies, what happens to the packets is the engine's decision.
  Both layers are needed, and only one of them can be tested today.
- **Assume the engine is fail-closed because the route rule names an outbound.** A rule that names a
  dead outbound and a rule that silently re-routes are indistinguishable by reading the config.
  That is what `S5` exists for.
- **Map `ChainRequiresPrimary` to `422 Unprocessable Entity` with `UnsupportedProtocol`.** Nothing
  about the protocol is unsupported; the runtime's state is. `409` is the honest status and the one
  a client can act on by waiting for the primary.
- **Warn and connect directly.** That is the leak.
