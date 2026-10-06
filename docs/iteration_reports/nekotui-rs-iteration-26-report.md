# nekotui-rs — iteration 26 report (Z2-3: the vendored strategy pack, and two maintainer questions answered)

**Status: MET on everything that does not need a container image or a third party's network.**

**Base:** `b4c10bb`. **New ADR:** `ADR-0081`, `ADR-0082` (both Accepted). **Schema version:** `12`,
unchanged — Z2-3 writes no schema.

**What is new in the product:** 19 zapret2 strategies that reach a user offline, through a
reproducible artifact the product builds from a committed corpus, with a parser that refuses what it
cannot faithfully convert and eight gates that say why.

**The headline is not a feature count but an answer.** Iteration 25 left two questions open
("оцени сам / реши сам"), and the second one turned out to be answered by a measurement and an ADR
with **zero lines of code**; the first one turned out to be answered by a **pivot**: the corpus the
handbook assigns to the pack is the one corpus that cannot be vendorable on this machine, and the
corpus that *can* is a different repository. Both answers are recorded, and the second one changed the
plan's source while keeping its strategy family.

**Not verified, and said so:** `zapret2-lint` — running the real `nfqws2 --dry-run` for every packed
strategy — has not run, because it needs the exit image and building one needs the carrier. And a live
`usque register` / `warp=on` remains unauthorised since iteration 22; `VARIANTS` stays empty.

---

## 1. Why this slice

Iteration 25 closed W-3 and named Z2-3 next, with two questions delegated. Z2-3 is the step where the
strategy catalogue stops being «what the Flowseal `.bat` corpus happens to contain» and becomes «what
this product decides to ship»:

* **Handbook §5 Z2-3** wants a parser, a packer, an allowlist, a reproducible artifact and an idempotent
  install.
* **The maintainer's first question** was about *which* strategies to vendor and how to name them, and
  about the layout of a vendored clone. Naming is not cosmetic: §10.5 reconciles a pack install by
  `provenance.slug`, so a slug is an identity that survives a re-vendoring. A convention would have
  changed every stored strategy's identity the first time somebody renamed a file.
* **The maintainer's second question** was «как запускать WARP»: they wanted a virtual group with a
  `warp` row and «выделенный aux socks порт, как у серверов и zapret-стратегий», and did not yet
  understand what WARP actually is.

Neither question blocks the other half of the iteration, so both were answered first and are recorded
as decisions rather than as code.

## 2. What was done

### 2.1 The parser — `crates/neko-import/src/zapret/z2preset.rs`

One flag per line, `--new`-separated profiles, converted into the existing §6.3 IR. It has **two entry
points**, and the reason is structural rather than stylistic:

* `scan(text, file)` answers «what would this preset need?» **without resolving anything** — the Lua
  functions it calls, the asset files a desync argument actually references, whether it asks for a
  direction the IR cannot express, and the port count of each half of its capture window.
* `parse(text, file, source, provenance, assets)` is the strict one: every referenced asset must
  resolve, or it is a located error.

Gating needs `scan` because G6 exists to *report* missing assets, and a gate that runs after a resolve
has already failed can never run for the case it was written for.

Three rules came out of measurement rather than from the handbook:

1. **A declared blob nothing references is not a requirement.** The corpus declares roughly 55
   `--blob=` lines per preset and opens about 8. Iteration 24's «42 missing blobs» counted
   declarations. `scan` counts references, so a strategy cannot be excluded over a file its source
   never opens.
2. **Engine-provided and Lua-defined blob names are not files.** `fake_default_tls`,
   `fake_default_http` and `fake_default_quic` are loaded by `nfqws2` itself (`nfq2/nfqws.c`,
   `ApplyDefaultBlobs`) — these became `neko_domain::zapret::ENGINE_PROVIDED_BLOBS` plus a new
   `Nfqws2BlobSource::Engine` variant that `parse` synthesises (so V5 can see the name) and that
   `compile_nfqws2` emits **nothing** for (so no `--blob=` is written; the engine would answer
   `duplicate blob name`). `fake_zero64` and `fake_unknown_256` are created by
   `lua/custom_funcs.lua`, which is **not** in the image's pinned `lua/`, so a reference to one fails
   **G2** — the gate reports it rather than the strategy starting an engine whose Lua has no such
   global.
3. **A profile is delimited by `--new`, not begun by `--name`.** ZapretGUI names every profile;
   `zapret2-youtube-discord` names **none** of them. A parser that required a name would have rejected
   the entire allowlist. An unnamed profile gets a synthesised positional name (`p1`, `p2`) because the
   IR needs one and the engine's `--name=` then carries it.

