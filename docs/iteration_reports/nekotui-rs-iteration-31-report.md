# nekotui-rs — iteration 31 report (complete ZapretGUI vendoring, supplier pipeline, production reinstall)

**Status: implementation and installation pipeline complete; tunnel measurement remains the explicit
ADR-0089 gate before any new recipe is promoted as a shipped/default strategy.**

This report answers the maintainer's three concrete questions:

1. Did the repository receive the whole installer corpus, not just a few visible fixtures? **Yes.**
2. Is there a repeatable path from vendor source to database installation and runtime activation? **Yes.**
3. Was the production Zapret catalog cleared and reinstalled? **Yes, with a consistent backup first.**

The production database now contains 170 strategies: 149 nfqws1 and 21 nfqws2. The catalog order is
Flowseal z1, Flowseal z2, ZapretGUI/Bolvan z1, then ZapretGUI z2.

---

## 1. The original problem

The first pass copied only the small fixture subset needed by the two z1 profiles. That was not the
requested result: the installer contains dozens of payload binaries, 127 base lists, 27 Lua files and
both large preset corpora. A repository containing only about ten new files cannot reproduce the
installer's asset surface, and a database containing only the old Flowseal/pack rows cannot exercise
the new supplier path.

The corrected rule is now explicit and automated:

- public git source → copied by script and pinned by commit;
- installer-only source → copied into the repository and pinned by installer/archive digest;
- a same-name asset conflict is never silently overwritten;
- raw preset copying is separate from catalog eligibility and runtime safety.

The source pin is `upstream/zapretgui.toml`: ZapretGUI installer `21.1.1.7`, extracted from the archive
digest recorded there, extraction date `2026-10-07`, with no invented git commit.

---

## 2. What is now in the repository

Source: `/Users/user/Dev/zapretgui/exe_Zapret/Stable/`.

| Installer tree | Count/size measured | Destination | Purpose |
|---|---:|---|---|
| `bin/` | 94 files / ~380 KB | `fixtures/zapret/assets/`, `fixtures/zapret2/assets/bin/` | payloads available to the virtual Linux zapret exit |
| `lists/base/` | 127 files / ~2.7 MB | `fixtures/zapret/assets/`, `fixtures/zapret2/assets/lists/` | hostlists/ipsets named by strategies |
| `lists/user/` | empty | not copied | user-owned lists must not become upstream fixtures |
| `lua/` | 27 files / ~728 KB | `fixtures/zapret2/lua/` | complete Lua source material for future G2/index work |
| `presets/winws1_builtin/` | 149 profiles | `fixtures/zapret/corpus/winws1/` | complete raw z1 source corpus |
| `presets/winws2_builtin/` | 107 profiles | `fixtures/zapret/corpus/winws2/` | complete raw z2 source corpus |

After the copy:

- `fixtures/zapret/assets/`: 222 files, ~2.9 MB;
- `fixtures/zapret2/assets/bin/`: 93 files;
- `fixtures/zapret2/assets/lists/`: 127 files;
- `fixtures/zapret2/lua/`: 27 files;
- raw z1 corpus: 149 profiles;
- raw z2 corpus: 107 profiles.

The installer-only Sberbank payloads are present:

- `fixtures/zapret/assets/tls_clienthello_sberbank_ru.bin`;
- `fixtures/zapret/assets/tls_clienthello_sberbank_ru_v2.bin`;
- the same files in `fixtures/zapret2/assets/bin/`.

The copy command is:

```sh
just zapret-vendor-copy source=/Users/user/Dev/zapretgui/exe_Zapret/Stable
```

The script is `scripts/zapret-vendor-copy.py`. It skips Windows executables/tooling (`.exe`, `.dll`,
`.sys`, `.py`), normalises text CRLF to LF, skips byte-identical existing files, and reports conflicts
with both hashes while keeping the repository's existing file. The measured conflicts include shared
Sberbank/payload names and shared lists; the Flowseal bytes remain because their hashes are golden-
tested. No conflict is silently replaced.

---

## 3. Candidate decision and catalog eligibility

The complete raw corpus is intentionally not imported wholesale. A preset must pass the IR/parser,
Lua, direction, capture-window and asset gates, then contribute a new recipe.

The corrected funnel is:

- G1 parser coverage: 24 of 149 z1 presets;
- G4 capture-window cap: 65 of 149;
- G1 ∧ G4: exactly 3 presets;
- recipe novelty: exactly 2 add coverage.

| Preset | Decision | Evidence |
|---|---|---|
| `original_bolvan_v2_badsum_test` | accepted fixture + DB import | new `multidisorder|multisplit` recipe and `--dup=2 --dup-cutoff=n3` |
| `discord_voice_dtls` | accepted fixture + DB import | new `fake,tamper` recipe on UDP `50000-50099` |
| `original_bolvan_v2_badsum_6` | excluded | zero new recipes; its recipe is already present 22 times |

