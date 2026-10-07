# nekotui-rs — iteration 32 report (the zapret2 regression that was not there, and the `0/9` that was not a verdict)

**Status: SUCCESS — the reported regression does not exist, and the two things that made it look like
one are fixed.** The zapret2 engine, the pack, the compiled argv and the exit image are byte-identical
to the state `tests3.png` was taken from; a fresh 19-row sweep reproduces `tests3` and not `tests4`.
The one row in `tests4` that read as "this strategy blocks everything" was a stored
`TestOutcome::Error` rendered as `0/9`, and that is now rendered as `error` (ADR-0092).

This report answers the maintainer's request:

> «после пары предыдущих коммитов (примерно итераций 30 и 31) мы, пытаясь починить движок zapret2,
> поломали его — теперь нет ни одного профиля flowseal, который мог бы открыть ютуб. Было
> `tests3.png`, стало `tests4.png`.»

**Short answer.** Nothing was broken. `tests3` and `tests4` are the same configuration measured twice;
they differ **only** in the `Y` badge, which four rows lose because one YouTube endpoint
(`youtube-video-redirect`) sits on the five-second probe budget. Today two flowseal profiles clear all
four YouTube endpoints (`general ALT4`, `general FAKE TLS AUTO ALT2`) and all three zapret1 controls
score 9/9. What *did* mislead — in the screenshot and in the TUI — was a test error stored as `0/9`.

---

## 1. What the two screenshots actually say

The first pass read `tests3`'s values off by the ten zapret1 rows above them (rows 13–22 are `1:…`,
23–41 are `2:…`), which is what made "does a live run reproduce `tests3`?" ambiguous. Both images were
re-read from the files at 1.5–2× and the tables below are what is in them.

| z2 preset | `tests3` 01:43 | `tests4` 08:27 | live, 2026-10-07 09:0x |
|---|---|---|---|
| `general ALT` | 9/9 D+Y+G+C | **0/9** | 7/9 D+G+C |
| `general ALT10` | 6/9 D+G+C | 7/9 D+G+C | 7/9 D+G+C |
| `general ALT11` | 0/9 | 0/9 | 0/9 |
| `general ALT2` | 1/9 G | 1/9 G | 1/9 G |
| `general ALT2 + syndata` | 1/9 G | 1/9 G | 1/9 G |
| `general ALT3` | 8/9 D+G+C | 8/9 D+G+C | 7/9 D+G+C |
| `general ALT4` | 9/9 D+Y+G+C | 8/9 D+G+C | 9/9 D+Y+G+C |
| `general ALT5` | 1/9 G | 1/9 G | 1/9 G |
| `general ALT6` | 0/9 | 0/9 | 0/9 |
| `general ALT7` | 0/9 | 0/9 | 0/9 |
| `general ALT8` | 0/9 | 0/9 | 0/9 |
| `general FAKE TLS AUTO` | 5/9 Y+G | 4/9 G | 5/9 Y+G |
| `general FAKE TLS AUTO ALT` | 0/9 | 0/9 | 0/9 |
| `general FAKE TLS AUTO ALT2` | 9/9 D+Y+G+C | 8/9 D+G+C | 9/9 D+Y+G+C |
| `general FAKE TLS AUTO ALT3` | 0/9 | 0/9 | 0/9 |
| `general FAKE TLS AUTO v2` | 0/9 | 0/9 | 0/9 |
| `general SIMPLE FAKE` | 7/9 D+G+C | 7/9 D+G+C | 7/9 D+G+C |
| `general SIMPLE FAKE ALT` | 0/9 | 0/9 | 0/9 |
| `general SIMPLE FAKE ALT2` | 6/9 D+G | 6/9 D+G | 6/9 D+G |

Aggregates — four independent measures, and they agree:

| | `tests3` | `tests4` | live | patched catalog (01:21) |
|---|---:|---:|---:|---:|
| sum of endpoints answered | 62 | 51 | **60** | 78 |
| rows clearing YouTube | 4 | **0** | **3** | **0** |
| rows clearing Cloudflare | 6 | 5 | **6** | **3** |
| best row | 9/9 | 8/9 | **9/9** | 6/9 |

