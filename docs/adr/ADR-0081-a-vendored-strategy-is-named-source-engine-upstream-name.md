# ADR-0081 — A vendored strategy is named `<source>-<engine>-<upstream name>`

**Status:** Accepted
**Date:** 2026-10-06
**Supersedes:** nothing. **Amends:** handbook §10.3 G6 (which blobs an asset gate must consider),
§10.5 (slug identity), §21.1 (three vendoring modes).
**Introduced by:** step Z2-3 of the zapret2 + WARP handbook
**Rules invoked:** §22.3 (a Lua function name absent from the pinned index never enters the pack),
§22.7 (the pack is a reproducible artifact), §22.8 (`pack install` never touches a non-`Pack` row and
never deletes a row), §21.1 (every upstream has an explicit vendoring mode).

---

## Context

Iteration 25 closed W-3 and left Z2-3 open behind precondition P0 — «get the ZapretGUI distribution, so
its `lists/` and `bin/` resolve». The maintainer, reading that, asked two questions that the handbook
never answered:

1. **which strategies do we vendor, and what do we call them?** The proposal on the table was to prefix
   the name with the vendor (`flowseal`, `zapretgui`, `netzapret`), then the zapret engine version, then
   the upstream strategy name — «`flowseal-z1-general-alt`» — and to mirror that in the vendored
   checkout's directory layout.
2. **what exactly does an asset gate consider an asset?** Because iteration 25 counted 42 missing blob
   files, and re-measuring in this iteration gives 15.

Both questions have to be answered before the first `curated.toml` entry can be written, because the
entry *is* `{ source, slug, sort, label }` and `slug` is the pack identity an install reconciles
against.

### What the re-measurement found

* All 129 ZapretGUI `winws2` presets declare ~55 `--blob=` lines each and **use** 5–8. The 42 "missing
  blobs" counted in iteration 25 is every declaration, not every reachable file. The distinct
  **needed-and-missing** files are **15**.
* Three of the referenced names are **not files at all**: `fake_default_tls`, `fake_default_http`,
  `fake_default_quic` are loaded by the engine itself (`zapret2/nfqws/nfqws.c:1971-1977`,
  `load_const_blob_to_collection`). Two more — `fake_unknown_256`, `fake_zero64` — are globals created by
  `lua/custom_funcs.lua`, which is part of the mandatory `--lua-init` block of every ZapretGUI preset
  (`zapretgui-main/src/profile/preset_blob_declarations.py:46`). A gate that treated them as assets
  would reject all 129 presets for a reason that has nothing to do with missing data.
* 45 list files are missing, and that is the harder half: `netrogat.txt`, `ipset-dns.txt`,
  `google-backend.txt`, `git-zapret-moe.txt`, `ipset-warp.txt`, `ipset-cloudflare.txt` … **none of them
  exists in any of the five local checkouts.** ZapretGUI assembles `lists/` from `lists/base/` +
  `lists/user/` (`src/lists/core/paths.py`); only three lists are embedded in the repository
  (`src/lists/core/embedded_defaults.py`, base85+zlib). The rest ship with the **installer**.
* The installer was downloaded and its digest verified against the published `.sha256`
  (`8ab7a8f6…d7951f53`, tag `21.1.7.5`), and it **cannot be unpacked here**: it is Inno Setup 6.7.0 and
  both `7z` and `innoextract` 1.9 refuse it (`Unexpected setup loader revision: 2`, `Setup loader
  checksum mismatch!`). The same failure occurs on `21.1.1.5`, so it is the loader, not the version. The
  file names are not present in the binary in ASCII or UTF-16 either.

## The decision

**1. The name is `<source>-<engine>-<upstream name>`, and the slug and the vendored file name are the
same string.** Examples: `flowseal-z1-general-alt`, `flowseal-z2-general-alt`, `zapretgui-z2-preset-x1`.

*Why the source first:* it answers «who wrote this» without opening a file, which is the question a
curator or a user actually has when two strategies look alike.

*Why the engine in the middle, and only there:* the engine is a property of the **strategy**
(handbook X2, §22.1), and §8.1 already gives it a column (`engine_family`) precisely so the list can
read it without parsing `ir_json`. Putting `z1`/`z2` in the **name** as well would be redundant, and
worse: a name that encodes the engine cannot survive an engine upgrade without rewriting every row and
every user's muscle memory. So `z1`/`z2` appear in the slug as a *disambiguation* between two upstream
presets of the same lineage that target different engines — not as a general-purpose field. A strategy
that exists only for one engine (all of the Flowseal-`z1` corpus) keeps its name unchanged.

*Why the upstream name last, verbatim:* `general ALT` is what the upstream file calls it, and
normalising it into something else is how a user loses the ability to search for the original.

*Why slug == file name:* the slug is the identity `pack install` reconciles against (§10.5), and a
second spelling is a second thing that can drift. ZapretGUI's own file names cannot be used verbatim —
`general ALT (game filter).txt` has spaces, parentheses and, in two cases, Cyrillic — so the slug is
the slugified form: lowercase, `-` for every run of anything else, `[a-z0-9-]` only. The mapping is
recorded in `curated.toml`, which is data, so a curator can see both spellings side by side.

**2. The vendored layout is one directory per source, and the directory is named after the source, not
after the engine.** `packaging/zapret-pack/sources/<source>/<file>.txt`, where `<source>` is the same
token the slug starts with. Engines are not directories: `flowseal-z1-*` and `flowseal-z2-*` are the
same upstream corpus read through two engines, and splitting them would duplicate the corpus to save one
directory. The build resolves by `<source>` + `<file>`, so a future source is a new directory and
nothing else.

**3. A blob reference to a built-in or a Lua-defined name is not an asset.** The set is a named
constant next to the parser (`ENGINE_BUILTIN_BLOBS`, `LUA_DEFINED_BLOBS`) with the provenance of each
name in the comment: the first group from `nfqws.c:1971-1977`, the second from
`preset_blob_declarations.py:46`. G6 skips them. This is the difference between 15 missing files and 42
— and, more importantly, the difference between excluding a strategy for a real reason and excluding it
for a category error.

**4. The pack ships the Flowseal corpus; the ZapretGUI part stays on the G6 exclusion table.** D12
resolves as option (c), on evidence rather than preference: (a) is not performable on this machine
(the installer will not unpack), and (b) is forbidden by §21.1 — a pack that declares a ZapretGUI
preset name and carries a `netzapret` list under it is a preset whose name lies about its content. G6
already prescribes the shape of this outcome: the pack is built from what resolved, and the build
prints a table of what did not and why.

## Consequences

* The 18 base Flowseal ports land in the pack with slugs `flowseal-z2-*`, and the ZapretGUI presets are
  printed as excluded with their missing list names. An operator reading the build output learns the
  real state instead of a count.
* A future maintainer who obtains an unpackable ZapretGUI distribution gets a **data** change:
  `--assets-dir` points at the real `lists/`+`bin/`, and the exclusion table shrinks. No code changes,
  because the resolution order (§10.2) and the gate already exist.
* If an upstream later ships `fake_default_tls` as a file, the constant has to be revisited with the
  upstream's own documentation in hand, not with a guess.
