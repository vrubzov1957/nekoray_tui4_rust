# Working document: iteration 70 — the argv the engine refuses, and what a zapret2 port must say

> Document status: in progress — a second wave of findings landed after §13 of the report; see §10
> Started: 2026-11-11 · Last updated: 2026-11-11 22:30
> This is the iteration's memory. After context compaction, re-read it in full and compare it with
> `git status`. It must describe the real state of the working tree, not intentions.

## 1. Task

The maintainer's brief, and the audit that produced it
(`zapret-yt-lab-202611/docs/zapret-unusable-and-z2-translation-2026-11-11.md`), agree on this list.

| # | Task item | Acceptance criterion (verifiable) | State | Evidence |
|---|---|---|---|---|
| 1 | `--dpi-desync-fake-tls-mod` must go out **after** the fake blobs it modifies | `nfqws` starts on the argv of `original_bolvan_v2_badsum_1`; a unit test asserts the mod is the last token of its profile | **done** | `AFTER_FAKES_FLAG_ORDER` in `compiler.rs`; `the_tls_mod_is_emitted_after_the_fakes_it_modifies`, `the_tls_mod_survives_a_profile_with_no_explicit_fake`; 51/51 compiler tests |
| 2 | `--dpi-desync-fakedsplit-pattern` naming a file must become an asset, like `seqovl_pattern` | the argv of `bystro292_2` says `tls_clienthello_1.bin`, the bundle carries it, `nfqws` starts | **done** | `Technique::FakedSplit.pattern: Option<FakePayload>`; `pattern_ref`/`project_faked_pattern`; `collect_op_assets` arm; 3 new tests |
| 3 | A profile with two `--dpi-desync` options keeps the **last** (what nfqws1 does) | `original_bolvan_v2_badsum_test` compiles to one mode list that the engine accepts | **done** | `parse_modes` assigns; `none` refused; `the_last_dpi_desync_in_a_profile_wins` |
| 4 | The zapret2 load path is audited for defects that would make a working strategy look blue | every asset/blob/hostlist a z2 bundle names exists in the bundle; a named defect is either fixed or recorded with a measurement | **done** | `lab/z2/z2_bundle_audit.py`: 21/21 bundles clean — no loading defect, so a blue row is not explained by loading |
| 5 | z1→z2 adaptation is researched and written down, with the pinned versions | `docs/zapret-z1-to-z2-adaptation.md` exists, states both pins, and every rule in it is backed by a source line or a measurement | **done** | the document, §1–§9; both pins in §1; the one correction in §9.1; the policy in §9.2/§9.3 (`ADR-0194`) |
| 6 | The parity claim is measured on real video, interleaved | a block design over ≥4 arms and ≥4 videos; the report states delivered counts per arm and the paired comparison | **done, with one experiment re-designed** | run 3: 16 blocks, 10 open; `alt13z1` 9/10, the other four arms 8/10; the `tcp_ts_up` pair turned out not to exercise the rule (§5.2 of the contract, §5.2 of the report) |
| 7 | The catalog is re-seeded and re-measured after 1–3 | 0 `unusable` rows that are not a real engine refusal; `known-bad.toml` holds only what cannot run at all | **done in scratch, live re-seed still open** | `known-bad.toml` empty, seed installs 19/19 from the pack; three scratch catalogs re-seeded and three strategies re-run in the exit image. The live `catalog-v1.sqlite3` still holds the old rows — §12.5 of the report |
| 8 | Records: ADR(s), CHANGELOG block, iteration report | files exist, the static audit passes | **done** | `ADR-0191`…`ADR-0194`; the `Unreleased — iteration 70` block; `docs/iteration_reports/nekotui-rs-iteration-70-report.md`; `verify-static.py` 238 passed |

## 2. Initial repository state

- Branch and commit at start: `main` @ `e44d9aa` (iteration 69 committed).
- Uncommitted changes at start: none (`git status` clean). One stash entry exists; it was not
  touched (see `git stash list`).
