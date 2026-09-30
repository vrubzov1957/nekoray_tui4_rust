# ADR-0063: The distribution block has one base port, and every other port derives from it

Status: Accepted
Date: 2026-10-01

Relates to: **ADR-0047** (the AUX pool is one pool, with two writers). This ADR is that pool's *origin*:
ADR-0047 says the listeners and the exits share one run of ports; this one says the run's first port has
exactly one definition, and that a launcher may move the whole run.

## Context

The user:

> we currently have base port 2080 and the first aux is 2081. Find all the places where the distribution
> ports are set and centralize that base-port variable in the code, with all the other ports derived from
> it. So: right now it is 2080 and the first aux will be 2081, but if we set 3055 as primary in the code,
> the first aux (whether for a server or zapret) will be 3056. And implement the binary accepting an
> environment variable that sets the base starting port before the command runs — you can even make a
> recipe that runs the packaged version with a port specified.

The distribution ports are **one block**: a Primary on `base`, and AUX slots `base+1 ..= base+15`. But the
block was spelled in four places, and two of them could not follow the base:

| where | what it said | derived? |
| --- | --- | --- |
| `neko-platform/src/config.rs` | `socks_port: u16`, default 2080 | the source |
| `neko-runtime/src/coordinator.rs` | the AUX search starts at `primary + 1`, span `AUX_POOL_SPAN` | yes |
| `neko-runtime/src/zapret/exit.rs` | `HOST_PORT_BASE = 2081` | **no — a literal** |
| `neko-control/src/zapret.rs` | `exit_slot_port(slot) = HOST_PORT_BASE + slot - 1` | derived from the literal |

The consequence was silent: setting `socks_port = 3055` moved the runtime's AUX listeners to 3056+ while
every zapret exit stayed on 2081, and nothing failed loudly. The product simply published two subsystems
into two different pools, which is the same class of defect ADR-0047 fixed on the reservation side, seen
one layer lower.

A fifth spelling existed in the TUI — `.map_or(2080, …)` for the `shift+<n>` digit-to-port computation —
which is worse than a literal: it is a *fallback* to the default that applies exactly when there is no
Primary connection to read a port off, i.e. on the AUX-only screen where the block matters most.

## Decision 1 — the block is a module in `neko-domain`

`crates/neko-domain/src/ports.rs` owns it, and it performs no I/O:

* `DEFAULT_BASE_PORT = 2080` — the base a fresh installation gets. Not a special case anywhere: a
  configured base is the same number arriving from a different place.
* `AUX_SLOTS = 15` and `AUX_SPAN = 14`. The count is the runtime model's own ceiling — a plan holds at
  most sixteen connections, one of which may be the Primary — so the pool and the model are expressed in
  terms of the same number and cannot drift.
* `primary_port(base)`, `first_aux_port(base)`, `last_aux_port(base)`, `aux_port(base, slot)`,
  `aux_range(base)`, `is_aux_port(base, port)`. `aux_port` takes a **1-based** slot because that is how
  the hotkeys are numbered, and returns `None` outside `1..=AUX_SLOTS` rather than handing back a port
  outside the block.
* `BASE_PORT_ENV = "NEKOTUI_BASE_PORT"`, `MAX_BASE_PORT`, `parse_base_port`.

It is in `neko-domain` rather than `neko-platform` because the *model* needs it: `DesiredRuntime::normalize`
expresses the connection ceiling as one Primary plus `AUX_SLOTS` auxiliaries, and a domain type reaching
into a platform type would invert the dependency. The module is pure — it reads no environment variable;
`BASE_PORT_ENV` is the *name* of the one a launcher sets, and reading it is the caller's business.

## Decision 2 — one runtime value, and the environment may move it for one run

`AppConfig::socks_port` is documented as **the base port**, defaulted from `DEFAULT_BASE_PORT`.
`AppConfig::load_or_create` applies `NEKOTUI_BASE_PORT` to it, in memory:

* the **file** records what the installation is configured to be;
* the **variable** moves the block for this run of this process.

