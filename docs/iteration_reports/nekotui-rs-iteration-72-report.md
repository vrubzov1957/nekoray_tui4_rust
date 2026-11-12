# Iteration 72 — the Flowseal pack is ours, and the vendor tree says so

**Iteration:** 72 · **Base:** `main` @ `57ea9d5` (iteration 71) · **Date:** 2026-11-12
**Working document:** `docs/working/nekotui-rs-iteration-72-working.md`

## 1. What was asked

Four things, in the maintainer's order:

1. Remove every link and channel to the untrusted `git.zapret.moe` host from the repository. Do not
   delete strategies yet — first stop pointing at the source.
2. Make the official Flowseal repository the reference for `curated-bobr.toml`, and detach vendoring
   and auto-replacement from the old host. Our repository becomes the source of truth for the
   community zapret2 set. Links to the original Flowseal zapret1 corpus stay for reference.
3. Add the missing Flowseal `ALT9`, `ALT12` and `ALT13` to the zapret2 set.
4. Deduplicate the ZapretGUI branches: keep Flowseal zapret1, our zapret2 port of it, and bobr; keep
   only a few ZapretGUI presets that add something genuinely useful for desync and YouTube access.
   `known-bad.toml` and `known-duplicates.toml` are temporary and are not to be edited.

Then, while doing it: put the vendoring/seeding tree back in order, because the old layout mixed a
pre-container installer corpus, Flowseal's pack and ZapretGUI's pack in one directory and produced
exactly the confusion where `ALT9` "lived in the ZapretGUI source".

## 2. `original_bolvan*` — checked, and not bol-van's

The nine `original_bolvan*` presets in the installer corpus are **not** upstream bol-van presets.
Their headers read `Description: Imported from bat/original_bolvan*.txt`, i.e. ZapretGUI converted a
`.bat` it authored; bol-van's `zapret` publishes no such preset collection. The `AUTHOR: bol-van`
line is an attribution inside a ZapretGUI file, not provenance. They are therefore part of the
ZapretGUI corpus, and with the rest of it they went to quarantine. No `bolvan` supplier remains.

## 3. Deduplication, measured

`scripts/zapret-z1-dedup.py` (new) reads the catalog's own IR and ranks every non-Flowseal `nfqws1`
row against the 22 Flowseal rows:

* `tokens` — Jaccard over flattened IR facts (window, filters, ops, asset names);
* `ops` — Jaccard over per-profile op sets (mechanism independent of coverage);
* `exact` — identical IR after the regenerated id/name/description are stripped.

On the live 193-row catalog: **0 exact copies**, **0 rows at token Jaccard ≥ 0.80**, and **every**
ZapretGUI row shares its mechanism (`ops` = 1.000) with a Flowseal row. That is the shape of the
inflation: the same recipe, renamed, re-windowed, duplicated as `_allsites` (0.984–0.985 tokens
against its twin), and duplicated again as a 40-profile `(game filter)` copy. For example
`general ALT11 1.9.9a` and `general ALT12 1.9.9a` are 0.954 tokens apart — one strategy with two
names.

Tester availability (9 probes) separates the two groups cleanly: ZapretGUI's corpus is mostly 2–6/9
(`alt3_game` 2/9, `alt3_lol11` 2/9, `alt5` 3/9, `general SIMPLE FAKE ALT 1.9.9a` 3/9), while the few
that reach 9/9 are the ones with a mechanism Flowseal does not carry.

Kept, and only these four:

| Preset | Why | Measured |
|---|---|---|
| `discord_voice_dtls` | the only `fake,tamper` + `fake-discord` recipe for Discord voice UDP 50000–50099 | 4/9, Discord partial — kept for coverage |
| `FLARE1` | Cloudflare WARP endpoints, `rnd,padencap`, `quic_4.bin` | 9/9 |
| `YTDisBystro_31_1` | `syndata` + `dup=2,cutoff=n3` for RTMPS YouTube and the Russian CDN lists | 9/9 |
| `datanoackpadencapmidsldwssize` | `udplen-pattern` and `--wssize=1:6`, neither in the Flowseal corpus | 9/9 |

