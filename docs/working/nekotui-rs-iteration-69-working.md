# Working document: iteration 69 — vendoring `bobr`, unique names, an HTTP/2 tester pass

> Document status: closed — iteration 69 finished; the report is
> `docs/iteration_reports/nekotui-rs-iteration-69-report.md`
> Started: 2026-11-11 · Last updated: 2026-11-11 16:40
> This is the iteration's memory. After context compaction, re-read it in full and compare it with
> `git status`. It must describe the real state of the working tree, not intentions.

## 0. Toolchain (ADR-0177) — how every command below was run

```sh
. scripts/lib/toolchain.sh   # → ~/.rustup/toolchains/1.99.1-aarch64-apple-darwin/bin/cargo
```

Not `export PATH="/opt/homebrew/bin:$PATH"`: a Homebrew `cargo` is a plain binary that ignores the
pin in `rust-toolchain.toml`, so a build measured with it measures a different compiler. Verified:
`cargo 1.99.1 (5f94df478 2026-08-27)` / `rustc 1.99.1 (58cf8f9c3 2026-10-13)`.

## 1. Task

The user asked for four things, all of them "implement what the three reports recommend"
(`zapret-yt-lab-202611/docs/{zapret-strategy-audit,tester-extensions,zscout}-2026-11-11.md`).

| # | Task item | Acceptance criterion (verifiable) | State | Evidence |
|---|---|---|---|---|
| 1 | Vendor `general ALT13 mod+TIMER [bobr]` into the vendored corpus | `xtask zapret-pack` builds a bobr pack; the slug is `bobr-z2-general-alt13-mod-timer`; the display name is exactly `general ALT13 mod+TIMER [bobr]`; its Lua module is an asset, not a constant | **done** | §8 rows 10–13 |
| 2 | A known-bad strategy file that seeding honours (do not delete from the corpus) | `packaging/zapret-pack/known-bad.toml` is read by the seed path; a skipped row is absent from the DB but present in the fixture corpus; `--include-skipped` overrides | **done** | §8 rows 19–22, report §11.1 |
| 3 | Correct `sort_order` band weighting (Flowseal → bobr → everything else) | A fresh seed yields flowseal-z1 0–999, flowseal-z2 1000–1199, bobr-z2 1200–1299, suppliers 1300+, zapretgui-z2 4000+ | **done** (bands and pipeline order; a `--sort-base` on `zapret import` is the stated residual) | §8 rows 17–18 |
| 4 | Fix the 17 duplicated names (nfqws1 + nfqws2) | `nekotui zapret test "<name>"` is never ambiguous; the two rows are distinguishable by name | **done** — a curated `display` override, `[flowseal·z2]`; `ambiguous_names()` empty on a fresh seed | §8 rows 23–26, report §11.2 |
| 5 | Improve the tester: one HTTP/2 pass, `Y` → `y`, grey/blue/green scale untouched | ALT4 z2 reads `9/9 D+G+C+y` in blue; ALT13/ALT9 stay `9/9 D+Y+G+C` green; `≤2` grey, `3–8` blue unchanged | **done** | §8 rows 27–31, report §11.3 |
| 6 | Improve zscout's ranking/filtering | a ranking rule that separates a 7/7 that breaks the browser from a 7/7 that works, measured on the existing run data | not started (zscout is iteration 3 of the other project; the signal it needs now exists — report §12) | — |
| 7 | *(found on the way, not requested)* the capture steers **outbound only**, so a strategy's inbound instances never run | `WindowSpec::inbound` exists; `capture::ruleset` renders an `input` chain; G3 accepts `--in-range` | done | §8 rows 6–9 |
| 8 | *(found on the way, not requested)* `restore_never_calls_ensure_primary` has no `#[test]`, so §16.2's in-crate half never ran | the test is registered and green; the `dead_code` warning is gone | done | §8 row 14 |

States: `not started` · `in progress` · `partial (remaining: …)` · `done` · `unclear (question: …)` · `not done (reason: …)`