- `repo_recon.py`: Rust workspace, 13 crates, Docker image for the zapret exit, no CI config in the
  tree. Documents: 172 ADRs, iteration reports to 69, `docs/working/`.

## 3. Code map

| File / module | Responsibility | What to change | What to verify |
|---|---|---|---|
| `crates/neko-runtime/src/zapret/compiler.rs` | nfqws1 argv compiler: `ONCE_FLAG_ORDER`, `emit_flags`, `collect_fake`, `collect_faked_split` | tasks 1 and 3 | unit tests + a real `nfqws` run on the compiled argv |
| `crates/neko-domain/src/zapret.rs` | the IR: `Technique::FakedSplit.pattern` was `Option<String>` | task 2: `Option<FakePayload>`, which covers literal **and** file | round-trip test, `spec_json_round_trip_is_lossless` |
| `crates/neko-import/src/zapret/batconv.rs` | `.bat`/profile parser | task 2: `pattern_ref` + `project_faked_pattern` + `asset_names`; task 3: `parse_modes` assigns | import tests |
| `crates/neko-runtime/src/zapret/assets.rs` | asset materialisation for a bundle | task 2: carry the pattern file | export test |
| `crates/neko-runtime/src/zapret/compile_nfqws2.rs` | nfqws2 argv compiler | task 4/5: read only, unless a defect is found | — |
| `packaging/zapret-pack/known-bad.toml` | seed filter, read by `SeedFilter` | task 7 | seed run prints the skip list |
| `docs/` | handbook, ADRs | task 5 and 8 | — |

## 4. Hypotheses and checks

| # | Hypothesis about the cause | How to check | Result | Conclusion |
|---|---|---|---|---|
| H1 | `--dpi-desync-fake-tls-mod` binds to the blob loaded before it in nfqws1, so our alphabetical flag order makes every blob inherit the mod | read `nfq/nfqws.c:3028,3043,1529`; run the compiled argv and the reordered one | confirmed: `could not mod tls` vs engine start | confirmed |
| H2 | `fakedsplit-pattern` keeps its `bin/` prefix because the IR stores it as a raw string | export `bystro292_2`, read `ir_json` | confirmed: `bin/tls_clienthello_1.bin` in argv, file exists without the prefix | confirmed |
| H3 | Two `--dpi-desync` options in one profile are joined into one comma list, which the engine rejects | read `nfq/nfqws.c:2594` (assignment, not OR); run `badsum_test` argv | confirmed: `invalid desync combo` | confirmed |
| H4 | The zapret2 corpus is a rewrite, not a translation, so "works on z1, not on z2" is expected for the `fake`+`tls_mod` family | diff our argv against the preset (19/19 identical); compare mechanisms | confirmed | confirmed |
| H5 | A nfqws1 profile without `--dpi-desync-any-protocol` must be ported with an explicit `--payload=`, because nfqws2 defaults to `--payload=all` | read `docs/manual.md:3952` and `nfq/desync.c:1737` | confirmed by source | confirmed |
| H6 | `tcp_ts` without `tcp_ts_up` changes behaviour between engines | build two z2 ports of one strategy, differing only in `tcp_ts_up`, and measure them in one block design | see §8 of the report | measured |

## 5. Work plan

- [x] Step 1 — working document, recon of the four code sites
- [x] Step 2 — task 1 (`fake-tls-mod` order) + test that fails before the fix
- [x] Step 3 — task 3 (repeated `--dpi-desync`) + test
- [x] Step 4 — task 2 (`fakedsplit-pattern` asset) + test
- [x] Step 5 — task 4 (z2 load audit): 21/21 clean
- [x] Step 6 — task 5/6 (adaptation research, measurement, document)
- [x] Step 7 — task 7 (re-seed, re-measure, `known-bad.toml`)
- [x] Step 8 — task 8 (ADR, CHANGELOG, report, checks)
- [x] Step 9 — the contract applied to the corpus: P1–P4 as a script, and the one preset it caught
- [x] Step 10 — the correction end to end: preset → pack `2026.11.2` → catalog → `argv.txt`
- [x] Step 11 — the two seeding-filter tests, made data-driven instead of pinning the file
- [x] Step 12 — gates, report, this document