Everything else moved to `tmp/iteration-72-quarantine/` (git-ignored, not deleted): 146 of the 149
z1 profiles, all 107 z2 profiles, and the two `general ALT9 1.9.4/1.9.5` z2 files after the surviving
one was promoted.

## 4. The Flowseal zapret2 set is now complete

`fixtures/zapret2/presets/flowseal/` has **23** presets — the 19 that were there plus `ALT9`,
`ALT12`, `ALT13` and `EXP`. No new payloads were needed: `ACTIVE_DISCORD_UDP.bin`, `stun.bin`, `stun2.bin`,
`tls_clienthello_sochi_park.bin`, `tls_clienthello_max_ru.bin` and the lists were already vendored.

* `ALT9` is one entry, not a 1.9.4/1.9.5 pair. The profile that targeted the old host (its
  `--name`, `--hostlist`) is removed, and the asset list went with it.
* `ALT12`, `ALT13` and `EXP` are ports of the Flowseal zapret1 `.bat` files. Their
  `%GameFilterTCP%`/`%GameFilterUDP%` profiles are not ported: the variable expands past the
  10 000-port capture cap, which G4 refuses.
* `scripts/zapret-z2-port-lint.py`: **24 of 24** presets (23 Flowseal + bobr) satisfy P1–P6.

`curated.toml` is pack `2026.11.5`: 23 strategies, 67 assets, 127 885 bytes. The bobr pack is
`2026.11.2-bobr`: 1 strategy, 8 assets, 11 610 bytes. Both `zapret-pack-check` runs report "up to
date".

## 5. The tree, split by role

```
fixtures/zapret/                 # z1 vendoring inputs
  bat/                           # 22 Flowseal .bat, tag 1.10.3
  bat-parity/, toml/, assets/    # golden converter fixtures
  profile/zapretgui/             # the 4 salvaged profiles

fixtures/zapret2/                # z2 vendoring inputs (our ports)
  presets/flowseal/              # 22
  presets/bobr/                  # 1
  assets/, lua/, ir/, ir-bobr/

packaging/zapret-pack/
  flowseal/curated.toml          # allowlist + reference pin
  flowseal/pack-v1.jsonl.deflate # embedded in the binary
  bobr/curated.toml
  bobr/bobr-v1.jsonl.deflate     # installed with --file
  lua-index.txt, README.md
  known-bad.toml, known-duplicates.toml   # untouched this iteration
```

One pack, one provenance; one directory per role. The seed pipeline is
`import` → `pack-install` → `pack-install-bobr` → `import-suppliers`;
`pack-install-zapretgui` and its pack are gone from the scripts, the recipes and the pipeline.
`import-suppliers` now walks `fixtures/zapret/profile/<supplier>/` and tells the importer the
supplier explicitly, instead of inferring it from a file-name prefix in a 149-file installer dump.

## 6. Untrusted references

Removed from code, scripts, manifests and data:

* `upstream/zapret2-youtube-discord.toml`, `upstream/zapretgui.toml`, `upstream/zapretgui-z2.toml`
  → replaced by `upstream/flowseal-z2.toml`, which names the official Flowseal repository **for
  reference only** and records `revision = "local-flowseal-z2-1.10.3"` — a local marker, because the
  ported text is ours and no upstream commit contains it. Nothing fetches or self-replaces from it.
* `curated.toml` and `curated-bobr.toml` sources → the same Flowseal reference.
* `THIRD_PARTY_NOTICES` → the zapret2 section now says the text is maintained here and only the
  Flowseal lineage is the reference.