The override is deliberately **not written back**. A launcher flag is not a configuration change, and
persisting it would turn a one-off into the installation's permanent setting.

Applying the override at `load_or_create` rather than in each binary is the load-bearing choice: it is the
one point every binary passes through before it owns a runtime, and the failure mode of forgetting it is
not a crash but two subsystems reading two different blocks. A malformed variable is a **refusal**
(`InvalidArgument`), not a fallback to the default, for the same reason: a user who asked for 3055 and
silently got 2080 would be reading the wrong ports off a screen that looks like it is working.

## Decision 3 — the exit pool keeps only its span, and takes the base

`exit::HOST_PORT_BASE` is **deleted**, not re-pointed. A second literal is the defect; the exit allocator
now takes the base from `ZapretService::base_port`, and `exit::HOST_PORT_SPAN` is
`neko_domain::ports::AUX_SPAN` — the span is a property of the shared block, and this is the half that must
not be able to drift from it.

`neko_control::exit_slot_port(base, slot)` becomes a thin call to `neko_domain::ports::aux_port`, so the
mapping the TUI uses for a **server** row and the mapping an **exit** slot uses are literally the same
function. `ZapretService` gains a `base_port` field rather than reading the environment itself: two readers
of the same variable called at different times is exactly the drift this module removes.

## Decision 4 — the TUI never invents a port

The TUI reads the base from [`InfoSnapshot::base_port`], which `AppService::info` fills from
`cfg.app_config.socks_port` — the **owner's** value, after the override. This matters most in remote mode,
where the TUI has no local configuration at all and the daemon's block is the one in use; a TUI that
invented 2080 would direct `shift+<n>` at ports the daemon is not listening on. `InfoSnapshot::base_port`
is `serde(default)` so a client of an older daemon still deserializes.

## Decision 5 — a recipe runs the packaged bundle on a moved block

`just run-package-port base="2080"` runs the staged bundle with `NEKOTUI_BASE_PORT` set to `base`. The
default is stated in the recipe and may be omitted; when a number is written it is passed through. This is
the packaged counterpart of `just run-package`, and the port is not persisted, exactly like the variable.

## Consequences

**Positive.** The user's worked example is now mechanical: `socks_port = 3055` (or
`NEKOTUI_BASE_PORT=3055`) puts the Primary on 3055 and the first AUX — for a server row and a zapret
strategy exit alike — on 3056. The runtime's AUX listeners and the exits can no longer be configured into
different pools, because there is only one place a pool is defined.

**Positive.** No schema change, no migration. `socks_port` keeps its name and its meaning; it simply stops
being treated as "the SOCKS port" and becomes the origin of the block.

**Negative.** `AppConfig::socks_port` keeps a name that now under-describes it. Renaming it would be a
configuration-file migration for no behavioural gain, so it is documented as the base port instead.

**Neutral.** `exit::HOST_PORT_SPAN` survives with a value derived from `ports::AUX_SPAN`. It is kept
because the exit allocator's *search width* is a fact the exit module states; the base is the half that had
to move.

## References

* `crates/neko-domain/src/ports.rs` — the block and its derivations (with tests for the worked example).
* `crates/neko-platform/src/config.rs` — the base-port field, `with_base_port_override`, `parse_base_port`.
* `crates/neko-runtime/src/zapret/exit.rs` — `HOST_PORT_BASE` removed, `HOST_PORT_SPAN = AUX_SPAN`.
* `crates/neko-runtime/src/coordinator.rs` — `AUX_POOL_SPAN` still the shared span.
* `crates/neko-control/src/zapret.rs` — `exit_slot_port(base, slot)`, `ZapretService::base_port`,
  `allocate_exit_port`, the exit range check.
* `crates/neko-control/src/app.rs` — `AppService::info` fills `InfoSnapshot::base_port`.
* `crates/neko-tui/src/state.rs` — `UiState::base_port`; `crates/neko-tui/src/app.rs` — the two pinned-slot
  call sites.
* `justfile` — `run-package-port`.
* ADR-0047 (the one pool), ADR-0059 (the displacing occupants).