### 2.2 The pack — `crates/neko-import/src/zapret/pack.rs`

Raw-deflate JSON Lines: one header, then assets, then strategies. Eight gates:

| | Gate | On failure |
|---|---|---|
| G1 | syntax: the §10.1 flag allowlist, then V1–V6 on the built spec | refuse |
| G2 | every `--lua-desync` name is in the pinned index and not a debug module; no `custom_funcs.lua` blob | refuse |
| G3 | no `--in-range` but `x`, no `--wf-*-in`, no `circular` | refuse |
| G4 | a capture window exists and is ≤ 10 000 ports per transport | refuse |
| G5 | slug unique, slug derived from `<source>-<engine>-<name>`, `sort` inside its band | refuse |
| G6 | every reachable asset resolves, each ≤ 1 MiB | **exclude + table** |
| G7 | the deflated pack ≤ 8 MiB | refuse |
| G8 | every allowlist entry exists upstream | refuse |

G6 is the only gate that excludes rather than refuses, and that difference is the whole reason
`curated.toml` may name more strategies than the pack ships: an unresolvable asset is an upstream gap
to be reported, while a converter that cannot read a curated preset is a bug to fix rather than skip.

**Reproducibility needed one field fixed.** `ZapretStrategyId::new()` is a UUIDv7, so it differs on
every build; two builds of the same inputs first differed at byte 80 319 and nothing in a diff would
explain it. The id is now **derived from the slug** (SHA-256, first 16 bytes, stamped as a v8 UUID so it
declares that it is derived). Same inputs, same 102 707 bytes.

### 2.3 The surface — `xtask zapret-pack`, `xtask zapret-pack-check`, two `just` recipes

`tools/xtask/src/zapret_pack.rs` owns the *inputs* (where the preset text and the asset bytes are on a
checkout) and keeps the gates in the library where they can be unit-tested. The defaults are the
committed fixture corpus, so both commands download nothing. The build also writes the **golden IR**
(`fixtures/zapret2/ir/<slug>.json`, 19 files) — the middle of the handbook's «пресет → IR JSON → argv»
criterion — and the check compares it against a fresh build in **both** directions, because a missing
file breaks Z2-4 and an orphan file compiles a strategy the pack no longer ships.

`just zapret-pack-build` and `just zapret-pack-check` are handbook §17.1, with the additive-vs-z1
contract written at the recipe, because that is the question a reader of `justfile` will ask.

### 2.4 The corpus — `fixtures/zapret2/`, vendored from `zapret2-youtube-discord@7d5aec1`

19 presets (93 651 B), 52 payload blobs (30 354 B), 18 lists (247 218 B), 19 golden IR files
(552 020 B), plus `README.md` with per-file digests, the alias table and the refresh procedure.

### 2.5 The install — `neko-store`, `neko-control`, `bins/nekotui`

`DbHandle::zapret_pack_install` reconciles **by `provenance.slug`**, compares the stored IR with the id
normalised away (otherwise every re-install would look like a replacement), marks a slug the pack
dropped as `superseded` rather than deleting it, and never touches a row whose provenance is not
`Pack`. `ZapretService::pack_install` checks the pack's `lua.compat` against the Lua this binary was
built with **before** writing anything, and materialises every asset into the content-addressed
catalog. `nekotui zapret pack install --file … [--dry-run]`.

### 2.6 The z1 tier was not touched

`just zapret-ctr-setup` still converts the committed `.bat` corpus into the `zapret` group. The pack
installs into **the same group** from the other side. Neither writes the other's rows, neither deletes
anything, and one source of truth governs each tier: `zapret-ctr-setup` for z1, `zapret-pack-build` for
z2. What tells a z1 strategy from a z2 one is its engine family and (in Z2-4) its badge — not which
list it happens to live in. `scripts/zapret-ctr.sh` / `.ps1` and `packaging/zapret-ctr/**` are
byte-identical to the base commit.

## 3. Measured, not assumed

### 3.1 The pivot: ZapretGUI's corpus cannot be vendorable here