## 6. Decisions, risks, must-not-break

- Decision: the compiler reproduces what `nfqws` would do with the **source** argv, not what the IR
  "means". That is what makes task 3 a `last wins` rather than a refusal.
- Risk: task 2 changes the IR. It is additive (`AssetRef` variant next to the literal), so
  `IR_SCHEMA_VERSION` stays 1 and no migration is needed.
- Must not break: the `FAKE TLS AUTO` family, which has **no** explicit fake blob and relies on
  `dp_fake_defaults` picking up `tls_mod_last` (`nfq/params.c:245`). Reordering must keep that case
  working.
- Must not break: the catalog's 186 rows are live data in the user's database. A re-seed is a
  destructive operation on the `zapret` group and is done only with the TUI down, after a backup.

## 7. Open questions

- Question: should the five `harmful` z2 rows go into `known-bad.toml`? → cautious option: no. They
  run; they are harmful **on this network**, and the maintainer's brief says the file is for what
  cannot run at all.
- Question: does the missing `--payload=` in the vendored z2 presets explain the harmful verdicts?
  → measured in task 6; if it does, it is an adaptation defect and belongs in the document, not in
  our code.

## 8. Verification log

| Date and time | Command | Result | Notes |
|---|---|---|---|
| 2026-11-11 19:15 | `python3 scripts/repo_recon.py .` | passed | branch `main`, tree clean |
| 2026-11-11 19:18 | `nekotui zapret export --all --out tmp/z2-audit` | passed | 186 bundles, used for the argv audit |

## 9. Step log

- 2026-11-11 19:12 — recon: the audit's three defects re-confirmed by source reading and by running
  `nfqws` on exported argvs. Measurement rig for task 6 started (`lab/z2/arm_compare.py`, five arms).
  Next: write the fixes.
- 2026-11-11 20:05 — tasks 1–3 landed. Three source facts pinned before each fix rather than assumed:
  `nfq/nfqws.c:3028/3043` (the mod binds to `tls_fake_last`), `nfq/params.c:245` (the default blob
  inherits `tls_mod_last`), `nfq/desync.c:187-225` (`none` is **not** a mode; the engine exits).
  Task 3 therefore also refuses `--dpi-desync=none`, which the old parser silently skipped — the
  source said "none" and we ran the previous mode.
- 2026-11-11 20:10 — first measurement run produced 34 rows with zero media bytes on every arm,
  including the known-good ALT13. Metadata (`yt-dlp -g`) worked throughout, so the wave was closed on
  the video-serving hosts, not the arms. `arm_compare.py` gained a window gate: it probes a
  reference arm and refuses to spend a block when the media path is shut. Re-launched with a 190-min
  budget and 4 required open blocks.
- 2026-11-11 20:25 — the measurement landed. Run 3: 16 blocks, 10 open, one shared URL per block.
  `alt13z1` 9/10, the other four arms 8/10, no systematic loser — the z2 ports behave like their z1
  sources. **And the `tcp_ts_up` pair is inert**: `general SIMPLE FAKE` forges `tcp_ts` and no
  `tcp_ack`, so `sfz2`/`sfz2nots` are identical by construction. Ten identical blocks is a negative
  control, not evidence. Written into the contract's §5.2 rather than quietly re-run.
- 2026-11-11 20:40 — turned the contract into a command (`scripts/zapret-z2-port-lint.py`, rules P1–P4)
  and it immediately found a real defect in a strategy we ship: `general FAKE TLS AUTO v2` forges
  `tcp_ack=-66000` on twelve steps with no `tcp_ts_up`, while its sibling has it on all twelve. The
  golden IR said it in one line: sibling `tcp_ack: 12, tcp_ts_up: 12`; `v2` `tcp_ack: 12`. Checked in
  the Lua before believing it: `rawsend_dissect_segmented` applies `desync_opts(desync)` as fooling
  when no explicit set is passed (`zapret-lib.lua:1235-1236`), so `multidisorder` consumes the flag
  exactly as `fake` does — all twelve were consequential, not six.
