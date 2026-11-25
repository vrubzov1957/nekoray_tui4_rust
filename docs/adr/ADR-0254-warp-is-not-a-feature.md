# ADR-0254 — WARP is a product feature, not a cargo feature

**Status:** Accepted (iteration 100). Supersedes `ADR-0084`'s feature gate and `ADR-0105`'s
"on by default" compromise.
**Date:** 2026-11-25
**Related:** `ADR-0078` (MASQUE registration), `ADR-0101` (WireGuard key pair), `ADR-0117` (WARP is an
ordinary group), `docs/architecture/warp-w0-findings.md`,
`crates/neko-runtime/Cargo.toml`, `scripts/verify-static.py`.

---

## Context

`ADR-0084` put the WARP subsystem behind a `warp` cargo feature in eight manifests. `ADR-0105` later
turned that feature on by default because the WireGuard-through-Xray transport passed the measured
network, so the channel had a job again. The result was the worst of both arrangements:

- **Every build paid for the switch.** 301 gated lines across 33 source files — 278
  `#[cfg(feature = "warp")]` item attributes, 10 `#[cfg(all(test, …))]`, 9 paired fallbacks
  (`#[cfg(not(...))]`) whose only purpose was to keep an off-build warning free, and 4 crate-level
  guards — plus eight `[features]` sections with a copy of the same "how to turn it off" comment,
  and two optional dependencies whose `dep:` plumbing existed to make the switch real.
- **No build ever exercised "off".** `just verify-fast` ran the tests twice, once with the flag and
  once without, but the second run was a no-op: the flag was already on by default, so
  `--features warp` changed nothing. The analysis in `docs/analysis/` measured 277 sites and
  concluded the arrangement was architectural debt: either the subsystem is needed, or it should be
  removable in one command. A flag that is never compiled off is decoration.
- **The maintainer's decision is that WARP is needed.** It is a product surface (a group, the `w`
  key, the `a` modal, the `/v1/warp*` routes), not an experiment behind a switch.

## Decision

**WARP is compiled unconditionally, and the cargo feature is removed.**

1. Every `#[cfg(feature = "warp")]` attribute is deleted, `#[cfg(all(test, feature = "warp"))]`
   becomes `#[cfg(test)]`, and the nine `#[cfg(not(feature = "warp"))]` fallbacks are deleted with the
   declarations they replaced. The two integration tests that carried `#![cfg(feature = "warp")]`
   keep their `#[ignore]` gate; `just warp-live` is what opts in.
2. The `[features]` entries (`warp`, and the `default = ["warp"]` that turned it on) are removed from
   the eight manifests. `p256` and `x25519-dalek` become ordinary dependencies of `neko-runtime`;
   `full-parallel-tests` stays where it already was, because it is a different switch with a
   different reason.
3. The build recipes lose `--features warp` (`warp-check`, `warp-live`, `chain-spikes`, and the
   second test run in `verify-fast`). A name filter with no feature behind it is just a filter.
4. `verify-static.py` asserts the **inverse** of the old rule: no manifest may declare `warp = [` or
   `default = ["warp"]`, no `.rs` file may contain `feature = "warp"`, the module declarations are
   plain, the two dependencies are non-optional, and `justfile` contains no `--features warp`. The
   check fails the moment the switch is reintroduced, which is the regression that matters now.

## Consequences

- **Reading the code gets simpler.** A subsystem that is always present no longer needs a second,
  unreachable version of its call sites or comments explaining which build a reader is in.
- **The off-build is gone as a supported configuration.** A downstream packager who wanted a build
  without WARP loses that option. The repository never shipped one: no release recipe used it, and
  the "off" configuration was not in CI beyond a no-op second run. If a real need appears, the honest
  form is an optional dependency set proven by a CI job (`ADR-0084`'s criterion 2), not a flag whose
  off arm is never compiled.
- **`neko-runtime` gains ~20 crates unconditionally** (`p256`, `elliptic-curve`, `primeorder`, …).
  They were already in every default build; the change makes the graph state that, and the unused
  code warning the compiler used to produce for the off arm disappears with it.
- The analysis's stage 5 recommended exactly this option ("A. keep forever") when WARP remains a
  product feature, and the maintainer confirmed the feature is needed.

## Alternatives considered

- **Make the feature a real option (`optional = true` + `dep:` in eight manifests, a CI job building
  `--no-default-features`).** Rejected: it preserves 278 attributes and adds a second configuration
  that must be tested on every change, for a build nobody asked for.
- **Keep `ADR-0105` as is.** Rejected as the measured debt above: the flag costs every reader and
  every build, and its "off" arm is not a tested configuration.