Handbook §1.4 assigned the pack's presets to ZapretGUI and their assets to the ZapretGUI **installer**,
with `P0` (that installer on the maintainer's disk) as a precondition. Both halves failed measurement:

* **The installer is not unpackable on this machine.** `Zapret2Setup_DEV_21_1_7_5.exe`, 36 464 460
  bytes, sha256 `8ab7a8f6386abedc6c17f86a24df29bda568c86fa15b3ceef88bdb55d7951f53`, matching the
  published `.sha256` — so the download is authentic and complete. It is Inno Setup 6.7.0 behind a
  custom loader: `innoextract` 1.9 reports `Unexpected setup loader revision: 2` and `Setup loader
  checksum mismatch!`, `7z` reports `Cannot open the file as an archive`. The previous release
  `21.1.1.5` fails identically, so this is not one bad build. No `wine`, `innounp`, `cabextract` or
  `binwalk` is available.
* **Even with it, the presets would not have been vendorable.** Of ZapretGUI's 129 `winws2` presets, 21
  pass G2–G4 — and those 21 are all `general*`, the Flowseal lineage. They need three list files,
  `git-zapret-moe.txt`, `discord-media.txt` and `google-backend.txt`, which exist in **no** checkout on
  this machine and in no upstream repository: they are installer payload.
* **`zapret2-youtube-discord@7d5aec1` is self-contained.** Measured over all 70 of its presets with
  its **own** `bin/` and `lists/`: **G2 20, G4 29, OK 21, G6 0**, `missing assets: {}`. The 21 that
  pass are the same `general*` family; 19 are the handbook's MVP allowlist, and the two excluded
  (`general ALT9 1.9.4/1.9.5`) are excluded by the handbook's own criterion — a version in the name.

**The cost is stated, not hidden.** This revision is older than ZapretGUI's: `BuiltinVersion: 2.11` and
six `--lua-init` modules against `2.42` and eight. The vendored strategies are the ports as this
upstream ships them, not as ZapretGUI last edited them. Recorded in
`upstream/zapret2-youtube-discord.toml`, in `ADR-0081`, and in the pack README.

### 3.2 The maintainer's doubt: «нету универсала — не поймём пока почему»

Answered by running the **real gate code** over the netzapret corpus, one preset per build
(`/tmp/z2net/run.sh`, a throw-away `curated.toml` per run), rather than by estimating:

| Presets | First refusal (pinned Lua index) | With a probe index admitting their Lua functions |
|---|---|---|
| 13 of 17 (`Universal V6…V11`, `Default v1–v5`) | **G2** — `hostfakesplit_multi` is not in the pinned index | **G4** — the `tcp` window covers 65 094 ports |
| `Universal V5`, `Universal V5 my`, `Universal V5 (game filter)` | **G4** — 65 094 ports | the same |
| `ALL TCP & UDP multisplit_stun` | **G1** — `--skip` is not in the §10.1 allowlist | the same |
| `Universal V8 diag` | **G1** — `--debug` is not in the allowlist | the same |
| `Default v1 (game filter)` | **G2** — `hostfakesplit_multi` | **G2** — `tls_aggressive` |

`Universal V10`, the file the maintainer attached, in full:

* **G2** — `hostfakesplit_multi` (18 of netzapret's 17 presets), `tls_multisplit_sni`, `tls_fake_flood`
  are that project's own `custom_funcs.lua`, not zapret2's. Its two `--lua-init` modules,
  `fakemultisplit.lua` and `fakemultidisorder.lua`, exist **nowhere** on this machine.
* **G4** — `--wf-tcp-out=80,443-65535` is 65 094 ports against a 10 000 cap; the UDP window is 65 093.
* **G6** — 24 of its 62 lists are absent from netzapret's own checkout: the `nz-*` names are created by
  its own `build.cmd:330` (`copy …\lists\nz-%%~nxF`, and the preset's comments say so), the source
  lists (`facebook.txt`, `github.txt`, `signal.txt`, …) are not in `config/lists`, and 14 of the missing
  names exist nowhere at all.

None of the three is fixable by an allowlist entry: G2's index and G4's cap are ours to change only by
an ADR (§22.3, §22.10), and G6 forbids substituting another vendor's list under a preset's own name.
The per-corpus counts are in `packaging/zapret-pack/README.md`, so the next reader gets a command
rather than an opinion.

A side effect worth recording: the first probe **failed on our own G5 check**, because the slug is
derived from `<source>-<engine>-<name>` and the source token was a directory name. That is the gate
working.

### 3.3 A subtlety that is easy to get wrong

The 52 fixture blobs hold **41 distinct digests**: eleven are byte-identical aliases of another file
(`fake_quic_2.bin` = `quic_1.bin` = `quic_initial_www_google_com.bin`, and eight more pairs). The pack
therefore carries one line per **digest** — 49 asset lines for 60 references. That is safe **only**
because the catalog is content-addressed: the install writes `assets/<digest>`, and the exit
materialises every referenced **name** out of it. A pack that keyed its asset table by name would leave
an alias's bytes unlisted, and the failure would appear at exit-plan time over a file no user ever
named. Both the pack-level invariant and the install-level one are asserted by tests.

## 4. Files changed

| Area | Files |
|---|---|
| **New** | `crates/neko-import/src/zapret/{z2preset,pack}.rs`, `tools/xtask/src/zapret_pack.rs` |
| **New (artifacts)** | `packaging/zapret-pack/{curated.toml,pack-v1.jsonl.deflate,README.md}` |
| **New (data)** | `fixtures/zapret2/{presets/flowseal/*,assets/bin/*,assets/lists/*,ir/*,README.md}`, `LICENSES/flowseal-zapret-discord-youtube.txt`, `upstream/zapret2-youtube-discord.toml` |
| **New (docs)** | `docs/adr/ADR-0081-*.md`, `docs/adr/ADR-0082-*.md`, this report, the working doc |
| **Changed** | `neko-domain/src/zapret.rs` (engine blobs, `Engine` variant, V5), `neko-runtime/src/zapret/compile_nfqws2.rs` (`Engine` emits nothing), `neko-store/{src/actor.rs,src/lib.rs}` (`zapret_pack_install`), `neko-control/{src/zapret.rs,src/lib.rs}` (`pack_install`, report, preview), `bins/nekotui/src/zapret.rs` (`pack install`), `crates/neko-control/tests/zapret_slice.rs`, `tools/xtask/{src/main.rs,Cargo.toml}`, `justfile`, `scripts/verify-static.py`, `THIRD_PARTY_NOTICES`, `CHANGELOG.md`, `project.json` |
| **Deliberately untouched** | `scripts/zapret-ctr.{sh,ps1}`, `packaging/zapret-ctr/**`, `crates/neko-tui/**`, `neko-api`, `crates/neko-runtime/src/warp/**`, `neko-control/src/warp.rs`, every migration |

`tools/xtask/Cargo.toml` gained two **path** dependencies (`neko-domain`, `neko-import`). No new
third-party crate was added anywhere, and no dependency arrow was reversed.

## 5. Architectural decisions

**ADR-0081 — a vendored strategy is named `<source>-<engine>-<upstream name>`, and its slug is its
file name.** The first token answers «кто это написал», the engine label answers «на чём это
выполнится», the upstream name answers «что это за стратегия у первоисточника». The engine is in the
**slug** only to separate two upstream presets of one lineage that run on different engines; the engine
of a stored strategy is the `engine_family` column, which exists for exactly that. Slugs are lowercase
ASCII `[a-z0-9-]`, because upstream names carry spaces, parentheses and Cyrillic. Also decided: one
directory per **source**; engine-builtin and Lua-defined blob names are not assets; and D12 resolves as
option **(c)** — ZapretGUI stays on the G6 exclusion table rather than being half-vendored.

**ADR-0082 — WARP is one sidecar on a computed loopback port, and the aux port comes for free.**
Measured in `usque` v4.2.1's own `--help`: there are several proxy modes (`socks`, `http-proxy`,
`l4-socks`, `l4-http-proxy`, `nativetun`, `portfw`) but they are **modes of one tunnel reading one
`config.json`** — one account, one device id, one access token. So «several parallel WARPs» is not a
feature but N copies of one device, and «choosing» is choosing the transport, which is the `VARIANTS`
table that already exists. The handbook's model is therefore right, and the maintainer's «выделенный
aux socks порт» is exactly what it already gives: the `WARP` row is an ordinary SOCKS row, so `+` and
`Shift+N` on it are the ordinary AUX listeners (W9). No new port pool, no new `ServerSpec`, no
coordinator change, and **`nativetun` stays a non-goal** (root on Linux, `wintun.dll` on Windows).

## 6. Checks

| Gate | Result |
|---|---|
| `cargo fmt --all -- --check` | clean |
| `cargo check --workspace --exclude nekotui-win-helper --all-targets --all-features --locked` | clean |
| `cargo test --workspace --exclude nekotui-win-helper --locked --no-fail-fast` | **987 passed, 1 failed, 1 ignored.** The one failure is `neko-platform`'s `tun_bypass::tests::the_rule_set_answers_the_platform_and_the_machine_separately` — environmental and pre-existing (it needs a container-router interface and colima is down); that file is untouched by this iteration. |
| New tests | **33** — 13 parser, 19 gates/pack, 1 vertical slice (`zapret install → pack install → reinstall`) |
| `cargo run -p xtask -- zapret-pack-check` | `fixtures/zapret2/ir is up to date (19 files)` / `packaging/zapret-pack/pack-v1.jsonl.deflate is up to date (19 strategies, 49 assets, 0 excluded, 102707 bytes)` |
| `python3 scripts/verify-static.py` | **165 passed, 1 failed** — the pre-existing «generated build caches» (`dist/` and `target/` exist on this machine; neither was created nor removed here) |
| `cargo clippy` on this iteration's files | **zero findings** in every file created or edited here. Workspace-wide `-D warnings` was already red at the base commit (167 findings in 48 files) and is unchanged outside this iteration's regions. |

Reproducibility was checked by building twice and comparing: identical bytes, and `zapret-pack-check`
agrees with the committed artifact and with all 19 golden IR files.

## 7. Exact commands

```
cargo fmt --all -- --check
cargo check --workspace --exclude nekotui-win-helper --all-targets --all-features --locked
cargo test  --workspace --exclude nekotui-win-helper --locked --no-fail-fast
cargo run -p xtask --locked -- zapret-pack-check
cargo run -p xtask --locked -- zapret-pack            # rebuild the pack + the golden IR
python3 scripts/verify-static.py
```

## 8. Known limitations

1. **`zapret2-lint` has not run.** Every packed strategy has been through the parser, the gates and the
   install path, but never through a real `nfqws2 --dry-run` (§19.2) — that needs the exit image, and
   building one needs the carrier (colima is down on this machine). This is the same environmental
   blocker as the `tun_bypass` test, not a code gap.
2. **ZapretGUI is not vendored**, and that is the finding, not an omission (§3.1). Its installer cannot
   be unpacked here, and even with it the 21 candidates would need three lists that exist nowhere. On a
   machine that *can* unpack it, the same builder takes `zapretgui`'s presets and assets with three
   arguments changed — and the `curated-z2` band already reserves their sort range.
3. **Nothing outside the Flowseal `general*` lineage can enter the allowlist** until G2's index or G4's
   cap changes, and both are an ADR.
4. **The pack is not embedded in the binary and is not installed automatically.** §20.3 puts the
   one-time automatic `pack install` on first run of a new binary; that is Z2-5, together with
   `include_bytes!`. Until then a user runs `nekotui zapret pack install --file …` by hand, and
   `--dry-run` prints what it would do.
5. **`zapret-pack-check` is not yet wired into a CI job.** The handbook assigns `zapret-pack` to a
   maintainer and does not name a job for the check; the recipe exists and `verify-static.py` now
   cross-checks the pack against the allowlist and the golden IR without a toolchain, but the byte-for-
   byte rebuild still has to be asked for.
6. **`parse` resolves every declared blob, not only the reachable ones** (G6 counts reachable). That is
   deliberate — a declared blob becomes a `--blob=` line the engine must open — but it means a corpus
   with a missing *unreachable* blob fails the build instead of being excluded. The shipped corpus has
   no such file; the asymmetry is recorded here rather than left to be rediscovered.
7. **A live registration and `warp=on`** — unchanged since iteration 22; `VARIANTS` stays empty, so
   every production `w` still answers `WarpUnreachable`.
8. **Fixture refresh has no recipe**, as in `fixtures/zapret/README.md`: a refresh is a pin-bump tool
   whose acceptance test is that refreshing at the current pin is a byte-for-byte no-op. Both READMEs
   carry the manual procedure.

## 9. What matters next

* **Z2-4 — the compiler golden.** `fixtures/zapret2/ir/<slug>.json` → `argv/*.txt` byte-for-byte, the
  z2 row in the strategy list and the badge that tells a z2 strategy from a z1 one. The golden IR this
  iteration committed is exactly its input.
* **Z2-5 — the pack reaches a user by itself**: `include_bytes!` and the one-time automatic install on
  first run of a new binary (§20.3), which is also where `just zapret-pack-check` should join CI.
* **W-4 / W-5 — the WARP surface**, on top of ADR-0082's model, which needed no code to decide.
* **An ADR for G4** if the «universal» class is to be reachable at all: a 65 094-port window is 6.5×
  the NFQUEUE budget the cap encodes, so relaxing it is a decision about the exit, not about a
  preset — and the answer will be «no» until that is argued rather than assumed.