- 2026-11-11 20:50 — corrected: twelve `:tcp_ts_up` tokens, nothing else. Pack rebuilt as `2026.11.2`
  (19 strategies, 59 assets, 111 193 bytes), 19 golden IR files regenerated, the correction table in
  `fixtures/zapret2/README.md` with the new digest, `zapret-pack-check` clean, lint 22/22, mutation
  probe 12 findings. End to end: the exported `argv.txt` carries `tcp_ack=-66000:tcp_ts_up` ×12.
- 2026-11-11 21:00 — the two `zapret_slice` tests that pinned `known-bad.toml`'s five entries now derive
  their expectation from the list, and the filter's wiring moved to a `SeedFilter`-level test against a
  list the test owns. 8/8 green; the corpus half now reads "149 read, 149 installed", which is the
  regression test for ADR-0191…0193.
- 2026-11-11 21:05 — gates: fmt clean, check clean (both feature sets), tests 1688 passed / 13 failed
  (all thirteen pre-existing sandbox refusals, disjoint from the diff), `verify-static.py` 238 passed.
  Report written. The live catalog is **not** re-seeded — that is the one open item (§12.5).

## 10. The second wave: harmful reasons, ALT9, the tester regressions, and the duplicates registry

The maintainer reported four more problems while the iteration was still uncommitted. They are
**new numbered report sections** (§14–§17), not edits to §1–§13's tables.

### 10.1 Task map, with evidence

| # | Task | State | Evidence |
|---|---|---|---|
| 9 | `alt11` on z1 and z2 became `harmful`; the DB report must contain reasons | **code done, live rows still to be re-measured** | `verdict_reason()` in `tester.rs`; `ADR-0195`; the seven rows had `test_reason = ''` and `0/0` |
| 10 | The z2 ALT9 versions "are completely missing"; restore anything `known-bad.toml` wrongly excluded | **done — premise corrected** | `general ALT9 1.9.4/1.9.5 [zapretgui]` at sort 4000/4010, both `reachable 9/9`; all seven former skips are present in the live DB; `known-bad.toml` has zero entries |
| 11 | `l` skips already-tested rows; `testing…` disappears when something else refreshes the catalog | **done** | `sweep_step` passes `refresh = true` (`ADR-0196`); `UiState::replace_zapret_catalog` funnel + `zapret_in_flight` (`ADR-0197`); 4 new tests |
| 12 | Are the `zapretgui` rows duplicates of Flowseal? Document them, do not ignore them | **done** | `packaging/zapret-pack/known-duplicates.toml`, a validation-only loader, a non-vacuous guard, `ADR-0198` |

### 10.2 What the investigation actually found

- **The seven `harmful` rows are measurements, not a regression in the verdict.** `tester.rs`'s own
  `overall_outcome` doc records `general ALT11 [flowseal]` on z1 as harmful since 2026-10-07: its last
  TCP profile claims every flow and its `fake:blob=tls_max:tcp_ts=-600000` recipe is fatal to
  unblocked traffic on this network. The **defect** is that §9.4's `reason` was wired only to
  `unusable` (iteration 69), so `harmful`/`error` rows stored `''` beside an empty degree and nobody
  could check the claim. The re-seed wiped the old verdicts, so a row the maintainer remembered as
  "normal" was simply measured again.
- **The seven rows are older than the correction.** `last_test_at` is 17:36–17:45; the
  `tcp_ts_up` fix to `general FAKE TLS AUTO v2` was packed at ~20:50. So at least that row's verdict
  describes an argv the catalog no longer holds — a concrete reason to re-measure rather than
  backfill.
- **`l` was not skipping selectors.** `zapret_sweep_selectors` already walks every id from the cursor
  down. The apparent skip is `cached_outcome()` seeding §9.4's window from the DB row, which made a
  recently measured step resolve in the same tick as its `testing…` announcement. Iteration 68/69 made
  the real steps slower (h2 pass, baseline), so the cached ones stood out.
