# ADR-0083 — the WARP variant table lists the engine's transports, and the probe — not the table — decides `Up`

**Status:** Accepted
**Date:** 2026-10-06
**Amends:** handbook §2.2 **W6** and the W-0 rule it encodes ("`VARIANTS` holds only variants that
reported `warp=on` at least once"). **Confirms:** `ADR-0079` (a variant is a transport, not a host).
**Introduced by:** iteration 27, from a live measurement of the pinned engine.
**Rules invoked:** §22.18 (`Up` = process alive **and** probe `On|Plus`), §22.26 (the unverified stays
marked until a step records the fact), §22.23 (a change of a documented contract needs this ADR).

---

## Context

`W-2` created `neko-runtime::warp::variants::VARIANTS` and left it **empty**, by a rule written in
`W-0`: a variant may only be listed once it has reported `warp=on` at least once, and until somebody
runs a live registration on a network where WARP passes, nothing qualifies. A test
(`the_table_holds_only_variants_that_were_measured_and_none_were`) enforced that the table stayed
empty. The consequence, stated plainly at the time, was that `warp up` answers `WarpUnreachable` with
"this build has no measured WARP variants" **on every machine, on every network**.

Iteration 27 ran the live measurement the rule was waiting for. Two things came out of it:

1. **The rule was answering the wrong question.** What it was protecting against is an engine that
   starts, holds a port, and carries nothing while the interface claims `Up`. But that is already
   forbidden by §22.18, which makes `Up` mean *process alive **and** probe `On|Plus`* — enforced in the
   actor, independent of the table. An entry in the table only decides **what to try**; it cannot cause
   a false `Up`. The table was gated on evidence it did not need, at the cost of disabling the whole
   subsystem until the person who pinned it happened to sit on a cooperating network.
2. **The live result is a property of the network, not of a transport.** Measured from the target
   network with the pinned engine: registration through `api.devices.cloudflare.com` **succeeds**, the
   sidecar starts and listens, `h2` reaches `Connected to MASQUE server`, and then the MASQUE stream is
   dropped (`read tcp …->162.159.198.2:443: read: operation timed out`); `h3` never connects; a sweep of
   the upstream connect ports (`2408`, `500`, `1701`, `4500`, `8443` × h3/h2) gave `warp=on` nowhere.
   That is a DPI block on the WARP endpoint, and it says **nothing** about whether `h3` or `h2` is a
   valid transport — on an unblocked network they are both documented by the engine and both are what
   the tool offers.

`ADR-0079` had already settled the model: a variant is the **transport** (`h3`/`h2`) plus the account
field it dials — not a hostname, not an address. A transport the pinned engine documents is a
compile-time fact; whether the *network* lets it through is a runtime fact that the probe measures.

## The decision

**`VARIANTS` lists the two transports the pinned engine documents — `h3` and `h2` — in that order
(`h3` first, because it is the engine's default and the faster path when UDP is not blocked).**

The W-0 rule is retained in the place it actually does work:

* **The probe still decides `Up`.** §22.18 is unchanged: a sidecar that binds the port but whose probe
  is not `On|Plus` is not `Up`. The empty-table guard is replaced by the probe the actor already runs,
  and the per-variant table in `WarpIncident` now reports *what was tried and how it failed* instead of
  reporting that nothing was tried.
* **`warp up` walks the table, not a default.** `variants_for` still orders by
  `[preferred, last_ok, rest]` and still refuses when the account cannot supply a transport's endpoint;
  §22.18 is what keeps a bound-but-silent engine from being called ready.
* **A network that blocks WARP now fails honestly and usefully.** `h3` fails at the QUIC handshake,
  `h2` fails after `Connected`; the incident carries both verdicts, which is strictly more information
  than "this build has no measured variants".

**What the rule was right about is kept as a rule, in the form that can be enforced:** no variant may
be marked as *known good* without a `warp=on` measurement. That is what `warp_state.last_ok_variant`
now means, and it is written only by the probe, never by this table.

## Consequences

* **WARP is reachable on a cooperating network without re-releasing the binary.** The previous rule
  made a successful tunnel contingent on the pack author's network; that is a bootstrap artefact, not a
  property of the product.
* **On this network, `w` now spends its whole 40 s budget and reports a two-row failure table.** That is
  the honest cost of listing the transports, and it is bounded by `UP_BUDGET` (§12.2).
* **The measurement is recorded, not discarded.** `docs/architecture/warp-w0-findings.md` gains the live
  result; `fixtures/warp/usque-config.golden.json` is produced from the registered account (secrets
  placeholdered) so the golden against `spec::render` exists.
* **`h3`/`h2` are the two entries this build ships.** A new transport is still a line in `VARIANTS` plus
  whatever measurement justified it; the rule for *that* is unchanged.