The full 149/107 corpora remain available for future parser/IR/Lua work. The z1 corpus is now
installed automatically: 127 files convert in the current IR/argv path, while 22 are reported and
skipped because of malformed continuation lines or profile-level knob conflicts. The z2 corpus was
checked through the actual pack builder: 30 fail the pinned Lua gate, 56 fail the 10,000-port capture
cap, and all 21 survivors build successfully with 61 assets; 19 are the existing Flowseal names and 2
are the new `general ALT9 1.9.4`/`1.9.5` ZapretGUI pack entries. The tunnel sweep is still required
before adding either new recipe to a shipped/default list (`ADR-0089`).

The accepted profiles live under supplier directories:

```text
fixtures/zapret/profile/bolvan/original_bolvan_v2_badsum_test.txt
fixtures/zapret/profile/zapretgui/discord_voice_dtls.txt
```

Their names are persisted as:

```text
original_bolvan_v2_badsum_test [bolvan]
discord_voice_dtls [zapretgui]
```

---

## 4. Installation pipeline

The production path is now deliberately four phases:

```text
Flowseal z1 import
        ↓
Flowseal z2 pack install
        ↓
complete other-supplier z1 corpus import
        ↓
ZapretGUI z2 pack install
        ↓
DB + asset catalog
        ↓
exit activation/test (separate user action)
```

Commands:

```sh
# complete catalog installation into the app's production home
just zapret-ctr-import

# individual phases
NEKOTUI_CTR_HOME=package sh scripts/zapret-ctr.sh import
NEKOTUI_CTR_HOME=package sh scripts/zapret-ctr.sh pack-install
NEKOTUI_CTR_HOME=package sh scripts/zapret-ctr.sh import-suppliers
```

`import-suppliers` is a separate command because the store currently assigns imported rows by
`MAX(sort_order)+10`. Combining it into the first command would put another supplier before the
Flowseal z2 pack. The separate ZapretGUI z2 pack is installed last. The measured production order is:

- Flowseal z1: 22 rows, followed by the complete accepted z1 corpus (149 z1 rows total);
- Flowseal z2: pack order `1010..1190`;
- ZapretGUI/Bolvan z1 rows: appended imported rows, including `mgts4 [zapretgui]`;
- ZapretGUI z2: pack order `2000..2010`.

The pack store originally marked every existing Pack row superseded when a second independently sourced
pack was installed. That was wrong for this multi-supplier pipeline: installing ZapretGUI z2 marked all
Flowseal z2 rows stale. `neko-store` now scopes supersession to the incoming pack's `source` lineage;
reinstalling both packs leaves all 21 z2 rows active.

`zapret-ctr-setup`, `zapret-ctr-import` and `zapret-ctr-import-app` use this same order. Catalog
installation writes the database and asset catalog only. It does not activate traffic interception.
Activation remains the product's explicit exit operation, preserving the `z`/arm and test/sweep
separation from ADR-0040 and the tunnel boundary from ADR-0041.

The `package` home must be passed through the product's platform resolver. A mistaken invocation such
as `just zapret-ctr-import home=package` creates a literal `home=package` directory; that accidental
workspace directory was removed. The verified production invocation is simply `just zapret-ctr-import`
(or a positional home value supported by the recipe), and it reported the real platform path:
`/Users/user/Library/Application Support/NekoTUI/catalog-v1.sqlite3`.

---

## 5. Production database reset and reinstall

Before deleting the old rows, a consistent online SQLite backup was written:

```text
/Users/user/Library/Application Support/NekoTUI/
catalog-v1.sqlite3.backup-zapret-revendor-20261007-054846.gz
```

The reset was scoped to the Zapret group only:

```sql
DELETE FROM zapret_strategies
WHERE group_id IN (SELECT id FROM groups WHERE kind = 'zapret');
```

No servers, subscriptions or unrelated groups were touched. The engine state was reset to idle and
its active/last strategy, engine, pid and error were cleared. The Zapret group revision was bumped.

Measured immediately after reset:

```text
zapret_strategies: 41 -> 0
zapret_assets rows left: 0
engine state: active_strategy_id=NULL, engine=NULL, pid=NULL, status=idle
```

Then the complete pipeline was run against the production home:

```text
Flowseal z1:       imported 22 of 22
Flowseal z2 pack:  19 existing rows active (59 referenced assets)
other z1 corpus:   127 of 149 raw files converted; 22 rejected with explicit reasons
ZapretGUI z2 pack: added 2 (60 referenced assets)
final catalog:     170 strategies in 1 zapret group
```

