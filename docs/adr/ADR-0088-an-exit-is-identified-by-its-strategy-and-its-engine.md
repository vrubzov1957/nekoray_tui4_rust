# ADR-0088 — An exit is identified by its strategy **and** its engine

**Status:** Accepted
**Date:** 2026-10-06
**Supersedes:** nothing. **Amends:** `ADR-0086` decision 2 (a name is identity within an engine) by
making the *second* half of that pair — the engine — part of every place an exit is looked up, labelled
or torn down. **Repairs:** the `ZapretExitTarget::Port(u16)` serialization defect, which predates this
iteration and was found while implementing it.
**Introduced by:** the iteration-30 zapret2 measurement.
**Rules invoked:** §22.7 (a container's identity is what it was started with), the handbook's
exit-lifecycle section, `ADR-0059` (one AUX pool, one owner), `ADR-0041` (the container exit).

---

## Context

`ADR-0086` decided that a strategy's **name is its identity within `(group, engine)`** — deliberately,
because a z1 strategy and its z2 twin should read the same in the catalog (`general ALT11 [flowseal]`)
and the engine belongs in a *column*, not in the name. That decision was implemented in the store, in
the importer and in the catalog, and it is what task 1 of this iteration asked for.

The exit layer was not updated with it. Three call sites still looked an exit up **by strategy name
alone**:

1. `ZapretService::plan_test_route` — decides whether a probe can reuse a running exit or must start
   one;
2. `ZapretService::exit_down` — the `match` that selects which containers to remove;
3. the TUI's per-row exit marker/`+`-toggle helpers in `neko-tui::state` and `neko-tui::table`.

The consequence was measured, not theorised. With a z2 exit running on the AUX port `2081`
(`nekotui.zapret.strategy=general ALT11 [flowseal]`, `role=transport`), a `nekotui zapret test
'1:general ALT11 [flowseal]'` did not start a z1 probe at all: `plan_test_route` found the running z2
container, matched it on the name, and probed **through the z2 exit's argv** while reporting the z1 row.
The canary read **5/9** — a number that belonged to a different engine. Every z1 measurement taken in
that configuration was a measurement of z2.

`exit_down` had the same defect and it was **destructive**: tearing the probe down by name selected the
user's transport exit and removed it. A measurement could silently disconnect the machine it was
measuring on.

There was a second, older defect on the same path, found by writing the round-trip test that the fix
needed. `ZapretExitTarget` is `#[serde(tag = "kind")]` and its `Port` variant was a newtype over a
primitive:

```rust
pub enum ZapretExitTarget { All, Port(u16) }
```

An internally-tagged enum can only flatten a variant whose payload serialises as a **map**. `Port(u16)`
compiles, and then fails at *serialization*:

```text
cannot serialize tagged newtype variant ZapretExitTarget::Port containing an integer
```

`All` — a unit variant — was therefore the **only** target that ever worked on the daemon path. Every
`exit down --port` failed with an opaque "exit down failed", while the same call succeeded in-process,
where nothing is serialized at all. The embedded case masked it completely.

## The decision

**1. An exit's identity is the pair `(strategy, engine)`.** The engine is written to the container as a
label (`nekotui.zapret.engine`, value `EngineFamily::display_name()`), read back by
`exit::parse_records` into `ExitRecord::engine: Option<EngineFamily>`, and carried on every lookup. The
label constant `exit::LABEL_ENGINE` was previously declared and **never written** — the read side was
dead code.

**2. `ZapretExitTarget` names an exit the three ways a user can point at one, and every payload
variant is a struct variant:**

```rust
pub enum ZapretExitTarget {
    All,
    Port { port: u16 },
    Strategy { name: String, engine: EngineFamily },
}
```

`Port` became a struct variant because the newtype could not serialize; `Strategy` was written as one
from the start for the same reason. This is a **rule for this codebase**, not a local fix: under
`#[serde(tag = "…")]`, a variant payload must serialise as a map, so a newtype or tuple variant holding
a primitive is a bug that only the wire path can see.

**3. The match is a free function, `exit_matches(record, target)`.** It was three lines inside an
`async fn`, which is exactly why the strategy arm could match on the name alone for a whole iteration
without a test noticing. As a free function it is testable without a container runtime, and there is
exactly one place where "is this the container I mean" is answered.

**4. A record with no engine label never matches a strategy target.** A container started before the
label existed has an *unknown* engine; unknown is not a licence to guess, and the failure mode of
guessing is removing someone's channel.

**5. A probe is torn down by the port it was started on.** `PlannedTestRoute` carries
`started: Option<u16>` — the port `exit up` chose — and the teardown is
`exit_down(&ZapretExitTarget::Port { port })`. A port names exactly one container; a strategy name does
not. The AUX slot already points at the port and `shift+<n>` already names it, so this is the
subsystem's own identity, used consistently.

**6. The TUI's per-row helpers take the engine too.** `zapret_exit_port`, `zapret_exit_row`,
`zapret_exit_connected`, `zapret_exit_marker` and `zapret_exit_shared` all match on `(name, engine)`, so
the `+` toggle on a z1 row cannot stop a z2 channel that happens to share the name.

## Consequences

* The measurement is now a measurement of what it says it measures. The confound is removed at the
  source, not worked around by "do not leave an exit running while sweeping".
* `EngineFamily` had to become reachable from `neko-control` and `neko-tui` without a new dependency
  edge; it is re-exported from `neko-control::lib` beside the rest of the domain vocabulary.
* A container started by an older build is not selectable by strategy — deliberately. It is still
  selectable by port and by `All`, so nothing becomes un-removable.
* The new wire test `an_exit_down_target_round_trips_in_every_shape` in `neko-api` is what caught the
  serialization defect. **Every** serializable enum in the API surface deserves such a test; the
  in-process tests cannot see this class of bug at all.
* Four existing tests had parse strings for the `docker ps` list format that predated the engine
  column; the list format now carries seven tabs. `carrier::LIST_FORMAT` and `exit::parse_records` must
  change together — a mismatch shifts every field after it silently.
