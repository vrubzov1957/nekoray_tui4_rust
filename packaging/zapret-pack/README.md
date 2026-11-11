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
| deflated size | 111 193 bytes (the cap is 8 MiB; raising it is an ADR) |
| `sort_order` | 1010–1190, inside the `flowseal-z2` band |
| `pack_id` | `2026.11.2` |
| source | `zapret2-youtube-discord@7d5aec1bc7a8693dd20628f36ed40fb3d6897fc5`, MIT |
| Lua pin | `1.0.6`, `lua_compat 6` |

### The one local correction (`2026.11.2`)

`2026.10.6` → `2026.11.2` is a **content** revision: the pinned source is unchanged, and one preset
was corrected here. `general FAKE TLS AUTO v2` forged `tcp_ack=-66000` on twelve steps and carried no
`tcp_ts_up`, while its sibling `general FAKE TLS AUTO` carries it on all twelve.

That is not cosmetic. `nfqws1` did not preserve TCP option order, so the timestamp option always came
first and Linux dropped a valid-seq/invalid-ack segment; `nfqws2` preserves the order, and the drop
happens only when the option leads — which is the whole reason `tcp_ts_up` exists
(`docs/manual.md:3616,3629`, `lua/zapret-lib.lua:923`). Without it the forged segment is accepted and
the split it is meant to protect is defeated. `rawsend_dissect_segmented` applies the desync's own
arguments as fooling when no explicit set is passed (`zapret-lib.lua:1235-1236`), so the flag is
consumed by `multidisorder` exactly as it is by `fake`.

The correction is twelve `:tcp_ts_up` tokens in the community's own dialect, and it is held in place
by `scripts/zapret-z2-port-lint.py` rule **P2**, which fails on any preset that forges an ack without
it — including a preset arriving from a future re-vendor. The deviation is listed in
`fixtures/zapret2/README.md` with the new digest, because the corpus README's "verbatim" claim has to
stay true.

The id is bumped rather than kept because `pack_install` reconciles by slug: with the old id a
catalog holding the previous bytes would be told `19 unchanged` while the artifact in hand says
something else.

## `2026.11.2` → `2026.11.3`: six presets corrected, and what they had in common

The first correction above fixed a preset that *fooled nothing*. This one fixes six that **broke the
traffic they were meant to unblock**: all six measured `harmful 0/9` — every probe answered on the
machine's own path and none through the strategy — and all six answered `google 200` once the
argument below was removed or changed. The pairs are in
`docs/iteration_reports/nekotui-rs-iteration-70-report.md` §20 and the decision is `ADR-0199`.

**Three presets forged a header field on the real payload.** `general ALT11` and
`general FAKE TLS AUTO ALT3` carried `repeats=8:tcp_ts=-600000` on six `multisplit` steps;
`general FAKE TLS AUTO v2` carried `tcp_ack=-66000:tcp_ts_up:repeats=11` on six `multidisorder`
steps. Both functions transmit `desync.dis.payload` — the real bytes — and both call
`rawsend_payload_segmented` with no options argument, so `rawsend_dissect_segmented` applies
`desync_opts(desync)`, the whole fooling set, to them (`zapret-lib.lua:1233`,
`zapret-antidpi.lua:483`). `tcp_ts` rewrote the real segment's timestamp, `tcp_ack` forged its
acknowledgement; the flow stalled or was reset. Only that one argument was removed in each case:
`repeats` on a real step measured harmless, both in `general FAKE TLS AUTO ALT2` (which carries
`repeats=8` on six `multisplit` steps and measures `reachable 9/9`) and in `general ALT11` itself
(`repeats=8` kept, `tcp_ts` removed, `google 200` three times).

**Three presets parked a fake inside the stream.** `general ALT8`, `general FAKE TLS AUTO ALT` and
`general SIMPLE FAKE ALT` carried `tcp_seq=2`; they now carry `tcp_seq=1000`. The receiver keeps
whichever segment arrives first, so a fake shifted by two bytes overlaps the real payload by all but
two and *is* the payload. The corpus contains both values and both outcomes — every preset using `2`
measured `harmful`, every preset using `1000` (`general ALT4`, `general FAKE TLS AUTO ALT2`) measured
`reachable 9/9` — so the threshold is a measurement rather than a theory.

Rules **P5** and **P6** in `scripts/zapret-z2-port-lint.py` refuse both shapes. A mutation probe over
a copy of the corpus with the corrections reverted produces 29 findings across five presets (16 P5,
13 P6) and turns the summary line from `22 of 22` to `17 of 22`, so the rules are not vacuous.

The same bump records the two presets the allowlist leaves out. `general ALT9 1.9.4` and
`general ALT9 1.9.5` are the only members of the 21 that pass every gate which this pack does not
ship, and the reason is a **naming** rule (§1.2: «no version in the name») rather than a gate. They
are not missing from the catalog: `curated-zapretgui-z2.toml` installs the same two names on the same
engine at sort 4000/4010, `known-duplicates.toml` records that the pair is one lineage, and both
measured `reachable 9/9`. So the `flowseal·z2` band is nineteen rows with no ALT9 by design, and ALT9
on `nfqws2` appears under `[zapretgui]`.


## The format

One JSON object per line, raw-deflate compressed, in a fixed order: the header, then every asset, then
every strategy. The order is fixed so that a rebuild is comparable byte-for-byte and a `git diff` of a
re-run is empty when nothing changed.

```jsonl
{"pack":"zapret-pack","format":1,"id":"2026.11.2","source":{"repo":"…","commit":"…","license":"MIT"},"lua":{"version":"1.0.6","compat":6}}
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
| `flowseal-z2` | 1000–1199 | **this pack** |
| `bobr-z2` | 1200–1299 | `curated-bobr.toml` |
| (appended) | 1300–2999 | `import-suppliers` — the other suppliers' z1, at `MAX(sort_order)+10` |
| `curated-z2` | 3000–3999 | hand-picked non-Flowseal presets — **empty, and that is a measurement** |
| `zapretgui-z2` | 4000–4099 | `curated-zapretgui-z2.toml` |
| user/imported | 4100+ | `Manual`, `Imported`, `BatConvert` |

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
| `07-zapret2-youtube-discord` | 70 | 49 fail G2/G4; the 21 that pass are the `general*` family, of which 19 are the MVP allowlist — the two left out are `general ALT9 1.9.4`/`1.9.5`, excluded by §1.2's naming rule and shipped by the ZapretGUI pack instead |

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
