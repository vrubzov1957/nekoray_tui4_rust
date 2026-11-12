# Iteration 72 — working notes

Topic: get the vendoring/seeding tree back in order, drop the untrusted zapret.moe lineage
from the product inputs, finish the Flowseal z2 set, and keep only what is genuinely ours.

Status: done; report in `docs/iteration_reports/nekotui-rs-iteration-72-report.md`. Old architecture/iteration docs are deliberately **not** rewritten in this
pass — they still describe the ZapretGUI-era layout and will be decided separately.

## 1. What the maintainer asked for

| # | Request | State |
|---|---|---|
| 1 | Remove every link/channel to the untrusted zapret.moe host from the repository; do not delete strategies yet | done — code/scripts/manifests/data |
| 2 | `curated-bobr.toml` points at the official Flowseal z1 repository for reference | done |
| 3 | Our repository is the source of truth for the z2 community set; add the missing Flowseal `ALT9`, `ALT12`, `ALT13` | done — 23-preset pack (`EXP` added too) |
| 4 | Deduplicate the ZapretGUI branches: keep Flowseal z1, our z2 port of all of it, and bobr; salvage only a few genuinely useful presets | done — 149/107 quarantined, 4 kept |
| 5 | Do not touch `known-bad.toml` / `known-duplicates.toml` — temporary files, written under the old assumption | done (hands off) |
| 6 | Check whether the `original_bolvan*` presets are genuine upstream | done — **they are not** |
| 7 | Separate vendoring inputs, Flowseal seeding/packing and other-strategy seeding/packing (deflate json) so nothing is mixed up again | done — `flowseal/` + `bobr/`, no ZapretGUI pack |

## 2. `original_bolvan*` — the answer

They are **not** bol-van's. Their headers say `Description: Imported from bat/original_bolvan*.txt`,
which means ZapretGUI converted a `.bat` of that name; bol-van's `zapret` publishes no such preset
collection, and the files carry ZapretGUI's own `BuiltinVersion`/`IconColor` header and its
hand-written variants (`_badsum_1`, `_lite`, `_test`). The `AUTHOR: bol-van` line is an attribution
inside a ZapretGUI-authored file, not provenance from bol-van's tree.

Decision: treat them as part of the ZapretGUI corpus. No `bolvan` supplier, no separate vendor
branch. The one recipe worth keeping is already represented by the salvaged profiles (§4), and the
old `profile/bolvan/` fixture goes to quarantine.

## 3. Measured dedup signal

`scripts/zapret-z1-dedup.py` ranks every non-Flowseal `nfqws1` row against the 22 Flowseal rows using
the catalog's own IR:

* `tokens` — Jaccard over flattened IR facts (window, filters, ops, asset names).
* `ops` — Jaccard over the per-profile op sets (mechanism only).
* `exact` — identical IR after the regenerated id/name/description are stripped.

Measured on the live catalog (193 rows): **0 exact copies**, **0 rows at token Jaccard ≥ 0.80**, but
**every** ZapretGUI row shares its mechanism (`ops` = 1.000) with a Flowseal row. That is the shape
of the artificial inflation: same desync recipe, renamed, re-windowed, duplicated as `_allsites`,
duplicated again as a 40-profile `(game filter)` copy. Within ZapretGUI, several pairs are literally
the same file (`alt4_190b` vs `alt4_190b_allsites` = 0.984 tokens; `alt_faketlsautoalt2_190b` vs its
`_allsites` twin = 0.985; `general ALT11 1.9.9a` vs `general ALT12 1.9.9a` = 0.954).

Tester availability (9 probes: Discord, YouTube, Google, Cloudflare + partial groups):

| Band | Typical | Examples |
|---|---|---|
| Flowseal z1, useful | 7–9/9 | `general ALT9` 9/9, `general ALT4` 9/9, `general SIMPLE FAKE` 9/9 |
| ZapretGUI, mostly dead | 2–6/9 | `alt3_game` 2/9, `alt3_lol11` 2/9, `alt5` 3/9, `general SIMPLE FAKE ALT 1.9.9a` 3/9 |
| ZapretGUI, genuinely reachable | 9/9 | `FLARE1`, `datanoackpadencapmidsldwssize`, `YTDisBystro_31_1`, `Shigulovski` |

## 4. What is salvaged

Four ZapretGUI profiles only, each with a mechanism Flowseal does not carry and a measured 9/9 or a
unique coverage:

| Preset | Why it stays | Measured |
|---|---|---|
| `discord_voice_dtls` | only `fake,tamper` + `fake-discord` recipe for Discord voice UDP 50000–50099 | 4/9, `Discord` partial — kept for coverage, not for the score |
| `FLARE1` | Cloudflare WARP endpoints, `rnd,padencap`, `quic_4.bin` | 9/9 |
| `YTDisBystro_31_1` | `syndata` + `dup=2,cutoff=n3` for RTMPS YouTube and the Russian CDN lists | 9/9 |
| `datanoackpadencapmidsldwssize` | `udplen-pattern` and `--wssize=1:6`, neither in the Flowseal corpus | 9/9 |

Everything else moves to `tmp/iteration-72-quarantine/` (git-ignored, not deleted).

## 5. Target layout

The old tree mixed three different things in one directory and one flat corpus. The split is by
**role**, not by supplier:

```
fixtures/zapret/                 # z1 vendoring inputs, official Flowseal
  bat/                           # 22 Flowseal .bat (tag 1.10.3)
  bat-parity/, toml/, assets/    # golden/converter fixtures
  profile/<supplier>/            # hand-picked non-Flowseal z1 profiles (small, explicit)

fixtures/zapret2/                # z2 vendoring inputs, our ports
  presets/flowseal/              # every Flowseal strategy on nfqws2, ALT9/12/13 included
  presets/bobr/                  # Flowseal ALT13 + our Lua timer
  assets/, lua/, ir/, ir-bobr/

packaging/zapret-pack/
  flowseal/curated.toml          # allowlist + source reference
  flowseal/pack-v1.jsonl.deflate # embedded in the binary
  bobr/curated.toml
  bobr/bobr-v1.jsonl.deflate     # installed with --file
  lua-index.txt, README.md
  known-bad.toml, known-duplicates.toml   # temporary; untouched this iteration
```

Rules that follow from the split:

* **One pack = one provenance.** Flowseal z2 and bobr live in separate directories, each with its
  own `curated.toml` and artifact. A strategy that is a Flowseal port never lives under another
  supplier just because its file name collided.
* **ALT9 is Flowseal z2.** The 1.9.4/1.9.5 pair is the same preset with a version suffix; it is one
  entry, `general ALT9`, in the Flowseal z2 pack. There is no `zapretgui-z2` pack and no
  `[zapretgui]` z2 band.
* **Vendoring inputs are not seeding inputs.** `fixtures/` holds bytes copied from a pinned source;
  `packaging/` holds what is installed. `import` reads `fixtures/zapret/bat`, `import-suppliers`
  reads `fixtures/zapret/profile/<supplier>`, the packs read `fixtures/zapret2/presets`.
* **No fetch and no replacement from an untrusted source.** Manifests name the official Flowseal
  repository for reference only; nothing in the build downloads or self-updates from it.

## 6. Pipeline after the split

```
import              Flowseal z1 (.bat)                    -> band 0–200
pack-install        Flowseal z2 (embedded)                -> band 1000–1199
pack-install-bobr   bobr z2 (--file)                      -> band 1200–1299
import-suppliers    salvaged profiles, per supplier       -> appended
```

`pack-install-zapretgui` is removed from the scripts, the recipes and the pipeline.

## 7. Checks to run

* `scripts/zapret-z2-port-lint.py` — the 22 Flowseal z2 presets must satisfy P1–P6.
* `scripts/zapret-z1-dedup.py` — re-run after the purge to prove no Flowseal duplicate remains.
* `cargo fmt --all -- --check`, `cargo check --workspace --all-targets --locked`.
* `cargo test --locked -p neko-import -p neko-control`.
* `just zapret-pack-check` for both packs.

## 8. What the checks actually reported

| Check | Result |
|---|---|
| `cargo check --workspace --all-targets` | clean; workspace version moved to `0.1.72` |
| `cargo test --locked -p neko-import -p neko-control` | all green (223 import + 177/16/6/19/2/9/7 control) |
| `cargo fmt --all -- --check` | clean |
| `scripts/zapret-z2-port-lint.py` | 24 of 24 (23 Flowseal + bobr) |
| flowseal pack | `2026.11.5`, 23 strategies, 67 assets, 127 885 B |
| bobr pack | `2026.11.2-bobr`, 1 strategy, 8 assets, 11 610 B |
| `scripts/verify-static.py` | 238 passed, 0 failed, 1 standing build-cache warning |

## 9. Deliberately not done

- `known-bad.toml`, `known-duplicates.toml` untouched, as asked.
- Old architecture/iteration docs, the two fixture READMEs and the pack README still describe the
  ZapretGUI-era layout. Deferred so the ZapretGUI context is not overwritten before the maintainer
  decides what to keep.
- No container-exit measurement of the new `ALT12`/`ALT13` ports; lint and pack gates only.
