# ADR-0132 — the TUN bridge port is a function of the block base

**Status:** Accepted (implemented in iteration 43)
**Date:** 2026-10-10
**Amends:** `ADR-0059` and the foundation handbook's distribution-block table, which listed the TUN
bridge's preferred port as the literal `2208`.
**Introduced by:** iteration 43, the chain handbook's `P0.2` and `CD-22`.
**Rules invoked:** §22.15 (one definition of a port block), handbook R14 (no port literal outside the
block definition).

---

## Context

The distribution block is `base..=base + AUX_SLOTS`: the Primary on `base` and fifteen AUX channels
above it (`ADR-0063`, `neko-domain/src/ports.rs`). The TUN bridge's preferred port was the literal
`TUN_BRIDGE_PORT = 2208` in `neko-runtime/src/singbox/compiler.rs`.

A base is user-configurable (`NEKOTUI_BASE_PORT`), and `MAX_BASE_PORT` admits any base up to 65520.
For every base in `2193..=2208` the block contains 2208. With TUN on, the bridge and one AUX channel
then bind the same loopback port. Base 2200 is the example: AUX slot 8 is 2208.

## Decision

1. `ports::TUN_BRIDGE_DEFAULT_PORT = 2208` is defined once, in `neko-domain/src/ports.rs`, the one
   module allowed to hold port numbers for the block.
2. `ports::tun_bridge_port(base)` returns `2208` unless the block `base..=base + AUX_SLOTS` contains
   it. Then it returns `base + AUX_SLOTS + 1`, the first port above the block.
3. The compiler calls `tun_bridge_port(input.primary_preferred_port)`. That field is the configured
   base the coordinator passes in; it is not a new input.
4. For every base the default is unchanged. An installation at base 2080 sees no change in its TUN
   configuration. Only the narrow range `2193..=2208` moves, and only its bridge port changes.
5. The rule cannot overflow: the result is at most 2224. A property test checks that the bridge is
   never inside its own block for every usable base.

## Consequences

- The TUN bridge's port is not stable across bases in the narrow range. Nothing outside the
  compiler reads it by number: the one internal consumer, `is_internal_tun_bridge`, matches the
  inbound tag `tun-bridge-in`.
- `verify-static.py` checks that the literal `2208` and the name `TUN_BRIDGE_PORT` appear nowhere in
  `crates/` outside `neko-domain/src/ports.rs`.

## Alternatives rejected

- **Refuse the dangerous bases.** Breaks an existing configuration on upgrade, which the handbook
  forbids for a default-path fix.
- **Reserve 2208 inside the AUX run.** Leaves a hole in the block and makes slot 8 unusable for some
  bases.
- **Move the bridge to a fixed range.** Changes the TUN configuration of every installation,
  including the ones that never had a collision.