Final DB verification:

```text
149 nfqws1 strategies, including `mgts4 [zapretgui]`
21 nfqws2 strategies: 19 `[flowseal]` plus `general ALT9 1.9.4/1.9.5 [zapretgui]`
raw z1 rejected files remain out of the DB and are reported by the installer command
no duplicate reset rows
73 unique IR asset references from the original 43-row catalog resolved by SHA-256; the full z1 corpus adds its own resolved assets
3 user-list files remain under `zapret-catalog/user-lists/`
all 21 z2 rows have `superseded=false`
```

---

## 6. Flag and runtime correctness audit

The accepted profiles were exported through the real compiler after the reset and reinstallation.
Important argv excerpts:

```text
original_bolvan_v2_badsum_test [bolvan]
  --dpi-desync=multidisorder,multisplit
  --dpi-desync-split-seqovl=286
  --dpi-desync-split-seqovl-pattern=tls_clienthello_11.bin
  --dup=2
  --dup-cutoff=n3

 discord_voice_dtls [zapretgui]
  --dpi-desync=fake,tamper
  --dpi-desync-repeats=6
  --dpi-desync-fake-discord=0x00
```

A real compiler bug was found and fixed during this audit: `Technique::Dup` was parsed into IR and
`collect_dup` built `--dup` flags, but `ONCE_FLAG_ORDER` did not include those flags, so the final argv
silently dropped them. `ONCE_FLAG_ORDER` now contains `--dup`, `--dup-cutoff` and `--dup-fooling`, and
the guard test constructs a Dup operation and asserts both the flag names and values. Re-exporting the
Bolvan profile now shows four `--dup*` occurrences across its two duplicate-bearing profiles.

Other accepted flags were verified in the existing parser/compiler paths:

- `--comment`: inert metadata, not emitted as an engine behavior;
- `--dpi-desync-split-tls`: normalised to the supported split position;
- `--dpi-desync-fake-discord`: emitted as `--dpi-desync-fake-discord=0x00`;
- `--dpi-desync=fake,tamper`: emitted as one ordered desync-mode list;
- `--dup`, `--dup-cutoff`, `--dup-fooling`: emitted by the nfqws argv backend, refused only by the
  zapretd registry backend because that registry has no Dup operation;
- assets are staged by digest and exported under the basename expected by nfqws.

The runtime distinction is intentional: the virtual Linux router uses nfqws/nfqws2 argv, not the
zapretd TOML registry. Therefore the accepted Dup recipe is executable in the target backend even
though the generic registry backend reports it as raw-required.

---

## 7. Checks

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` | pass |
| `cargo check --workspace --all-targets --all-features --locked` | pass, warning-free |
| `cargo test -p neko-import --lib` | 177 passed |
| `cargo test -p neko-control --test zapret_slice` | 5 passed |
| `cargo test -p neko-runtime --lib` | 271 passed |
| `cargo test --workspace --locked --no-fail-fast` | 916 passed, 2 known environment failures, 1 ignored |
| `cargo clippy ... -D warnings` | no new findings vs the 72-error baseline; changed files add 0 |
| `python3 scripts/verify-static.py` | 173 passed, 1 known generated-cache failure |
| `sh -n scripts/zapret-ctr.sh` | pass |
| fresh-home order measurement | pass: Flowseal z1 → Flowseal z2 → other z1 |
| production DB reset/reinstall | pass: 0 → 170 rows |
| complete z2 corpus gate/build check | pass: 107 scanned; 30 G2 rejects, 56 G4 rejects, 21 build; 19 existing + 2 added |
| independent-pack supersession | pass: Flowseal 19 and ZapretGUI 2 both `superseded=false` |

The two workspace failures are the existing sandbox restriction around `/bin/ps` in
`neko-platform::identity`; they are unrelated to the vendoring or database changes. The static
verifier's one failure is its known refusal of generated `dist/`/`target/` caches.

---

## 8. Remaining gate

Step 10 is still open: run the service-specific tunnel sweep for the two accepted new recipes. Until
that sweep is complete, they remain correctly classified as imported/testable catalog fixtures rather
than promoted universal defaults. No compiler or asset shortcut should bypass this gate.

The next operational commands are:

```sh
# after the carrier/image is ready, measure the accepted strategies
NEKOTUI_CTR_HOME=package sh scripts/zapret-ctr.sh nekotui zapret test '1:original_bolvan_v2_badsum_test [bolvan]' --refresh
NEKOTUI_CTR_HOME=package sh scripts/zapret-ctr.sh nekotui zapret test '1:discord_voice_dtls [zapretgui]' --refresh
```

The result of those sweeps determines whether these two rows remain merely available choices or become
recommended service recipes. Iteration 31 is not committed yet.