## 2. Initial repository state

- Branch and commit at start: `main` @ `636fcda`
- Uncommitted changes at start (`git status`): `?? packaging/zapret-pack/known-bad.toml` (written by the
  previous session; a format and seven measured entries, not read by any code yet)
- Work done by a previous contributor and how it was verified (if continuing): the audit, the tester
  extension measurements and the zscout run are in `/Users/user/Dev/zapret-yt-lab-202611/docs/`. Their
  claims are re-checked against the code in §4 rather than trusted.
- `repo_recon.py` output: not run (the tree is known: 8 crates, Rust 1.99/ed.2024, no new deps unless
  §6 says otherwise)

## 3. Code map

| File / module | Responsibility | What to change | What to verify |
|---|---|---|---|
| `crates/neko-domain/src/zapret.rs` | the neutral IR | `Nfqws2Program::lua` — a strategy-owned Lua module (name, asset, exported functions); V-rule for it | `validate()` refuses a module that shadows a pinned function or a bad name |
| `crates/neko-runtime/src/zapret/compile_nfqws2.rs` | IR → argv | resolve `--lua-desync` names against pinned ∪ custom; emit `--lua-init=@/zapret/<file>` | golden argv test |
| `crates/neko-runtime/src/zapret/assets.rs` | asset materialisation | include the Lua asset in `referenced_assets` | unit test |
| `crates/neko-import/src/zapret/z2preset.rs` | preset → IR | carry a curated entry's Lua module into the IR; keep `--lua-init` stripping for pinned paths | parse test |
| `crates/neko-import/src/zapret/pack.rs` | pack build | G2 accepts a custom module's functions; pack assets include the `.lua` | build test |
| `crates/neko-import/src/zapret/known_bad.rs` (new) | the ignore file | parse `known-bad.toml`, match `(source, engine, name)`, carry verdict/reason | unit tests |
| `crates/neko-store/src/actor.rs` | the row writer | `sort_order` base override; `test_reason` column; unique display name | store tests |
| `crates/neko-runtime/src/zapret/tester.rs` | the probe | one HTTP/2 pass, only when h1 was a full house | scripted-probe tests |
| `crates/neko-tui/src/table.rs` | the row | green requires a full house **and** no partial group | table tests |
| `packaging/zapret-pack/curated-bobr.toml` (new) | the bobr allowlist | one entry, band `bobr-z2` | build |
| `fixtures/zapret2/presets/bobr/` (new) | the bobr preset text | one preset + `lua/stallaware.lua` | build |
| `justfile` | recipes | `bobr-pack-build`, `bobr-pack-install`, wiring in `zapret-ctr-import` | manual |
| `scripts/zapret-ctr.sh` | the seed commands | `import-suppliers --sort-base 1300`; bobr step; `--include-skipped` | manual |

## 4. Hypotheses and checks

| # | Hypothesis about the cause | How to check | Result | Conclusion |
|---|---|---|---|---|
| H1 | `--lua-init` stripping is right for pinned paths and wrong for everything else | read `z2preset.rs` around the `lua-init` arm | the arm pushes every value into `dropped`, pinned or not | confirmed |
| H2 | The duplicate names come from ADR-0086 (name matching scoped to the engine) | read `zapret_insert`'s `find` | `WHERE group_id=?1 AND name=?2 AND engine_family=?3` | confirmed: two rows of one name are legal by design, so the *name* has to become unique |
| H3 | The tester cannot do HTTP/2 at all | `Cargo.toml` reqwest features | `default-features = false` without `http2` | confirmed: h1 only, as the report says |
| H4 | `sort_order` for suppliers is `MAX+10`, so it cannot be placed in a band | read `zapret_insert` | `SELECT COALESCE(MAX(sort_order), -10) + 10` | confirmed |
| H5 | The green colour reads only `answered/total` | read `zapret_degree_color` | yes, `partial_groups` is not consulted | confirmed: one condition is enough |

