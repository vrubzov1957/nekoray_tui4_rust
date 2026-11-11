# ADR-0186 — a strategy-owned Lua module is IR data, not a seventh pinned module

**Status:** Accepted (iteration 69).
**Date:** 2026-11-11
**Related:** `ADR-0096` (the `--lua-init` pin, the asset rule, and the `tls_clienthello` blob), `ADR-0081`
(the pack is a reproducible artifact), `ADR-0185` (the same strategy's inbound half),
`docs/working/nekotui-rs-iteration-69-working.md`.

---

## Context

`nfqws2` strategies call Lua functions from `--lua-desync`. Until this iteration the only functions a
strategy could name were the ones in the **pinned** modules, and the pin was a closed set: `LuaModule`
in `lua_index.rs` is a `Copy` enum of six variants, each with a compile-time file name, and the
compiler refused any `--lua-desync` name the pinned index did not contain.

That refusal is correct for the corpus it was written against — every Flowseal and ZapretGUI preset
names pinned functions — and it is exactly wrong for a strategy that brings its own. The vendored
`bobr` strategy does: `stall_arm` and `stall_progress` live in `stallaware.lua`, which travels with
the strategy, and a preset naming them was rejected as "unresolvable". The lab's own argv proves the
engine accepts it (`--lua-init=@stallaware.lua` before the desync that uses it), so the limitation was
ours.

Two ways out were available: widen the pin, or carry the module as data.

## Decision

**1. The module is `Nfqws2LuaModule { name, asset, functions }` on `Nfqws2Program::lua`.**

`name` is the module stem, `asset` is the file name in `--assets-dir`, `functions` is what the module
exports. `Option`, and absent for every preset whose desyncs are all pinned, so the 21 existing golden
IR files do not change by a byte.

**2. The asset is materialised the same way a blob is.**

`referenced_assets` and `pack_assets` carry the `.lua` file, and the compiler emits
`--lua-init=@{ENGINE_CWD}/<file>` after `lib`/`antidpi` and before `auto`/`obfs`. Nothing about the
file is special-cased: it is bytes with a name, delivered by the mechanism `ADR-0096` already built
for `tls_clienthello_*.bin`.

**3. Validation rule V9 refuses the four ways a module can be wrong.**

The name must be an identifier, the asset must be `<name>.lua` (so `--lua-init` and the delivered file
cannot disagree), every exported function must be an identifier, and no function may be exported
twice. A module that shadows a **pinned** function is refused by the compiler rather than by V9: the
pinned Lua loads first and would win, so the strategy would silently call a different function than
the one it shipped — the failure mode that makes a shadow an error rather than a preference.

**4. `CuratedEntry::lua` is one string, and the exports are read from the bytes.**

There is no second list of function names in the allowlist to go stale: `lua_functions` scans the
source for top-level `function` declarations and a `local function` is not an export. The pack's gate
**G2** then accepts a `--lua-desync` name that is either pinned or exported by the strategy's own
module, and refuses the rest by name.

## Consequences

* A strategy that brings functions can be vendored, packed, imported, compiled and run, and the pack
  stays reproducible (`xtask zapret-pack-check` covers it).
* The preset's own `--lua-init` block is still dropped and only reported (`ParsedPreset::dropped`), and
  that is deliberate: the pinned header is not data, and the compiler adds the modules the program
  uses by index. What names a strategy's **own** module is the curated entry (`CuratedEntry::lua`), so
  the fact lives in the allowlist where a reviewer can see it, not in a line of upstream text that
  every other strategy also has.
* The net for a forgotten module is **G2**, not the parse: a `--lua-desync` name that is neither
  pinned nor exported by the curated module is refused at build time with the name. A curated entry
  that forgets its `lua` therefore fails the pack, which is the failure mode this design wants.
* The pinned set did not grow. A seventh `LuaModule` variant would have been a build-time claim that
  this file is part of the engine, which it is not — it belongs to the strategy, ships with it, and
  must be able to change without recompiling the product.
* Cost: the IR grew a field, and one more thing can be wrong in a preset. V9 and G2 exist so that
  "wrong" is a build failure with a name, not a runtime silence.

## Alternatives considered

* **Add `stallaware` as a seventh pinned `LuaModule`.** The smallest diff, and wrong on the facts: the
  pin means "shipped with the engine image at a known revision", and this file ships with the
  strategy. It would also have made every future strategy's module a code change.
* **Let the strategy carry a raw `--lua-init=@/path` string in its windows.** That is the pre-`ADR-0096`
  shape, and it is what produced the "could not read bin/tls_clienthello_1.bin" class of defect: a path
  the product never delivered.
* **Read the exports at compile time and let the compiler accept anything the file contains.** It
  would work, but it moves a pack-time question (does this preset's `--lua-desync` name exist?) to
  run time, where the answer arrives as a dead strategy instead of a failed build.