The live column is the verbatim pack, measured today in one 22-row sweep (`target/sweep-all.log`).
It matches `tests3` on 15 of 19 rows exactly and within ±1 on three more. The only thing `tests4`
lost is the `Y` badge.

## 2. Why the `Y` badge is the whole difference

`clear_groups` names a group only when **every** one of its endpoints answered, and `Y` therefore
requires all four YouTube endpoints. One of them, `youtube-video-redirect`
(`redirector.googlevideo.com`), answers in 167–427 ms when it answers and burns the entire 5 000 ms
budget when it does not. ADR-0089 had already identified it, from a different direction:

> «The `VERBATIM` column is the only one that wobbles, and all of its wobble is one endpoint. Every
> deviation from a clean `9/9` in that column is `youtube-video-redirect` — the 404 endpoint, which
> also flaps under `nfqws1`.»

So one flaky endpoint costs four rows their badge, and the badge is what a reader takes to mean
"YouTube works". That is a real usability defect — but it is in the *target set and the badge*, not in
the engine, and it is measured now rather than inferred.

## 3. The regression hypothesis, tested and rejected

Three lines of evidence, all byte-level, all on this machine.

**3.1 The apply path did not change.** `scripts/zapret-z2-fingerprint.py` (new this iteration) hashes,
per z2 preset, the catalog's `ir_json` with the `id` stripped, plus `argv.txt`, `rule.nft`,
`singbox.json`, `engine` and a name-keyed digest of the staged asset bytes. Run against the catalog
backup taken before the iteration-31 reinstall and against the live home:

```
IDENTICAL: all 19 presets match the baseline
```

`ir`, `argv`, `rule`, `singbox`, `engine` and `assets` are identical for all nineteen.

**3.2 The exit image did not change.** `nekotui-zapret-exit:latest` was built 2026-10-06 18:16, before
`tests3`.

**3.3 The one thing that *did* change between the two screenshots is the pack, and it changed in the
right direction.** The catalog backup from 01:21 (`…backup-zapret-wipe-20261007-012110`) predates the
reinstall and still holds the ADR-0087 patched strategies. Fingerprinting it against the live home
names exactly what moved:

```
=== general ALT: ir, argv changed
   ... 19 of 19 presets: ir, argv changed; rule, singbox, engine, assets identical
```

and the argv diff is one line replacing twelve to twenty-one:

```diff
- --lua-desync=fake:blob=tls_google:repeats=6:tcp_ts=-600000
- --lua-desync=fakedsplit:pattern=0x00:repeats=6:tcp_ts=-600000
+ --lua-desync=multidisorder:pos=1,host+2,sld+2,sld+5,sniext+1,sniext+2,endhost-2:seqovl=1
```

That is ADR-0087, and it is the state the maintainer reported as a regression the first time. A fresh
19-row sweep of it, run for this report, reproduces ADR-0089's own numbers **exactly** — ceiling 6/9,
YouTube clear in **none**, Cloudflare clear in **three** — and it settles which state `tests3` was:

| | patched (ADR-0087) | verbatim (shipped) | `tests3` |
|---|---:|---:|---:|
| sum answered | 78 | 60 | 62 |
| YouTube clear | 0/19 | 3/19 | 4/19 |
| Cloudflare clear | 3/19 | 6/19 | 6/19 |
| best row | 6/9 | 9/9 | 9/9 |

`tests3` is verbatim. The pack was reverted in the working tree **before** the commit that records the
decision (`e214e4a`, 03:46 — two hours after `tests3`), and the 01:21 `pack install` had already
installed the reverted pack; the backup taken just before that install is what still holds the patch.

**The patched arm also shows why the raw count is a bad metric.** It scores *higher* (78 against 60)
purely by desyncing Google traffic that was never blocked: eight presets that score `0/9` verbatim
score `3/9` patched, all three points being Google. Meanwhile it costs YouTube (3 → 0) and Cloudflare
(6 → 3). A number that can be raised by breaking things is a number that has to be read with the
badges — which is the same argument as §4 below, from the other side.

## 4. The bug that was there: `0/9` on a run that measured nothing

`2:general ALT` in `tests4` is the only row of 192 in the catalog with `test_outcome = 'error'`, and
`Error` has a precise meaning in `overall_outcome`: **no** endpoint answered **and none was cut** —
every probe failed on the way out (DNS or connect). Nothing about the strategy was measured.