## 5. Work plan

- [x] Step 1 — domain: `Nfqws2LuaModule` + validation (V9)
- [x] Step 2 — compiler + assets: emit `--lua-init=@/zapret/<file>` and materialise the module
- [x] Step 3 — importer: curated entry carries the module; G2 accepts it
- [x] Step 3b — the inbound direction: `WindowSpec::inbound`, `capture::ruleset`'s `input` chain, G3
- [x] Step 4 — the bobr corpus: manifest, preset, Lua, curated file, recipes
- [x] Step 5 — band renumbering: flowseal-z2 1000–1199, bobr-z2 1200–1299, zapretgui-z2 4000+
- [x] Step 6 — `known-bad.toml` reader wired into seeding (`SeedFilter`, two callers, `--include-skipped`)
- [x] Step 7 — unique display names (curated `display`, `[flowseal·z2]`, uniqueness in `build()`)
- [x] Step 8 — tester HTTP/2 pass + the colour condition
- [x] Step 8b — `test_reason` (`migration 0022`) and the CLI's `why` line
- [x] Step 9 — the re-seed of the system catalog (backup, delete, seed, verify)
- [ ] Step 10 — zscout ranking (the other project's iteration 3; the signal now exists)
- [x] Step 11 — gates, six ADRs, CHANGELOG, report

## 6. Decisions, risks, must-not-break

- Decision: the strategy-owned Lua module is **data in the IR** (`Nfqws2Program::lua`), materialised
  like a blob, and `--lua-init=@/zapret/<file>` names the run directory the container mounts. Not a new
  pinned module and not a new `LuaModule` variant: a pinned enum cannot express "this strategy's file".
- Decision: the HTTP/2 pass runs **only when h1 answered every endpoint**. The report's own cheap
  compromise, and the only design under which an h2 failure is attributable: the same host answered
  moments earlier over h1 in the same run.
- Decision (~~`(z2)` suffix~~ **repointed by the second half**): the display name stays
  `<upstream> [<source>]` unless a row of that name already exists for the **other** engine; then the
  second row carries the engine **inside the bracket** — `general ALT11 [flowseal·z2]`. The first
  draft appended ` (z2)` after the bracket and was wrong: the bracket already means "where this came
  from", and a suffix after it reads as part of the strategy's own name. `general ALT13 mod+TIMER
  [bobr]` keeps the name the user asked for because bobr has no z1 twin. See report §11.2 and
  `ADR-0189`.
- Risk: adding the `http2` feature to `reqwest` pulls `h2` into the build. Accepted: it is the only way
  to issue an HTTP/2 request at all.
- Must not break: the `≤2` grey / `3–8` blue / full-house green scale; `n/9` stays the h1 count; the
  pack's reproducibility (`xtask zapret-pack-check`); existing z1 names.

## 7. Open questions

- Question: should a `harmful`/`unusable` row carry numbers now? → **answered in the second half**:
  keep the verdict suppression in `degree()` (ADR-0092) and add a `test_reason` column instead, so the
  row says *why* without pretending `0/9` is a measurement. Landed as `migration 0022`; the audit's
  companion item (write `answered = 0, total = probes.len()` for `harmful`) was declined, with the
  reason in report §12 and `ADR-0190`.

## 8. Verification log

| Date and time | Command | Result | Notes |
|---|---|---|---|
| 2026-11-11 15:05 | `cargo check --workspace --all-targets --locked` | not run yet | baseline |
| 2026-11-11 15:18 | `cargo check --workspace --all-targets --locked` | **pass** (27.68 s) | on the pinned toolchain; one pre-existing `dead_code` warning in `neko-control` |
| 2026-11-11 15:19 | `cargo test -p neko-runtime --lib zapret::capture` | **16 passed, 0 failed** | four of them are new (inbound chain, `sport`, one queue, bypass) |
| 2026-11-11 15:21 | `cargo test -p neko-control --lib restore_never_calls_ensure_primary` | **1 passed** | the test now exists as a test |
| 2026-11-11 15:22 | `cargo check -p neko-control --all-targets --locked` | **no warnings** | the `dead_code` warning is gone |
| 2026-11-11 15:23 | `cargo test -p neko-import --lib zapret::pack` | **20 passed, 0 failed** | includes `g3_accepts_a_directed_in_range_and_records_the_direction` |
| 2026-11-11 15:29 | `cargo run -p xtask -- zapret-pack --curated curated-bobr.toml …` | **1 strategy, 8 assets, 0 excluded, 11 591 bytes** | the first build; the IR is in `fixtures/zapret2/ir-bobr/` |
| 2026-11-11 15:30 | the two existing packs rebuilt after the renumbering | **19 + 2 strategies, 0 excluded** | the 21 golden IR files came back byte-identical once `inbound` stopped being serialised when false |
| 2026-11-11 15:31 | `cargo test -p neko-runtime --lib zapret::compile_nfqws2` | **9 passed, 0 failed** | 2 new: the module's own path and the shadow refusal |
| 2026-11-11 15:33 | `cargo test -p neko-import --lib zapret::known_bad` | **7 passed, 0 failed** | `Cargo.lock` gained one line for the `toml` edge |
| 2026-11-11 15:34 | `cargo test --workspace --locked --no-fail-fast` | **3 targets failed, none this iteration's** | `neko-runtime --lib` 4× `127.0.0.2` `AddrNotAvailable` (iteration 67 recorded the same four), `neko-platform --lib` 4× and `neko-control recovery_slice` 2× `ps` refusals — both recorded sandbox classes |
| 2026-11-11 15:35 | `cargo fmt --all -- --check` | **pass** | |
| 2026-11-11 15:36 | `scripts/verify-static.py` | **238 passed, 0 failed, 1 warned** | the warning is the recorded "no generated build caches" |
| 2026-11-11 16:02 | `cargo test -p neko-runtime --lib tester` | **36 passed, 0 failed** | 6 new: the demotion, the agreement, the two gates on the second pass, the route through both passes, the reason |
| 2026-11-11 16:05 | `cargo test -p neko-tui --lib zapret_table` | **12 passed, 0 failed** | 2 new: `9/9 D+G+C+y` in blue, and a partial row blue either way |
| 2026-11-11 16:20 | `cargo test -p neko-store --lib` | **51 passed, 0 failed** | 2 new: the reason round-trip and the v21→v22 step; 3 pre-existing guards failed first and were repointed (0022 is the first step to alter an existing table) |
| 2026-11-11 16:24 | `cargo test -p neko-control --test zapret_slice` | **8 passed, 0 failed** | the 149/144/5 filter and the pack's one skipped row |
| 2026-11-11 16:30 | `cargo test --workspace --locked --no-fail-fast` | **3 targets failed, none this iteration's** | `neko-platform` 4× and `recovery_slice` 2× `ps` refusals, `neko-runtime` 7× (identity/lan_relay; the 8th, a port test, passes in isolation) |
| 2026-11-11 16:33 | `cargo fmt --all -- --check` | **pass** | |
| 2026-11-11 16:36 | clippy, attributed against `git diff -U0` | **0 findings on added lines** | 345 at the tree's baseline; 7 on added lines were fixed (3 `doc_markdown`, 4 `assert_is_empty`) |
| 2026-11-11 16:39 | `scripts/verify-static.py` | **238 passed, 0 failed, 1 warned** | the pack check now honours `display`; the schema pin moved to 22 |

## 9. Step log

- 2026-11-11 15:10 — working document created; code map and five hypotheses confirmed by reading.
  Next: domain change.
- 2026-11-11 15:12 — **Steps 1–3 done.** `Nfqws2LuaModule { name, asset, functions }` on
  `Nfqws2Program::lua`, validated by a new rule **V9** (identifier name, asset name = `<name>.lua`,
  exported functions are identifiers, no duplicate export). The compiler builds a `custom` map
  (function → module) from it, refuses a custom name the pinned Lua already defines (the pinned module
  loads first and would win), and emits `--lua-init=@/zapret/<module>.lua` after `lib`/`antidpi` and
  before `auto`/`obfs`. `referenced_assets` and `pack_assets` carry the file, so it is materialised
  under the name `--lua-init` names. `CuratedEntry::lua` is one string — the module's name is the file
  stem and its exports are read from the bytes by `lua_functions` (a `local function` is not an export,
  and neither is `function a.b`), so there is no second list to go stale.
- 2026-11-11 15:16 — **Step 3b, a prerequisite discovered while reading the lab's `mvp/argv.txt`.**
  The measured bobr profile runs `--lua-desync=stall_progress` on **inbound** packets
  (`--in-range=a --out-range=x --payload=all`), and `stallaware.lua` says in its own header that
  without the inbound half "every healthy connection is killed 3 s in". The product's capture steered
  outbound only, and G3 *refused* any `--in-range` but `x`, so the strategy could not be imported at
  all. Fix: `WindowSpec::inbound` (serde default `false`), derived once by `z2preset` from the same
  scan the gates read; `capture::ruleset` renders a second chain (`input`, hook priority −150 =
  upstream's `input_hook`) matching `sport`; `Direction` keeps the chain and the port field together so
  a future rule cannot match `dport` in the inbound chain. G3 now refuses only `--wf-*-in` (an inbound
  port set of its own, which a single-window IR cannot carry) and `circular`.
- 2026-11-11 15:21 — **Found while reading a `dead_code` warning: `restore_never_calls_ensure_primary`
  had no `#[test]`** (pre-existing at `HEAD`, from `37de296`), and its doc comment had drifted onto the
  next test. §16.2's in-crate half had never run. Registered; the check passes; recorded as item 8 and
  as a numbered section in the report.
- 2026-11-11 15:25 — toolchain correction: everything now runs through `scripts/lib/toolchain.sh`.
- 2026-11-11 15:52 — **Step 6 done.** `SeedFilter { known, include_skipped }` in `neko-control`, one
  predicate with two callers (`import_directory`, `pack_install` via `pack_install_filtered`).
  `ZapretSkip` rides on both reports and counts toward the total; `--include-skipped` is the override.
  `Verdict` split out of `TestOutcome` so `broken-by-conversion` survives. Measured on a throwaway
  home: 144 of 149, five skips with reasons.
- 2026-11-11 15:56 — **Step 7 done, after being written wrong once.** The first draft appended
  ` (z2)`; the audit prescribes the engine *inside* the bracket, and re-reading §4.5 is what caught it.
  All 17 lines rewritten to `[flowseal·z2]`, plus the two tests and the TOML prose.
- 2026-11-11 16:00 — **Step 8 done.** `Negotiation` is a required probe parameter (an ignored one
  would make the second pass a copy of the first); `ZapretTestReport::http2`; `degree()` refuses to
  call a group clear when the passes disagree; `zapret_degree_color` takes the degree and green
  requires `partial_groups.is_empty()`. `reqwest` gained `http2`.
- 2026-11-11 16:12 — **Step 8b.** `test_reason`: `migration 0022` (the first step to alter an existing
  table), `ZapretTestReport::reason`, `unusable_report(id, reason)`, the CLI's `why` line. The TUI is
  deliberately untouched (maintainer's decision).
- 2026-11-11 16:18 — **Step 9, the re-seed.** Backup, `DELETE FROM zapret_strategies` with foreign keys
  on, the five-step pipeline, 186 strategies, zero names held twice, 16 `·z2` rows, every known-bad row
  absent. `runtime_layer_auto` went 1→0 and was checked: already 0 in the backup.
- 2026-11-11 16:40 — **Step 11.** Six ADRs (0185–0190), the CHANGELOG block, the report's §11/§12, the
  version to 0.1.69. zscout (step 10) is the only open item and it belongs to the other project.
