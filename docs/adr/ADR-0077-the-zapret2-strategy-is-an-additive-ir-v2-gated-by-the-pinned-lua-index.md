# ADR-0077: A zapret2 strategy is an additive IR v2, and every Lua name is gated by the pinned index

Status: Accepted
Date: 2026-10-05

Relates to: the zapret2 foundation handbook (`docs/architecture/nekors-zapret2-implementation-foundation-handbook-v1.md`)
§6.1, §8.1, §9.2 (decisions Z2, Z9, X2). It concerns `crates/neko-domain/src/zapret.rs`,
`crates/neko-store/{migrations/0011_*.sql,src/{migrations,zapret,actor}.rs}`,
`crates/neko-runtime/src/zapret/{lua_index,compile_nfqws2,compiler,exit,supervisor}.rs`,
`packaging/zapret-pack/lua-index.txt`, and `neko-control::zapret::exit_target_for`.

## Context

The existing raw tier compiles a `ZapretStrategySpec` — an ordered list of typed `Technique`s — into a
`winws`/`nfqws` argv or a `zapretd` document (`ADR-0027` on the compiler, the Zapret Handbook on the
IR). zapret2 (`nfqws2`) is a different shape: a program of ordered Lua module loads, named blobs, and a
`--new` chain of profiles whose steps are `--lua-desync=<function>[:key[=value]]…` calls. Three facts
made this a decision rather than a translation:

* **A `Technique` cannot express a Lua call.** zapret2's power is a library of 235 functions with
  arbitrary, per-function arguments. Mapping them onto a closed enum would rebuild the same problem the
  enum was meant to solve, one level down.
* **The engine fails silently on a bad name.** `nfqws2 --dry-run` does not validate `--lua-desync`
  function names (handbook §1.4), so a typo produces an engine that starts, binds the queue and
  desynchronises nothing — the exact "enabled but nothing happens" failure this track exists to remove.
* **The engine is a property of the strategy, not the machine.** The exit image carries both `nfqws`
  and `nfqws2`, and which one runs is decided per strategy.

## Decision

**1. zapret2 is an additive IR v2, `IR_SCHEMA_VERSION` unchanged.** `ZapretStrategySpec` gains two
fields, both `#[serde(default)]`: `engine: EngineFamily` (default `Nfqws1`) and
`nfqws2: Option<Nfqws2Program>`. A spec persisted before this change deserialises as the `nfqws1`
strategy it was; nothing is migrated and no stored `ir_json` is rewritten. The full program model is
`Nfqws2Program { globals, blobs, profiles }` with `Nfqws2Step { Payload, OutRange, InRange, Desync }`
and `Nfqws2Call { func, args }`.

**2. The engine is a projection column, and the list path never parses the IR.**
`zapret_strategies.engine_family` is added by migration `0011` with `NOT NULL DEFAULT 'nfqws1'` and a
`CHECK(engine_family IN ('nfqws1','nfqws2'))`, plus an index `(group_id, engine_family, sort_order,
id)`. This is the same principle as `servers.runtime_backend` (`ADR-0015` decision 3): a compact list
query reads a column, not the JSON blob. The migration is `ALTER TABLE … ADD COLUMN` — the table is not
rebuilt and foreign-key enforcement is not toggled.

**3. `validate()` is the structural gate, on the write path.** V1 requires `engine == Nfqws2` exactly
when `nfqws2.is_some()` and `profiles` is empty; V2 requires `[A-Za-z0-9_]+` identifiers; V3 forbids
whitespace, `:` and `"` in an argument value (the `argv.txt` word-split and the Lua `:` separator, the
same constraint z1 already lives under); V4 requires unique blob names; V5 requires the
`blob`/`pattern`/`seqovl_pattern` arguments to name a declared blob or a `0x…` literal; V6 requires
`--out-range`/`--in-range` to match the manual's grammar. The store calls it before persisting, so a
malformed spec cannot reach the database or the pack.

**4. The compiler is a pure function, and the Lua index is data.** `LuaIndex` maps every function to
the module that defines it, generated from the **pinned** Lua by `xtask` and committed as
`packaging/zapret-pack/lua-index.txt` (embedded with `include_str!`). The compiler adds
`--lua-init` for `lib` and `antidpi` unconditionally and for `auto`/`obfs` only when a used function
lives there, in the fixed order `lib, antidpi, auto, obfs`. A function absent from the index is
`ErrorCode::ZapretLuaUnknownFunction`; one from the `tests`/`pcap` debug modules is a plain refusal.
The index carries `lua_compat=6`, the value the pinned binary's banner reports.

**5. The compile target follows the strategy, and one place writes the `engine` file.** `compile()`
refuses a z2 spec for any non-`Nfqws2Argv` target and a z1 spec for `Nfqws2Argv`. `exit::plan` takes
its target from the compiled config, and `exit::write` writes an `engine` file (`nfqws` or `nfqws2`,
no newline) for **every** exit, z1 included, so the container has one format to read.
`neko-control::zapret::exit_target_for(spec)` is the one place the choice is made from the strategy.

## Consequences

**Positive.** The model cannot silently lose a strategy: an unknown function is a build/compile error
with its own code and a hint, not an engine that comes up and does nothing. A stored catalog survives
the change untouched, so an upgrade needs no data migration.

**Positive.** The engine is visible without reading the IR: the badge and the engine filter are a
column.

**Negative, and accepted.** There are now two argv backends. The filter emitter is shared
(`filter_flags`) precisely so the duplication stays at the token-shape level and the filter surface
cannot drift; a second copy of that emitter is what this ADR forbids.

**Not done here.** The pack builder and the preset parser (handbook Z2-3) write the `Pack` provenance
variant that this ADR defines but does not yet produce; the UI badge and engine filter (Z2-4) read the
column this ADR adds. The container image does not yet install `nfqws2`/`lua/`; see ADR-0076.

## References

* `docs/architecture/nekors-zapret2-implementation-foundation-handbook-v1.md` §6.1, §8.1, §9.
* `crates/neko-store/migrations/0011_zapret_engine_family.sql`.
* `packaging/zapret-pack/lua-index.txt`; `crates/neko-runtime/src/zapret/lua_index.rs`,
  `compile_nfqws2.rs`.
* ADR-0015 (runtime_backend projection), ADR-0027/ADR-0041/ADR-0044 (the raw tier and its container).