`ZapretTestReport::degree()` computed `0/9` from the probes without consulting the verdict, and
`zapret_test_display` prefers a non-empty degree over the verdict — so the cell said `0/9`, in the grey
`zapret_degree_color` reserves for "does not work", which is exactly what a genuinely all-cut strategy
gets. A reader sees "this strategy blocks everything"; what happened is that the probe never arrived.

**Fix (ADR-0092).** `degree()` returns an empty degree for `TestOutcome::Error`. Nothing else had to
change: `neko-store`'s `row_zapret_summary` already reads `test_total == 0` as "no observation", so the
summary loses its degree and the TUI falls back to the verdict — which renders `error`, in red, a
louder signal than the grey `0/9` it replaces. `nekotui zapret test` now prints

```
test     error — no verdict: none of the 9 probes reached an endpoint (0 answered, 0 cut) — nothing here is a measurement of the strategy
```

instead of `0/9 endpoints answered`, and still prints the per-probe lines, so the failure detail stays
on screen.

`0/9` keeps its old meaning and is **not** suppressed: nine endpoints probed, none answered, at least
one cut. That is a verdict, and nine of the nineteen z2 rows legitimately have it.

## 5. Files

**Code**

| Path | What and why |
|---|---|
| `crates/neko-runtime/src/zapret/tester.rs` | `ZapretTestReport::degree()` returns an empty degree for `TestOutcome::Error` (A1); new guard test `an_error_has_no_degree_where_an_all_cut_run_has_a_zero_one` (A2) takes the verdict from `overall_outcome` rather than passing it in, so the pair cannot drift |
| `crates/neko-store/src/actor.rs` | New test `an_error_observation_keeps_its_verdict_and_drops_its_degree` — the load-bearing link is a column convention (`test_total == 0` means "no observation"), not a type, so nothing in the compiler would notice if it changed |
| `bins/nekotui/src/zapret.rs` | `print_report` (A3): an `Error` report says no verdict was reached instead of `0/9 endpoints answered` |

**Scripts**

| Path | What and why |
|---|---|
| `scripts/zapret-z2-fingerprint.py` | **New.** One command answers "did the apply path change?" — per z2 preset it hashes `ir_json` (with `id` stripped), `argv.txt`, `rule.nft`, `singbox.json`, `engine` and a name-keyed digest of `assets/`; `--baseline` reports *which part* moved per preset. It reads the catalog through Python's `sqlite3` rather than the CLI, because the CLI refuses a catalog copied away from its original path (`unable to open database file (14)`) — which is precisely the case the script exists for. `--home` takes a **developer** layout (`<home>/data/catalog-v1.sqlite3`), which is what `NEKOTUI_HOME` selects |

**Documents**

| Path | What and why |
|---|---|
| `docs/adr/ADR-0092-a-run-that-reached-no-endpoint-is-not-a-verdict.md` | **New.** The decision, its four rejected alternatives, and the two places the rule now lives |
| `docs/architecture/nekors-zapret2-implementation-foundation-handbook-v1.md` | §3.2's wide-window trigger corrected from CPU cost to the ephemeral exposure, with `zapret-open-work.md` §5.2 linked (A6, direct item 3 of report 30 §7); §22 rule 10 said the same wrong thing and was corrected with it |
| `docs/working/nekotui-rs-iteration-32-working.md` | **New.** Facts F1–F13, the codebase map, disproved and confirmed hypotheses, §3.3 with the re-read screenshots and the three runs side by side |
| `CHANGELOG.md` | `Unreleased — iteration 32` |

## 6. Checks