- **`testing…` is an event, never a store row.** Three catalog-replacement sites in `app.rs` could
  drop it during a sweep: `OperationFinished`, `LayerRestore`'s `refresh_zapret_state`, and a late
  `PendingZapret`. Persisting it would have been the wrong fix.
- **No strict near-duplicate between zapretgui and Flowseal exists.** Best IR token Jaccard 0.349;
  the 0.681 argv-line overlap is boilerplate. The `1.9.9a game filter` family carries 48 `--new`
  markers against Flowseal's 8. The one true near-duplicate is inside zapretgui: z2 ALT9 `1.9.4`
  vs `1.9.5`, 241 lines each, 16 different.

### 10.3 Decisions

- Reasons are built from the run's own probes and baseline, never backfilled from a verdict.
- A sweep is an explicit re-measurement; §9.4's window stays intact for the single-strategy `test`.
  Repeated pressing still cannot re-probe (mutual exclusion on `zapret:sweep`).
- The in-flight row is TUI-local; the store never sees `Testing`.
- The duplicates registry has **no production caller**; a mutation-probe guard fails if anyone wires
  it into `SeedFilter`.

### 10.4 Step log (second wave)

- 22:05 — live DB inspected: 145 `unreachable`, 41 `reachable`, 7 `harmful`; all seven harmful rows
  have `test_reason = ''` and `0/0`. All seven former `known-bad` entries are installed; both z2 ALT9
  rows are `reachable 9/9`.
- 22:10 — `verdict_reason` landed with two unit tests plus an end-to-end assertion on the harmful
  report; the CLI's `why` line moved out of the `unusable` branch.
- 22:15 — `sweep_step` switched to `refresh = true`; the selector regression test added; the three
  catalog assignments funnelled through `UiState::replace_zapret_catalog` with three state tests.
- 22:20 — `known-duplicates.toml` written from measured diffs (`diff`, sha256, `--new` counts), its
  validation-only loader added, and a non-vacuous `SeedFilter` guard added.
- 22:25 — four ADRs (`0195`–`0198`); `ADR-0190` amended with a pointer; two stale claims repointed:
  `known_bad.rs`'s module doc and `docs/zapret-z1-to-z2-adaptation.md` §1.
- 22:30 — `cargo check --workspace --all-targets --locked` clean; `verify-static.py` 238 passed.
  Open: full gate pair, re-measurement of the seven rows, report §14–§17, CHANGELOG, commit/push.

## 11. The third wave: why six `nfqws2` rows are `harmful`, and what a correct port owes

### 11.1 Task

The maintainer's report after the second wave's re-measurement: `flowseal zapret2 ALT11` is harmful
again, `ALT8` and others show partial results, and — the sentence that framed everything — «запрет1
версии нормальные а запрет2 багованые можешь понять посему и почнитть». Then, explicitly: read the
zapret and zapret2 engine sources to find out why rows become harmful and what the correct port owes.

### 11.2 What was ruled out first

- **The renderer.** 21 of 21 exported bundles resolve every `--blob`, hostlist, `--lua-init`, function
  name and queue number; the containers start cleanly (`we have 9 user defined desync profile(s)`,
  hostlists and ipsets loaded, queue 200 bound). A `harmful` row is not a failed start.
- **A cold exit / probe race.** A warm exit left running still measured `harmful`, and
  `curl --socks5-hostname 127.0.0.1:2082 https://www.google.com` timed out while the user's own z1
  exit on 2095 and the direct host answered `200` in ~0.38 s. The egress is genuinely dead.
- **The catch-all profile.** Removing the last profile restored `200`, which looked like a
  catch-all problem and was not: the catch-all is where the defect lives, not what it is.

### 11.3 The engine contract

