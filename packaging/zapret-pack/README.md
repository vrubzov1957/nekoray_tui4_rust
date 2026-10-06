# `zapret-pack` — the vendored z2 strategy pack

The pack is how the 19 curated zapret2 strategies reach a user: built once by a maintainer, committed,
embedded in the binary, and installed offline by `nekotui zapret pack install` (handbook §2.1 Z5, §10).

| File | What it is |
|---|---|
| `curated.toml` | the allowlist — the only hand-edited input |
| `pack-v1.jsonl.deflate` | the artifact: raw-deflate JSON Lines, one record per line |
| `lua-index.txt` | the pinned-Lua function index G2 checks against (§2.1 Z9) |

The presets, blobs and lists it is built from are committed test data under `fixtures/zapret2/`; see
that directory's README for their provenance, their digests and the reason the source is
`zapret2-youtube-discord` rather than ZapretGUI.

## Building and checking

```
just zapret-pack-build                 # rebuild the pack and the golden IR, in place
just zapret-pack-check                 # rebuild in memory and compare with the committed artifacts
```

Both are thin wrappers over `cargo run -p xtask --locked -- zapret-pack[-check]`, whose defaults are the
committed fixtures, so they download nothing. The two are one statement: `build` writes, `check` asks
whether this checkout still produces exactly these bytes — §22.7's reproducibility requirement in the
form CI can run. **CI does not run `build`**: editing the artifact by hand is forbidden, and a
maintainer regenerating it is the only way it changes.

`--presets-dir` and `--assets-dir` exist for the one case that reads something else: re-vendoring from a
fresh clone.

### What the pack holds

| | |
|---|---|
| strategies | 19, all `flowseal-z2-*` |
| asset lines | 59 — 41 payloads, 16 hostlists, 2 ipsets |
| deflated size | 110 275 bytes (the cap is 8 MiB; raising it is an ADR) |
| `sort_order` | 1010–1190, inside the `flowseal-z2` band |
| `pack_id` | `2026.10.6` |
| source | `zapret2-youtube-discord@7d5aec1bc7a8693dd20628f36ed40fb3d6897fc5`, MIT |
| Lua pin | `1.0.5.2`, `lua_compat 6` |

## The format

One JSON object per line, raw-deflate compressed, in a fixed order: the header, then every asset, then
every strategy. The order is fixed so that a rebuild is comparable byte-for-byte and a `git diff` of a
re-run is empty when nothing changed.

```jsonl
{"pack":"zapret-pack","format":1,"id":"2026.10.6","source":{"repo":"…","commit":"…","license":"MIT"},"lua":{"version":"1.0.5.2","compat":6}}
{"t":"asset","sha256":"…","kind":"payload","name":"tls_clienthello_www_google_com.bin","b64":"…"}
{"t":"strategy","slug":"flowseal-z2-general-alt","name":"general ALT","sort":1010,"label":"flowseal","spec":{…}}
```

Three facts about it that are load-bearing:

1. **The `lua.compat` is checked at install.** A pack built for another Lua names functions the running
   image does not have, and installing it would produce strategies that start and do nothing. The
   install refuses it before anything is written (`neko-control::ZapretService::pack_install`).
2. **Assets are keyed by digest, not by name.** Eleven of the 52 fixture blobs are byte-identical
   aliases of another, so the 52 files the presets reference collapse to the 41 payload lines above;
   the hostlists are the same arithmetic against a smaller corpus. That is safe only because the catalog is
   content-addressed: the install writes `assets/<digest>`, and the exit materialises every referenced
   *name* out of it (`neko-runtime::zapret::assets::materialise`). The vertical-slice test asserts that
   every asset name a packed strategy references is readable that way.
3. **The strategy `id` is derived from the slug**, not minted: SHA-256 of the slug, first 16 bytes,
   stamped as a v8 UUID. A UUIDv7 would differ on every build and make the artifact unreproducible for
   a reason nothing in a diff would show.

To read a diff of the artifact without inflating it by hand, `xtask zapret-pack --dump` prints the
decoded records after writing.

## The allowlist and its bands

`sort_order` is shared by the whole strategy list, not owned by the pack (§2.1 Z4), so the fence posts
live in `curated.toml` as data and every entry is checked against its own band:

| Band | `sort_order` | Filled by |
|---|---|---|
| `flowseal-z1` | 0–999 | the `.bat` corpus, converted by `nekotui zapret import` |
| `flowseal-z2` | 1000–1999 | **this pack** |
| `curated-z2` | 2000–2999 | hand-picked non-Flowseal presets — **empty, and that is a measurement** |
| user/imported | 3000+ | `Manual`, `Imported`, `BatConvert` |

