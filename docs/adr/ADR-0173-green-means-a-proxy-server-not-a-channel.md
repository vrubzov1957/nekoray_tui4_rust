# ADR-0173 — green means a proxy server, not a channel

**Status:** Accepted (iteration 65, third review round).
**Date:** 2026-10-30
**Related:** `ADR-0037` (no claiming a state it is not in), `ADR-0042` (an exit can never be the Primary),
`ADR-0064` (the AUX-only header state), `ADR-0171` (a zapret exit is a SOCKS channel — its decision 4 is
superseded by this one), `ADR-0170` (the title row names planes).

---

## Context

`ADR-0171` fixed the reported bug — `RUNTIME OFF` on a grey header while a zapret exit answered on
`127.0.0.1:<port>` — by making the exit a SOCKS channel in the count **and** giving the colour a green rung
for it: "a channel is a channel, and green is this header's colour for SOCKS is serving".

The maintainer reviewed that in the running mode and split the two facts apart. The count is right and
stays: an exit **is** a channel, `1 SOCKS` over a serving listener. But green, on reflection, means
something narrower — *"a proxy server is enabled"* — and a runtime exiting through a strategy's container
has **no catalogue node connected at all**: not on the Primary, not on AUX. Painting that green said the
proxy had taken over the machine's traffic, which is not the fact the user is looking at. The maintainer's
own words: green only when some proxy server is on — and "no node active, neither on the Primary nor on
AUX" is exactly the exit-only case.

## Decision

**1. Green = `UiState::proxy_server_active()`: a node on the Primary or the AUX role is serving.**

```
proxy_server_active() = effective_connection_count() > 0
```

One ready, applied connection — Primary **or** AUX — is a proxy server; the two roles are one colour now.
An AUX node is as much a proxy server as the Primary, so the `ADR-0064` AUX-only grey rung retires as a
*state* (the grey itself survives, see below). The count keeps its own, wider predicate
(`socks_channel_count()`, `ADR-0171`), and the two deliberately diverge: the number answers "how many
listeners are up" (exits included), the colour answers "does a proxy server own the runtime".

**2. The exit-only rung falls to the channel grey, not to green.**

```
TUN (red) → SYSTEM (blue) → proxy server (green) → exit-only (lighter grey) → idle (grey)
```

The lighter grey is the old `HEADER_AUX_SURFACE`, renamed `HEADER_CHANNEL_SURFACE` because its meaning
widened from "AUX channel up, no Primary held" to "**a channel is up and no proxy server holds the
runtime**" — which is the same fact for an AUX-only runtime and an exit-only runtime alike. The title row
still counts the exit (`1 SOCKS`), so the row never says `RUNTIME OFF` over a serving listener — the
original `ADR-0037` bug stays fixed; only the hue is reserved.

**3. One fact, one reader, restated.** The number reads `socks_channel_count()`; the colour reads
`proxy_server_active()` and `zapret_channel_count()`. Where `ADR-0171` pointed both readers at one
predicate, the maintainer's split means two predicates — the invariant is not "one function everywhere"
but "each reader reads the predicate that *is* its fact, and neither re-derives the other's".

## Consequences

* Exit-only runtime: `1 SOCKS` on the lighter channel grey. With an AUX node alongside: `2 SOCKS` on
  green. The transition a user sees when connecting a node is grey → green, which is the story "your
  proxy is now on".
* The `ADR-0064` state is not a distinct rung any more; its surface and its "something is listening but
  nothing owns the runtime" meaning carry on under a wider definition and a wider name.
* `aux_only_active()` stays as a predicate (its tests and its meaning — "AUX up, Primary unheld" — are
  still true); the header simply no longer consumes it for colour.
* `verify-static.py`'s header invariant is repointed to `HEADER_CHANNEL_SURFACE` +
  `state.proxy_server_active()`, per the repoint-never-drop rule.

## Files

| File | Change |
| --- | --- |
| `crates/neko-tui/src/state.rs` | `proxy_server_active()`; `aux_only_active()` kept, no longer a colour input |
| `crates/neko-tui/src/theme.rs` | `HEADER_AUX_SURFACE` → `HEADER_CHANNEL_SURFACE`, doc comment rewritten |
| `crates/neko-tui/src/render.rs` | `header_mode` ladder: green rung reads `proxy_server_active()`, exit-only rung takes the channel grey; tests `an_aux_node_is_a_proxy_server_and_gets_the_green`, `an_exit_alongside_a_node_keeps_the_green_and_the_count`, `a_zapret_exit_counts_as_a_socks_channel` (colour half rewritten) |
| `scripts/verify-static.py` | the header invariant repointed (`HEADER_CHANNEL_SURFACE`, `state.proxy_server_active()`) |