`rawsend_dissect_segmented` starts with `options = options or desync_opts(desync)`
(`lua/zapret-lib.lua:1233`), and `rawsend_opts` reads `repeats` from the same place (`:394`). So a step
that passes no explicit options inherits its **own arguments as fooling** — including for the real
payload. `fakedsplit` passes `opts_orig` carrying only `tcp_ts_up` and comments «do not apply fooling to
original parts except tcp_ts_up» (`lua/zapret-antidpi.lua:826`); `hostfakesplit` heads with «FOOLING AND
REPEATS APPLIED ONLY TO FAKES» (`:699`); `multisplit` (`:483`) and `multidisorder` transmit
`desync.dis.payload` and pass nothing.

### 11.4 The measurements

Each row was bisected by editing the bind-mounted `argv.txt` and restarting the container — the same
exit, the same endpoints, one argument changed.

| Preset | Argument removed/changed | Before | After |
|---|---|---|---|
| `general ALT11` | `:tcp_ts=-600000` off six `multisplit` | `harmful 0/9`, `google` timeout | `google 200` ×3 |
| `general ALT11` | `:repeats=8` kept, only `tcp_ts` removed | — | `google 200` ×3 |
| `general FAKE TLS AUTO ALT3` | `:repeats=8:tcp_ts=-600000` off `multisplit` | timeout | `200` ×3 |
| `general FAKE TLS AUTO v2` | `:tcp_ack=-66000` off `multidisorder` | timeout | `200` ×3 |
| `general SIMPLE FAKE ALT` | `tcp_seq=2` → `1000` | `SSL_ERROR_SYSCALL` | `200` ×3 |
| `general ALT8` | `tcp_seq=2` → `1000` | `000` | `200` ×3, `cloudflare 200` |

The `tcp_seq` pair is a natural experiment over the whole corpus: five presets use exactly two values
and the split is perfect — `2` in `ALT8`/`FAKE TLS AUTO ALT`/`SIMPLE FAKE ALT` (all `harmful`), `1000`
in `ALT4`/`FAKE TLS AUTO ALT2` (both `reachable 9/9`). So the threshold in P6 is measured, not guessed.

### 11.5 Decisions

- Correct the six, minimally: one argument per step, `repeats`/`tcp_ts_up` left where upstream put
  them, because the measurement says they are not the defect.
- A correction needs a before/after pair through a real exit; the engine predicts a class, not the
  argument.
- P5/P6 in the lint, proven non-vacuous (29 findings over a reverted copy: 16 P5, 13 P6).
- Pack id `2026.11.3`, a correction table in `curated.toml`, six digests in the corpus README, and the
  ALT9 exclusion stated where the entries are.
- Boundary: a preset whose failure no single argument explains is recorded as unusable, not rewritten.

### 11.6 Step log (third wave)

- 22:57 — engine sources read (`zapret-antidpi.lua` `fake`/`multisplit`/`fakedsplit`/`hostfakesplit`,
  `zapret-lib.lua` `apply_fooling`/`rawsend_*`); corpus extent measured: fooling on a real-data
  function in exactly three presets, `tcp_seq=2` in exactly three.
- 23:10 — four A/B runs on a live exit (ALT11, ALT3, v2, SIMPLE FAKE ALT) plus ALT8.
- 23:20 — six presets corrected (43 steps, then narrowed to 18 to keep `repeats`), lint P5/P6 added,
  mutation probe 29 findings, `22 of 22` clean.
- 23:25 — pack rebuilt (`2026.11.3`, 111042 bytes, 19 strategies, 0 excluded), golden IR rewritten.
- 23:30 — `curated.toml`, corpus README, pack README, adaptation doc §4.5/§7/§9.1, `ADR-0199`.
- 23:35 — live DB wiped (`zapret_strategies` → 0, backup `catalog-v1.sqlite3.pre-reseed-20261111-231848.bak`)
  and re-seeded: 193 rows = 171 `nfqws1` + 22 `nfqws2`, pack `2026.11.3`, `integrity_check ok`.
- 23:40 — the six rows re-measured through the tester: three `reachable 9/9`, three `unreachable 7–8/9`,
  **zero `harmful` in the catalog**.