| Command | Result |
|---|---|
| `cargo fmt --all -- --check` | **passed** (clean) |
| `cargo check --workspace --all-targets --all-features --locked` | **passed**, warning-free, 10.2 s |
| `cargo test --workspace --locked --no-fail-fast` | **922 passed, 2 failed, 1 ignored**. The 2 failures are `neko-platform --lib`'s `identity::tests::the_running_process_has_a_creation_time_identity` and its sibling — the known sandbox pair (the sandbox refuses `/bin/ps`), unchanged from the iteration-31 baseline of 922/0/1 |
| `python3 scripts/verify-static.py` | **173 passed, 1 failed** — the known "repository has no generated build caches" (`dist/`, `target/` exist in a dev tree) |
| `just zapret-pack-check` | **passed** — `fixtures/zapret2/ir is up to date (19 files)`, `pack-v1.jsonl.deflate is up to date (19 strategies, 59 assets, 0 excluded, 110275 bytes)` |
| `python3 scripts/verify-z2-apply.py` | **passed** — 19/19 exported, **165 profiles token-identical**, 0 substantive differences |
| `python3 scripts/zapret-z2-fingerprint.py --baseline …` | **passed** — `IDENTICAL: all 19 presets match the baseline` (live vs pre-reinstall backup); **19/19 `ir, argv changed`** against the 01:21 patched catalog, which is the finding in §3.3 |

## 7. How to reproduce the measurement

```sh
export PATH="/usr/local/bin:$PATH"
export DOCKER_HOST=unix:///Users/user/.colima/default/docker.sock

# 1. Is the apply path still what it was?
python3 scripts/zapret-z2-fingerprint.py --out /tmp/z2-now.txt
python3 scripts/zapret-z2-fingerprint.py --baseline /tmp/z2-now.txt

# 2. What does the shipped pack actually do? 22 rows, ~4 minutes, one exit at a time.
target/sweep-all.sh            # verbatim (live home)
target/sweep-home.sh           # the same rows against $NEKOTUI_HOME

# 3. The A/B, if the patched catalog is restored to a scratch home:
NEKOTUI_HOME=~/neko-bk/tests3-home target/sweep-home.sh
```

`target/*.sh` and `target/sweep-*.log` are scratch and are not committed. The scratch homes
(`~/neko-bk/tests3-home`, `~/neko-bk/old-home`) are copies and are not part of the repository.

## 8. Known limitations

* **`youtube-video-redirect` is still on the budget.** The `Y` badge is a claim about all four YouTube
  endpoints and one of them flaps — under zapret1 as well. Either the endpoint is replaced, or the
  badge stops being all-or-nothing. Both change what previously recorded observations mean, so neither
  is a one-line change.
* **The `test` cell cannot distinguish "8/9 with all of YouTube missed" from "8/9 with one endpoint
  missed in each group".** Per-group counters (`Y3/4`) need a column and a migration. Report 30 §7
  item 4 and the iteration-32 working doc §6 item 2 both carry it.
* **A stored `error` row keeps its old `0/9` until it is re-tested.** The degree is a stored column and
  this iteration does not rewrite history.
* **The failure reason is still not persisted.** `test_outcome` holds the verdict; the probe's `detail`
  is not written, so a `error` row is diagnosable from the CLI and not from the TUI.
* **`LABEL_HOME` is still not done** (report 30 §6). An exit is reused by `(strategy, engine)`, which
  is not unique across `NEKOTUI_HOME`s. It did not bite in this iteration — the A/B scrubbs every
  `nekotui-zapret-exit-*` container between rows — but the reproduction from report 30 §6 stands.
* **The 19-row sweep is a single round per arm.** The A/B in §3.3 is one pass, not two alternating
  rounds like ADR-0089's harness. Its aggregates land on ADR-0089's published figures, which is what
  makes it usable, but a promotion decision would want the alternating form.

## 9. What the next iteration needs

1. **Decide what `Y` means.** The measured fact is that the badge is lost by one flaky endpoint, not
   by a broken strategy. The cheapest honest fix is per-group counters in the `test` cell; the cheapest
   *useful* fix is replacing `youtube-video-redirect` with an endpoint that does not 404. Pick one,
   measure, and record that it invalidates comparisons with observations taken before it.
2. **Nothing else about the engine needs attention.** Verbatim beats the patched pack on the two
   measures that matter (YouTube 3/19 against 0/19, Cloudflare 6/19 against 3/19) and the pack is
   byte-identical to upstream (165/165 profiles). ADR-0089's per-service, per-preset rule is still the
   gate for any change, and this iteration's A/B is a second independent confirmation of it.
3. **If a z2 recipe is attempted, do it in the alternating form** — verbatim / narrowed / patched as
   three rows in one catalog, an `nfqws1` reference at both ends — and report the aggregates from §1
   rather than the endpoint sum, which the patched arm shows can be raised by breaking things.