* `fixtures/zapret2/assets/lists/git-zapret-moe.txt` → removed with the ALT9 profile that named it.
* Test fixtures in `z2preset.rs`, doc comments in `pack.rs`, the label table in `compile_nfqws2.rs`
  → neutral (`list-test.txt`, `example.com`, `profile-a`).

Old iteration reports and architecture documents still contain the host name. That is deliberate and
deferred: they are historical records of what was measured, and rewriting them now would erase the
ZapretGUI context the maintainer asked to decide about separately. The live pack README and fixture
README also still describe the old layout; they are the next documentation pass, not a code
dependency.

## 7. Files

| File | Change |
|---|---|
| `fixtures/zapret/corpus/winws1`, `corpus/winws2` | removed from the tree (quarantined) |
| `fixtures/zapret/profile/bolvan` | removed (quarantined) |
| `fixtures/zapret/profile/zapretgui/` | `discord_voice_dtls` + three salvaged profiles |
| `fixtures/zapret2/presets/flowseal/general ALT9.txt` | promoted from the ZapretGUI pair, host profile removed |
| `…/general ALT12.txt`, `…/general ALT13.txt` | new ports |
| `fixtures/zapret2/presets/zapretgui/`, `fixtures/zapret2/ir-zapretgui/` | removed |
| `packaging/zapret-pack/flowseal/` | `curated.toml`, `pack-v1.jsonl.deflate` |
| `packaging/zapret-pack/bobr/` | `curated.toml`, `bobr-v1.jsonl.deflate` |
| `packaging/zapret-pack/curated-zapretgui-z2.toml`, `zapretgui-z2-v1.jsonl.deflate` | removed |
| `upstream/flowseal-z2.toml` | new reference manifest |
| `upstream/bobr.toml`, `upstream/tachyon.toml` | reference updated |
| `crates/neko-import/src/zapret/{z2preset,batconv,test_support,pack}.rs` | neutral fixtures, `bolvan` removed, corpus tests replaced |
| `crates/neko-control/src/zapret.rs`, `tests/zapret_slice.rs` | embedded pack path, 22-strategy counts, profile-corpus tests |
| `crates/neko-runtime/src/zapret/compile_nfqws2.rs` | neutral label fixture |
| `tools/xtask/src/{zapret_pack,main}.rs` | new pack and manifest defaults |
| `scripts/zapret-ctr.{sh,ps1}` | `pack-install-zapretgui` removed; `import-suppliers` reads profiles only |
| `scripts/zapret-vendor-copy.py` | preset corpora removed from its scope |
| `scripts/verify-static.py` | new paths and pin markers |
| `scripts/zapret-z1-dedup.py` | new measurement script |
| `justfile` | paths, pipeline, ZapretGUI recipes removed |
| `THIRD_PARTY_NOTICES` | zapret2 provenance rewritten |
| `docs/working/nekotui-rs-iteration-72-working.md`, this report | paperwork |

## 8. Checks

| Check | Result |
|---|---|
| `cargo check --workspace --all-targets --locked` | exit 0 |
| `cargo test --locked -p neko-import -p neko-control` | **all green**: 223 import, 177+16+6+19+2+9+7 control, 0 failed |
| `cargo fmt --all -- --check` | clean |
| `scripts/zapret-z2-port-lint.py` | **24 of 24** presets satisfy P1–P6 |
| `xtask zapret-pack` / `zapret-pack-check` | `2026.11.5`, 23 strategies, 67 assets, 127 885 B, up to date |
| bobr pack build / check | `2026.11.2-bobr`, 1 strategy, 8 assets, 11 610 B, up to date |
| `scripts/verify-static.py` | **238 passed, 0 failed, 1 warned** (the standing build-cache notice) |

Not measured in this iteration: the four new z2 ports were not run through a container exit, so
`ALT12`/`ALT13`/`EXP` have no availability figure yet. `ALT9`'s `9/9` comes from the identical 1.9.5 body
measured in iteration 70. The lint and the pack gates prove the presets load and every asset
resolves; they do not prove the network outcome.
