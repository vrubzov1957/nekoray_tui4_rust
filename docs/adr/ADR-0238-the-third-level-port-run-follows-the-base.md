# ADR-0238 — The third-level port run follows the distribution base

**Status:** Accepted (iteration 89).
**Date:** 2026-11-23
**Related:** `ADR-0118` (the WARP block is gone), `ADR-0132` (the TUN bridge moves with the block),
`crates/neko-domain/src/ports.rs::{MEGA_PORT_OFFSET, mega_base, mega_port, is_chain_port,
tun_bridge_port, MAX_BASE_PORT}`, `tmp/mega-chain-2026-11/research-report.ru.md` §6.1.

---

## Context

The maintainer asked for the third level to publish on a run that starts at `3080`: `shift+1` takes
`3081`, `shift+2` takes `3082`, and `3080` itself is reserved. The existing distribution block is one
base plus fifteen AUX slots, and `NEKOTUI_BASE_PORT` moves it for an installation that cannot use
`2080`.

A fixed `3080` would be wrong the moment the base moves. A base of `3055` would put its AUX run on
`3056…3070` and leave the third level on a number from a *different* installation's block; a base of
`3070` would put the AUX run on `3071…3085` and collide with the fixed run at `3080…3085`. The
research report proposed shifting the run above the AUX block on collision; the maintainer settled on
the simpler rule: the third-level base is the distribution base plus a constant offset.

The three owners of this namespace are now the Primary/AUX run, the third-level run and the TUN
bridge, and `chain-in` picks a port from `20000…32767`. Every pair has to be disjoint for every base
`parse_base_port` accepts.

## Decision

**1. The third-level base is `base + 1000`.** `MEGA_PORT_OFFSET = 1000`; `mega_base(base)` is the
base plus that offset. With the default `2080` the base is `3080`, the channels are `3081…3095`, and
slot `n` is `mega_port(base, n)`. Moving `NEKOTUI_BASE_PORT` moves the run with the rest of the block.

**2. The base is reserved and never bound.** `mega_port` accepts slots `1..=15` and answers `None`
for `0`; `is_mega_port` excludes the base. The reserved number is why `shift+1` is `3081` rather than
`3080`, and why the TUN bridge may keep `2208` when `2208` happens to be a third-level *base* for one
exotic installation.

**3. Fifteen channels, the same ceiling as the AUX run.** A plan can hold one member per port, so the
run's width is the model's ceiling. There is no separate environment flag: the run is derived, not
configured.

**4. `MAX_BASE_PORT` accounts for all three runs.** It becomes `u16::MAX - 1015`, the base whose last
third-level channel is `u16::MAX`. A base above it is refused by `parse_base_port` with a message
naming the derived ports, rather than producing a wrapped low number another service owns.

**5. Every owner is kept apart for every accepted base.**
`is_chain_port` excludes both the Primary/AUX run and the third-level run. `tun_bridge_port` steps
above a run that holds its default port — including the one base range where `base + 1000` puts a
third-level channel on `2208` (`1193…1207`). Property tests sweep every accepted base.

## Consequences

- Easier: a user who moves the base gets one block that moves together, and a number read off the
  screen belongs to that installation.
- Easier: the run can never overlap the AUX run, because `1000` is far wider than the fifteen AUX
  slots. No collision rule is needed for that pair.
- Harder: the largest accepted base is now `64520` instead of `65520`. A user above it loses a base
  that left no room for the third level; the refusal names the ceiling.
- Harder: the TUN bridge has a second exception, for a ten-base window near `1200`. It is pinned by
  a test and by the same property that already guarded the AUX block.
- Must be maintained: the fixed literals (`3080`, `3081`) belong to `neko-domain/src/ports.rs` and
  are stated there once; the UI prints `mega_base`/`mega_port`, never a literal.
- Still open for iteration 90: whether the compiler chooses the internal `mega-in` listener from the
  same `chain-in` window or its own. It is a loopback port and is not part of this run.

## Alternatives considered

- **A fixed `3080…3095`.** It breaks a moved base and collides with it at `3070`; the refusal it would
  need turns a launcher flag into a failed start.
- **Shift the run above the AUX block only on collision.** It makes the number depend on whether the
  blocks happen to cross, so an installation that moves its base by one port changes the third-level
  run it has memorised.
- **A separate `NEKOTUI_MEGA_BASE_PORT`.** It makes the block two settings that can disagree, which is
  the defect `ADR-0118` removed for WARP.
- **Derive the run from the AUX run (`base + 16`).** It starts at `2096`, not at the `3080` the
  maintainer asked for, and it puts the third level immediately above the AUX channels, where a
  sixteenth slot would meet it.
- **Reuse the AUX slots for the third level.** A member holds one port, so an AUX and its exit could
  not both listen; the two levels must publish somewhere.