An entry is refused, not dropped, when its slug does not match its own `<source>-<engine>-<name>`, when
two entries share a slug, or when its `sort` falls outside its band. A strategy whose assets do not
resolve is **excluded** with a table naming every missing file (G6, §10.3); every other gate refuses the
whole build, because a converter that cannot read an allowlisted preset is a bug to fix rather than to
skip.

## Why `curated-z2` is empty

Every preset outside the Flowseal lineage in every corpus the vendoring collection holds fails a gate.
The counts, measured with the real gate code:

| Corpus | Presets | First gate that refuses them |
|---|---|---|
| ZapretGUI `winws2` | 129 | 30 fail G2 (Lua functions the pin does not have), 3 fail G3 (direction), 75 fail G4 (the «game filter» window) — and the 21 survivors are all `general*`, i.e. this pack |
| ZapretGUI candidacy | 21 | all 21 also need 3 lists that exist only inside ZapretGUI's installer — see `upstream/zapret2-youtube-discord.toml` |
| netzapret `presets/` | 17 | 13 fail G2, 3 fail G4, 2 fail G1 (flags the parser does not know) |
| `07-zapret2-youtube-discord` | 70 | 49 fail G2/G4; the 21 that pass are the `general*` family, of which 19 are the MVP allowlist |

To show it for one file — the largest and most interesting, netzapret's `Universal V10`:

```
$ cargo run -p xtask -- zapret-pack --presets-dir <clone> …
Error: InvalidArgument: netzapret-z2-universal-v10 fails G2:
  `hostfakesplit_multi` is not in the pinned zapret2 Lua index (lua_compat_ver 6)
```

and with a probe index that admits that function, the next refusal is G4: `the tcp window covers 65094
ports, above the 10000 cap` (`--wf-tcp-out=80,443-65535`). After that, G6 would refuse it for 24 of its
62 lists, which are not in netzapret's own checkout either. `Universal V10` also calls
`tls_multisplit_sni`, `tls_fake_flood` and `tls_aggressive` — none of them in the pinned Lua — and two
of its `--lua-init` modules (`fakemultisplit.lua`, `fakemultidisorder.lua`) do not exist anywhere.

None of those gates can be relaxed by an allowlist entry: G4's cap and G2's index are ours to change
only by an ADR (§22.3, §22.10), and G6 is explicit that a list from another vendor may never be
substituted for the one a preset names.

## The relationship to `just zapret-ctr-setup`

They are **additive** and there is **one source of truth per tier**:

| | z1 | z2 |
|---|---|---|
| where the strategies come from | `fixtures/zapret/bat`, converted by the product | this pack, built by `xtask` |
| how they are installed | `zapret-ctr.sh import` → `nekotui zapret import` | `zapret-ctr.sh pack-install` → `nekotui zapret pack install` |
| `source` column | `BatConvert` / the `.bat` file | `Pack { slug, pack_id, … }` |
| group | `zapret` | `zapret` — the same one |

The two paths write different rows and neither can affect the other: the pack reconciles by
`provenance.slug` and touches only rows whose provenance is `Pack`; the importer's rows keep their ids.
They share a group on purpose — the group is what a user browses, and what tells a z1 strategy from a z2
one is its engine family and its badge, not which list it happens to live in.

**The recipes compose both, and that is deliberate.** The two *script commands* are separate because the
two tiers have separate sources of truth; the *recipes* a user runs are not, because "the strategies are
missing" means both engines. So `just zapret-ctr-setup`, `just zapret-ctr-import` and
`just zapret-ctr-import-app` each run `import` **and** `pack-install`, and `just zapret-ctr-pack-install`
is the z2 half alone for when only it needs refreshing. A home prepared by `import` alone holds the
Flowseal-z1 rows and none of the zapret2 ones — which is exactly the report this pairing fixes.

The pack's own `lua.compat` is still checked against the Lua the binary was built with before anything
is written (`neko-control::ZapretService::pack_install`), so the ordering the handbook's §20.3 first-run
install describes is preserved whether the install is driven by a recipe or, later, by the binary.

The z2-specific recipe is `zapret-ctr-build`, which fetches `nfqws2` and its `lua/` into the exit image;
until that image exists there is nothing for a z2 strategy to run in, and `just zapret-ctr-doctor`
reports the mismatch.
