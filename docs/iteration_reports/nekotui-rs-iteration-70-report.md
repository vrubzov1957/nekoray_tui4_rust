# Iteration 70 — the six strategies that could not launch, and whether the zapret2 ports are wrong

**Status:** `SUCCESS` for `nekotui` — every defect the audit named is fixed and verified against the real
engine, the z1↔z2 parity is measured on real video, and the one port defect the contract found in the
corpus we ship is corrected and gated. `PARTIAL` for the task as a whole in one respect only: the
measurement that isolates `tcp_ts_up` had to be re-designed, because the pair chosen for it did not
exercise the rule (§5.2); the corrected strategy is the right subject and pairing it is the next run's
job (§9).
**Finishing work:** §13 — the live catalog was wiped and re-seeded the way a user does it, the twelve
test containers were unloaded, the packaged binary is proven to carry the fixes, all three packs check
out, and one more importer defect surfaced and was fixed. The final gate pair is in §13's Checks table.
**Late findings (still iteration 70):** §14 — a `harmful` row could not explain itself, and the seven
live rows were re-measured; §15 — the z2 ALT9 rows were never lost; §16 — two tester regressions
(`l` skipping, `testing…` disappearing); §17 — the zapretgui near-duplicates, documented and not
filtered. §18 is the maintainer's last request — the live catalog is wiped and seeded again with the
fixed binary. These are new numbered sections with their own Files/Checks tables; §1–§13 are
unchanged. The gate pair for this second wave is in §19.
**Third wave:** §20 — the six `nfqws2` rows that measured `harmful` are traced to two shapes in the
preset text, both measured on a live exit and both now refused by the port lint (P5/P6); the six
presets are corrected, the pack moves to `2026.11.3`, the live catalog is wiped and seeded again
(193 rows, **zero `harmful`**), and the reason the `flowseal·z2` band has no ALT9 is written where the
allowlist lives. `ADR-0199` is the record. Gates are in §20.8.
**Base:** `e44d9aa` (iteration 69).
**Branch:** none — the changes are in the working tree, uncommitted.
**Working document:** `docs/working/nekotui-rs-iteration-70-working.md`
**Records:** four ADRs — `ADR-0191` (a TLS mod follows the blobs it modifies), `ADR-0192` (a repeated
desync replaces, because the engine assigns), `ADR-0193` (a pattern that names a file is a blob),
`ADR-0194` (a ported preset stays in the community's dialect, and its structure is checked). Plus
`docs/zapret-z1-to-z2-adaptation.md` — the porting contract, both engine pins, the measured parity and
the one correction.
**Artifact:** `packaging/zapret-pack/pack-v1.jsonl.deflate` rebuilt as **`2026.11.3`** (19 strategies,
59 assets, 111 042 bytes — `2026.11.2` was 111 193 B and carried the six defective presets), the 19
golden IR files regenerated, and a `known-bad.toml` with **zero** entries where it had seven.

---

## 1. What was asked, and where it ended

The maintainer asked two questions about the state after iteration 69, then asked for this iteration to
implement what the investigation found.

| # | Task | State |
|---|---|---|
| 1 | The zapret tester now shows many `unused`/`harmful` strategies although earlier iterations removed them — fix the usage if it is our misuse, or add them to the known-bad file if they are genuinely broken | **done, and the premise was split in two** — `unusable` was our own compiler (six rows, three defects, §2); `harmful` is a measurement of this network and none of those rows went into the file (§3) |
| 2 | Are the zapret2 strategies translated correctly? Some work on zapret1 and not on zapret2. Compare `alt13 flowseal` (2082) with `alt13 bobr` (2084), which are the same strategy modulo bobr's 3-second timer | **answered, with a measurement** — the two behave alike in 9 of 10 open blocks; the z2 load path is clean in 21/21 bundles; the difference that is real is one rule violation in one preset (§4, §5) |
| 3 | Where in our architecture should it be fixed if something is wrong | **done** — three sites, all in the zapret1 argv compiler; the z2 side needed no code change (§2) |
| 4 | Check whether bol-van is the source of the bad adaptations | **answered: no** — `zapret2` ships no `general ALT*` preset at all; its only strategy file is `config.default`. The presets come from `zapret2-youtube-discord@7d5aec1`. What bol-van wrote is the *explanation* of the mechanism they depend on, and §4.1 of the contract quotes it |
| 5 | Write a report to the lab before deciding what to fix | **done** — `zapret-yt-lab-202611/docs/zapret-unusable-and-z2-translation-2026-11-11.md`, written before any code changed |
| 6 | Implement everything the report found, with the maintainer's corrections | **done** — the corrections changed the answer in two places, and both are recorded (§3.2, §4.2) |
| 7 | Write a nekotui document about adapting strategies from old zapret to new, stating the pinned versions | **done** — `docs/zapret-z1-to-z2-adaptation.md`, nine sections, both pins in §1 |
| 8 | Measure on real YouTube video, with randomised simultaneous download blocks, because TSPU moves in waves | **done** — 16 blocks, 10 open, shared URL per block, randomised order; two design defects found and written down (§5) |
| 9 | If a strategy needs a Lua part, implement the zapret1 equivalent too — but assess whether it is needed | **assessed, and the answer is no** — the mapping is one-way; §6 says why, `ADR-0194` §4 records it |
| 10 | Either detach the pack from the third-party repo and rewrite the ports, or write a converter that produces our own zapret2 presets from the Flowseal corpus | **decided against, with reasons** — the ports stay text in the community's dialect, and their structure is linted instead. `ADR-0194`, §7 |

| # | Found during the work | State |
|---|---|---|
| 11 | Emptying `known-bad.toml` broke two integration tests that pinned its contents — the same mistake the unit test had already been fixed for | **done** — both derive their expectation from the list now, and the filter's wiring is tested separately against a list the test owns (§7.3) |
| 12 | `general FAKE TLS AUTO v2`, one of the 19 we ship, forges `tcp_ack` on twelve steps with no `tcp_ts_up` | **done** — twelve tokens, `scripts/zapret-z2-port-lint.py` P2, the pack revision bumped, the deviation recorded with its digest (§6) |
| 13 | The adaptation document claimed every `tcp_ts` in the corpus is `-1000` | **corrected** — 80 of 96 are `-600000`, and they are exactly the 19 Flowseal presets we ship; the `-1000` belongs to the two other suppliers (§8.2) |

## 2. The finding: three compiler defects explained all six `unusable` rows

The report's first question was whether the `unusable` rows were our misuse or genuinely broken
strategies. They were neither: they were six strategies that our own argv compiler rendered into a
command line `nfqws` refuses to start. Three defects, each pinned to a source line before it was fixed.

**`--dpi-desync-fake-tls-mod` is positional.** The flag rewrites `tls_fake_last` — the blob the
*preceding* `--dpi-desync-fake-tls` loaded — and every blob after it inherits the value
(`nfq/nfqws.c:3028`, `:3043`). Emitted among the profile-level flags it landed on **every** blob,
including the four-byte literals some presets keep beside a real ClientHello, and `onetime_tls_mod`
refused the strategy with `could not mod tls` (`:1529`, `:3519`). A second ordered list,
`AFTER_FAKES_FLAG_ORDER`, now emits it after the fakes. The `FAKE TLS AUTO` family — which has no
explicit fake and relies on `dp_fake_defaults` (`nfq/params.c:245`) building the default ClientHello
after argv parsing — is covered by its own test and still works.

**`--dpi-desync` is one assignment, not a list.** `nfqws` assigns its three desync slots on every
occurrence (`nfq/nfqws.c:2602-2615`), so a second occurrence in one profile keeps only the last.
`parse_modes` appended, which turned the corpus's `multidisorder` followed by `multisplit` into
`multidisorder,multisplit` — a combination the engine refuses with `invalid desync combo`. It now
assigns. The same pass refuses `--dpi-desync=none`, because `desync_mode_from_string`
(`nfq/desync.c:187-225`) has no `none` arm: skipping it shipped the *earlier* mode for a source that
had switched desync off.

**A `--dpi-desync-fakedsplit-pattern` that names a file is a blob.** The field was `Option<String>`, so
the corpus's `bin/` prefix survived into the argv and the file was never staged. The engine loads the
flag through `load_file_or_exit` (`nfq/nfqws.c:2930`) — the same function every `--dpi-desync-fake-*`
uses — so a name is a file and has to be an asset. `Technique::FakedSplit::pattern` is now
`Option<FakePayload>`, the importer parses it with the blob parser (refusing `!`, which is
special-cased only for `--dpi-desync-fake-tls`), `asset_names` registers it, and the asset walk collects
it. `0x00` stays a literal — 43 of 46 occurrences.

**Verified against the real engine, not by reading.** Each strategy was exported, mounted into the exit
image and started:

| strategy | before | after |
|---|---|---|
| `original_bolvan_v2_badsum_1` | `could not mod tls` | `setpcap: Operation not permitted` |
| `bystro292_2`, `ytdisbystro-31-2` | `could not read bin/tls_clienthello_N.bin` | `setpcap` |
| `original_bolvan_v2_badsum_test` | `invalid desync combo : multidisorder+multisplit` | `setpcap` |

`setpcap: Operation not permitted` is the expected end of the road in this sandbox — the engine has
parsed its whole command line and asked for a capability the container grants, which is as far as a
test can go without root. Before the fixes the same binary never got that far.

## 3. The `harmful` rows, and why they did not go into the file

### 3.1 `harmful` is a measurement, not a property

`known-bad.toml` exists so a user does not spend a test run learning what the project already measured
(`ADR-0188`). Its entries are read by `SeedFilter` at seeding time and never edit a corpus file.

The maintainer's rule for this iteration was: add only what **cannot be launched at all**. A `harmful`
row runs; it answered nothing on this network on one day, and the whole point of the lab is that this
network moves in waves (the first lab document was written about exactly that). So the one `harmful`
entry — `general ALT11 [flowseal·z2]`, reachable on `nfqws1` and harmful on `nfqws2` — was **removed**,
and it stays visible in the catalog.

The six `unusable` entries were removed because the defects behind them are fixed: an entry that
describes our own bug must be deletable the day the bug is gone, or the file becomes a lie that reads
like a measurement.

`known-bad.toml` is now empty, and the seed installs 19 of 19 from the pack where it installed 18 and
skipped 1.

### 3.2 The maintainer's correction, and where it changed the answer

The brief said the `harmful` rows are Flowseal adaptations and must be fixed by rewriting them correctly
for the zapret2 engine, and that `unusable` is our own defect. Half of that held and half did not:

* `unusable` was our defect — **confirmed**, and it was in the zapret1 compiler, not the zapret2 path.
* `harmful` was **not** shown to be a translation defect. The zapret2 load path resolves every
  reference in 21 of 21 bundles (§4.2), and the measured z1↔z2 parity shows no systematic loser (§5.1).
  One real port defect does exist (§6), and it is in a `harmful`-family strategy — but "harmful on this
  network" and "cannot desynchronise" are different claims, and only the second one is a translation
  defect.

That distinction is why the file stayed empty rather than gaining entries.

## 4. The zapret2 question

### 4.1 Who wrote the ports

Not bol-van. `zapret2` ships no `general ALT*` preset; its only strategy file is `config.default`. The
19 presets we ship come from `zapret2-youtube-discord@7d5aec1bc7a8693dd20628f36ed40fb3d6897fc5`, a
third-party corpus. What bol-van wrote is `docs/manual.md:3629`, the explanation of the mechanism a
correct port depends on — and that is what made §6 findable.

`general ALT13 [flowseal·z2]` does not exist in that corpus; only `general ALT13 mod+TIMER [bobr]`
does. So the pair the maintainer compares (2082 vs 2084) spans **two suppliers** as well as two
engines, and agreement between them is evidence about the *bobr* port. That is stated in the contract's
§7.3 rather than papered over.

### 4.2 The load path has no defect

`lab/z2/z2_bundle_audit.py` checks every zapret2 bundle the product exports: each `--blob`, hostlist,
ipset and `--lua-init` resolves; each `--lua-desync` names a function the pinned Lua or the bundle
defines; `--qnum` agrees with the nftables rule — a rule queueing to 201 while the engine listens on 200
is a container that is up, reachable, and desynchronising nothing. **21 of 21 clean.**

So a "blue" row is not explained by loading, which was one of the maintainer's hypotheses.

## 5. The measurement

### 5.1 Design

Two properties of this network force the design, both measured rather than assumed:

1. **The block moves in waves**, minutes to hours, so two arms measured twenty minutes apart are two
   different networks.
2. **A closed wave makes every arm look broken.** Measured this iteration: 34 consecutive media fetches
   through five arms returned zero bytes while `yt-dlp -g` succeeded through all of them in about four
   seconds.

`lab/z2/arm_compare.py` is a block design with a window gate: one block is one video × all arms in
randomised order inside a couple of minutes; the media URL is resolved **once per block through the
reference** and handed to every arm, because `yt-dlp -g` is answered by a load balancer that picks an
`rrN---sn-…` node per request and the wave blocks *nodes*, not strategies; a probe refuses to spend a
block when the media path is shut; and a block counts as open when **any** arm delivered, because run 2
block 2 is exactly the case where the reference failed and two arms succeeded.

### 5.2 The result

Run 3, 2026-11-11 19:2x–19:5x MSK: 16 blocks, **10 open**, 6 refused by the window gate.

| block | `alt13z1` | `bobr` | `sfz1` | `sfz2` | `sfz2nots` |
|---|---|---|---|---|---|
| 7 blocks (b1, b2, b7, b8, b11, b13, b14) | Y | Y | Y | Y | Y |
| b3 | n | n | n | **Y** | **Y** |
| b9 | **Y** | n | n | n | n |
| b15 | Y | Y | Y | **n** | **n** |
| **delivered, of 10** | **9** | **8** | **8** | **8** | **8** |

* **The z2 port of ALT13 behaves like the z1 original.** They agree in 9 of 10 open blocks; the single
  disagreement is one block, in the reference's favour. A port that lost desynchronisation would lose
  systematically, not once in ten.
* **The two hand-ports of `SIMPLE FAKE` behave like their z1 source.** Equal counts, and the two
  disagreements point in opposite directions — the signature of a wave moving inside a block, since a
  failed arm costs a 12 s timeout and a block with three failures spans about a minute.
* **The `tcp_ts_up` experiment was mis-designed, and the run said so.** `general SIMPLE FAKE` forges
  `tcp_ts` and no `tcp_ack`, so `sfz2` and `sfz2nots` are identical *by construction*; their agreement
  in all ten blocks is a negative control that behaved as predicted, not evidence about the rule. The
  strategy that does forge an ack is `general FAKE TLS AUTO v2`, which is the one corrected in §6.
  Both design defects are written into the contract's §5.2 rather than quietly fixed.
* **Discord was measured as far as it can be without an account** (§5.3 of the contract): all three
  Discord hosts are blocked from a direct connection and answered by every arm, with the z1 and z2 arms
  indistinguishable. A media *stream* is still unmeasured — it needs a signed URL.

## 6. The one port defect, and the gate that keeps it from returning

`general FAKE TLS AUTO v2` forged `tcp_ack=-66000` on twelve steps and carried no `tcp_ts_up`, while its
sibling `general FAKE TLS AUTO` carries it on all twelve. The golden IR says it in one line: the sibling
has `tcp_ack: 12, tcp_ts_up: 12`; `v2` has `tcp_ack: 12`.

Why it matters: `nfqws1` did not preserve TCP option order, so the timestamp option always came first
and Linux dropped a valid-seq/invalid-ack segment. `nfqws2` preserves the order, and the drop happens
only when the option leads — which is the whole reason `tcp_ts_up` exists
(`zapret2/docs/manual.md:3616,3629`, `lua/zapret-lib.lua:923`). Without it the forged segment is
accepted and the split it protects is defeated.

Two details make the rule wider than it looks, and both were checked in the Lua rather than assumed:

* **It binds to split functions too.** `rawsend_dissect_segmented` applies the step's own arguments as
  fooling when no explicit set is passed (`lua/zapret-lib.lua:1235-1236`), so a `multidisorder` step
  carrying `tcp_ack=-66000` forges the ack on every segment it sends. The omission was consequential on
  all twelve steps, not only on the six `fake` ones.
* **It does not bind to `tcp_seq` or `tcp_ts`.** Those forge a *value*, not the ack. The corpus forges
  `tcp_seq=2`, `tcp_seq=1000` and `tcp_ts=-600000` on dozens of steps without `tcp_ts_up`, and that is
  correct — a first reading of the corpus suggested those were violations too.

**The correction** is twelve `:tcp_ts_up` tokens in the preset and nothing else. Verified end to end:
`nekotui zapret export` of the corrected strategy writes `tcp_ack=-66000:tcp_ts_up` on all twelve steps
of the `argv.txt` a container is started from.

**The gate** is `scripts/zapret-z2-port-lint.py`, enforcing the four structural rules of the contract —
no zapret1 flag in a zapret2 preset, `tcp_ts_up` on every step that forges `tcp_ack`, every `blob=`
resolves, `zapret-lib` loads first. 22 of 22 presets pass after the correction; the mutation probe
(removing the twelve tokens again) fails with twelve findings. It is step 2 of the re-vendor procedure,
so this class of defect fails a command instead of shipping.

**The revision moved** `2026.10.6` → `2026.11.2`, because `pack_install` reconciles by slug: with an
unchanged id a catalog holding the old bytes would be told "19 unchanged" while the artifact in hand
says something else.

**What this does not establish** is that the corrected strategy now works better on this network. The
correction follows from the engine's own source; whether the difference is observable in a download is
the measurement §9 still owes. It is stated as a correction of a *rule violation*, not as a performance
fix, because a rule violation is a thing we can know without a wave.

## 7. Why the ports are not rewritten

The option the maintainer offered was to detach the pack from the third-party corpus and rewrite the
nineteen, or to generate zapret2 presets from the Flowseal `.bat` corpus on the fly. Both were
rejected, and the reason is maintainability rather than effort (`ADR-0194`).

* **The presets are written in the dialect their authors edit.** `--lua-desync=<function>:<args>` with
  `--blob=`, `--lua-init=` and `--filter-tcp=` is what the people who write these strategies read and
  change. A generated form would be a corpus only this project can regenerate, so the next Flowseal
  release could not be ported by anyone else — the community is the upstream here, and a translation
  layer we own makes it a fork.
* **A generator would have to re-derive the whole strategy language**, and its failure mode is exactly
  the defect §6 found: silently, in one of nineteen.
* **The evidence does not support a rewrite.** After the three compiler defects were fixed, the load
  path is clean in 21 of 21 bundles and the measured parity has no systematic loser. One preset had one
  rule violation. Rewriting nineteen to correct one token would discard the provenance that makes the
  corpus reproducible.

What replaces the rewrite is the split recorded in `ADR-0194`: the **format** stays the community's, the
**structure** is machine-checked, and the **meaning** is measured against the z1 original in a block
design.

### 7.1 On a zapret1 equivalent for a zapret2 Lua module

The maintainer asked whether a strategy's Lua part should get a zapret1 equivalent. It should not, and
the direction of the mapping is the reason:

* **`nfqws` has no Lua.** It is a fixed C implementation with no `--lua-desync`, so a module has no
  zapret1 counterpart to be written. The zapret1 form of a technique is the C mode the community
  already uses; if none exists, the technique has no zapret1 form at all.
* **The other direction is the one that matters**, and it already exists: a zapret1 technique with no
  zapret2 builtin becomes a strategy-owned Lua module. `bobr`'s `stallaware.lua` is that case — a
  silence detector the C engine never had — and it is handled as IR data (`ADR-0186`), carried in the
  bundle, hashed, and checked by the bundle audit.

Writing a zapret1 equivalent would produce a strategy that is not the community's, in a language
zapret1 cannot execute.

### 7.2 The tests that pinned the ignore-file's contents

Emptying `known-bad.toml` broke two `neko-control` integration tests that asserted five corpus entries
and one pack entry were skipped. That is the same mistake `the_committed_file_parses` had already been
fixed for: a test that hard-codes a data file's contents makes the file unfixable, so a correction reads
as a regression.

Both now derive their expectation from the list — the corpus half asserts "149 read, `149 − |z1
entries|` installed, and exactly the listed names skipped", which today says *149 of 149 install* and is
the regression test for the three compiler fixes. The wiring those tests used to prove end to end is now
proved at the `SeedFilter` level against a list the test owns
(`the_filter_answers_from_the_list_it_was_given`), so the mechanism is covered non-vacuously whether or
not the committed file is empty.

## 8. Two claims in the new document that were wrong, and how they were found

Recorded because both were written down before they were measured, which is the failure mode the
document itself warns about.

### 8.1 `tcp_ts_up` was described as binding to "a bad ack or badseq"

The manual is precise: the phenomenon is a **valid seq and an invalid ack**, and the option order is
what decides whether Linux drops the segment. `tcp_seq` forges are unaffected. The rule in the contract
now says `tcp_ack=` and explicitly excludes `tcp_seq` and `tcp_ts`, with the reason.

### 8.2 "Every `tcp_ts` in the vendored corpus is `-1000`"

It is not. Of 96 `tcp_ts` occurrences, 80 are `-600000` — and those 80 are exactly the 19 Flowseal
presets the pack ships, i.e. the ports are faithful on the increment. The 19 occurrences of `-1000`
belong to `bobr` (3) and `zapretgui` (16). §7.1 of the contract now carries a per-supplier table
instead of a claim about "the corpus", and §4.1 states that a faithful port writes `-600000` and that
the Flowseal ports do.

## 9. Files

| File | Change |
|---|---|
| `crates/neko-runtime/src/zapret/compiler.rs` | `AFTER_FAKES_FLAG_ORDER`; `emit_flags` emits the TLS mod after the fakes; the TOML mirror and `collect_faked_split` render a `FakePayload` pattern; the guard test iterates both lists; two new tests |
| `crates/neko-domain/src/zapret.rs` | `Technique::FakedSplit::pattern` is `Option<FakePayload>`; module-doc table row |
| `crates/neko-import/src/zapret/batconv.rs` | `ProfileFlags::faked_pattern`; `pattern_ref`, `project_faked_pattern`, `render_blob`; `asset_names` registers the pattern; `parse_modes` assigns and refuses `none`; three tests |
| `crates/neko-runtime/src/zapret/assets.rs` | `collect_payload_assets`, reused by `collect_fake_assets`; the asset walk covers `FakedSplit` |
| `crates/neko-import/src/zapret/known_bad.rs` | `the_committed_file_parses` asserts shape, not a count |
| `crates/neko-control/src/zapret.rs` | `SeedFilter::new` (test-only); `the_filter_answers_from_the_list_it_was_given` |
| `crates/neko-control/tests/zapret_slice.rs` | both seeding-filter tests derive their expectation from the list; the committed pack's id |
| `packaging/zapret-pack/known-bad.toml` | empty, with a header that says why |
| `packaging/zapret-pack/curated.toml` | `pack_id` → `2026.11.2`, with the reason |
| `packaging/zapret-pack/README.md` | the correction, the new size, the Lua pin (`1.0.6`, was stale at `1.0.5.2`) |
| `fixtures/zapret2/presets/flowseal/general FAKE TLS AUTO v2.txt` | twelve `:tcp_ts_up` |
| `fixtures/zapret2/README.md` | the correction table with the new digest; the re-vendor procedure gains the lint and the `pack_id` bump |
| `fixtures/zapret2/ir/*.json` (19) | regenerated (`pack_id`; the twelve tokens in `v2`) |
| `packaging/zapret-pack/pack-v1.jsonl.deflate` | rebuilt, `2026.11.2`, 111 193 bytes |
| `scripts/zapret-z2-port-lint.py` *(new)* | the four structural rules, a mutation-probed gate |
| `docs/zapret-z1-to-z2-adaptation.md` *(new)* | the porting contract — pins, parity table, three mechanisms, measurement design and result, the correction, the policy |
| `docs/adr/ADR-0191…0194` *(new)* | the three compiler defects and the porting policy |
| `CHANGELOG.md` | the iteration 70 block |

## 10. Checks

| Check | Command | Result |
|---|---|---|
| formatting | `cargo fmt --all -- --check` | see §10.1 |
| build, all targets | `cargo check --workspace --all-targets --locked` | clean |
| build, all features | `cargo check --workspace --all-targets --all-features --locked` | see §10.1 |
| tests | `cargo test --workspace --locked --no-fail-fast` | see §10.1 and §10.2 |
| static audit | `scripts/verify-static.py` | see §10.1 |
| pack reproducibility | `cargo run -p xtask -- zapret-pack-check` | `fixtures/zapret2/ir is up to date (19 files)`; `pack-v1.jsonl.deflate is up to date (19 strategies, 59 assets, 0 excluded, 111193 bytes)` |
| the porting contract, structural | `scripts/zapret-z2-port-lint.py` | **22 of 22 presets satisfy P1–P4** |
| the lint is not vacuous | the same script over a copy with the twelve tokens removed | **12 findings, exit 1** |
| the zapret2 load path | `lab/z2/z2_bundle_audit.py` | **21 of 21 clean** |
| the correction reaches the container | `nekotui zapret export` of the corrected strategy | `tcp_ack=-66000:tcp_ts_up` × 12 in `argv.txt` |
| Discord reachability through the arms | `curl --socks5-hostname 127.0.0.1:<port>` to three Discord hosts, direct connection as control | direct `000` on all three; **200 / 403 / 401 through all five arms** — the last two are Discord's answers to an unsigned request, so the path works and the z1/z2 arms agree |

### 10.1 Filled in at the end of the iteration

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` | clean (two hunks in `neko-control/src/zapret.rs` reformatted by `cargo fmt` first) |
| `cargo check --workspace --all-targets --locked` | clean |
| `cargo check --workspace --all-targets --all-features --locked` | clean |
| `cargo test --workspace --locked --no-fail-fast` | **1688 passed, 13 failed** — the 13 are §10.2. The run taken before the last fix read **15 failed across 4 targets**; the two that disappeared are `zapret_slice`'s, which this iteration repaired |
| `scripts/verify-static.py` | **238 passed, 0 failed, 1 warned** (the warning is the standing "no generated build caches" one) |

Attribution of the 13, by the rule that a failure is ours only if its file is in the diff: none of
`neko-platform/src/identity.rs`, `owner_lock.rs`, `neko-runtime/src/recovery.rs`, `warp/engine.rs`,
`zapret/lan_relay.rs` or `neko-control/tests/recovery_slice.rs` appears in `git status`. So the failing
set is disjoint from this iteration's changes, and the counts match the pre-change run exactly.

### 10.2 Failures that are not this iteration's

The workspace suite is red at `HEAD` for reasons that predate this iteration and are environmental, not
code. They are listed so the pair (passed, failed) is recorded rather than re-discovered:

| Test | Where | Why |
|---|---|---|
| `identity::tests::*` (2), `owner_lock::tests::*` (2) | `neko-platform` | the sandbox refuses `ps`: `ps failed: Operation not permitted` |
| `recovery::tests::a_recycled_pid_…`, `warp::engine::tests::*` (2) | `neko-runtime` | the same `ps` refusal, on the identity path |
| `recovery_slice::*` (2) | `neko-control` | the same |
| `zapret::lan_relay::*` (4) | `neko-runtime` | `Can't assign requested address` — the sandbox does not permit binding the address the test names; these pass in isolation on a machine that can |

## 11. Records

| Record | What it decides |
|---|---|
| `ADR-0191` | `--dpi-desync-fake-tls-mod` is emitted after the fakes it modifies, because the engine binds it to the preceding blob and `dp_fake_defaults` inherits it |
| `ADR-0192` | a repeated `--dpi-desync` replaces rather than accumulates, because the engine assigns its slots; `none` is refused rather than skipped |
| `ADR-0193` | a fakedsplit pattern that names a file is a `FakePayload`, because the engine reads it through `load_file_or_exit` |
| `ADR-0194` | a ported preset stays in the community's dialect; its structure is linted, its meaning is measured; a local correction is a documented deviation; no zapret1 equivalent for a Lua module |
| `docs/zapret-z1-to-z2-adaptation.md` | the contract itself: both pins, the parity table, the three mechanisms, the measurement design and its result, the correction, the policy |
| `scripts/zapret-z2-port-lint.py` | the four structural rules as a command |
| `fixtures/zapret2/README.md` | the correction table — the corpus README's "verbatim" claim made true again |

## 12. What is still open

1. **Measure `tcp_ts_up` on a strategy that forges an ack.** The corrected `general FAKE TLS AUTO v2`
   against its uncorrected form, in one block design. This is the experiment §5.2 says was
   mis-designed, and the correction of §6 is what makes it possible.
2. **Discord media.** The reachability half was measured this iteration and is clean: on this network
   `discord.com/api/v9/gateway`, `cdn.discordapp.com` and `media.discordapp.net` all fail from a direct
   connection (`000`) and all answer through **every** arm — 200, 403 and 401 respectively, the last two
   being Discord's own answers to an unsigned request, not blocks. The z1 and z2 arms are
   indistinguishable. What is still missing is a **stream**: a media download needs a signed URL, and a
   signed URL needs an account. §5.3 of the contract records both halves.
3. **The auxiliary strategies.** `fake quic ×11`, `fake + hostfakesplit mail.ru`, `fake unknown-udp ×10`
   are carried into the argv, but no measurement shows they engage at all on this network.
4. **Which "blue" rows are blue because of the port and which because of the wave.** The catalog's
   `YouTube` partial group is exactly the group the wave closes, so a `partial` verdict recorded during
   a closed window says nothing about the strategy. The gate exists; it has to be run while the window
   is open, strategy by strategy.
5. ~~**Re-seed the live catalog.**~~ **Done after the report was first written — §13.** The live
   catalog was wiped and re-seeded with the TUI down and a backup taken; 193 rows. The numbered
   subsection keeps its number so the pointers above still resolve.
6. **The `harmful` rows** (six, in the audit's sweep of 192). They were left in the catalog on the
   maintainer's rule. If they are still `harmful` once the corrected `v2` is measured, the next question
   is whether they share the defect of §6 or something else — the lint now answers the structural half of
   that question.

---

## 13. The finishing work: a live re-seed, an unloaded lab, and one more importer defect

Written after §§1–12, when the maintainer closed the TUI and asked for the catalog to be emptied and
seeded the way a real user does it, and for the test containers to be stopped and unloaded. Three things
surfaced. Two are bookkeeping, one is a defect, and all three are recorded here rather than folded into
the tables above.

### 13.1 The live catalog, from empty to 193

The live home is the **platform** layout: on macOS `AppPaths::resolve()` puts config, data and state
all at `~/Library/Application Support/NekoTUI`, so the DB is
`~/Library/Application Support/NekoTUI/catalog-v1.sqlite3`. Setting
`NEKOTUI_HOME="$HOME/Library/Application Support/NekoTUI"` does **not** name that home —
`AppPaths::under(X)` adds a `data/` segment, so it creates a second, empty catalog at
`…/NekoTUI/data/catalog-v1.sqlite3` and `status` reports "catalog empty". This is not a defect: it is
the documented difference between the two paths, and `scripts/zapret-ctr.sh` deliberately unsets
`NEKOTUI_HOME` for the `package` home so the product uses its platform layout. The stray DB that the
first attempt created was deleted.

With the TUI down and `catalog-v1.sqlite3.pre-wipe-20261111-201254.bak` taken, every zapret row was
deleted and the seeding pipeline run in the user's order — `import` → `pack install` →
`pack-install-bobr` → `import-suppliers` → `pack-install-zapretgui`:

| Measure | Result |
|---|---|
| strategies | **193** — 171 `nfqws` (zapret 1) + 22 `nfqws2` (zapret2) |
| duplicate names / active / `unusable` | **0 / 0 / 0** |
| provenance | 149 `profile_convert`, 22 `bat_convert`, 22 `pack` |
| sort range | 0–4010, no band overlap |
| `PRAGMA integrity_check` | `ok`; engine `idle`, generation 7, `active_strategy_id` NULL |

The six rows that iteration 69's `known-bad.toml` used to skip and `general ALT11 [flowseal·z2]` are
back, which is what emptying the file (§3, §7.3) predicts. **Pre-existing, not a regression:**
`zapret_assets` holds 0 rows while `zapret-catalog/assets` holds 120 files; the table was already empty
before the wipe, and nothing on the control/runtime path writes it. It is bookkeeping, and this
iteration does not "fix" it as a side effect.

### 13.2 The packaged binary, the three packs, and the lab

`dist/darwin-arm64/nekotui` was rebuilt from the corrected source. Exporting the same three strategies
with the packaged binary and with `target/debug/nekotui` gives a byte-identical `diff -r`: the
`argv.txt` of `original_bolvan_v2_badsum_1` carries the TLS mod after its fakes,
`original_bolvan_v2_badsum_test` has no mod and no invalid combo, and `bystro292_2` carries
`--dpi-desync-fakedsplit-pattern=tls_clienthello_1.bin` with the asset prefix gone. Exporting from the
*live* catalog with the packaged binary is the proof that matters: it exercises the same compiler the
container would run.

The deflate question that followed has a short answer — **only `pack-v1.jsonl.deflate` needed a
rebuild**. There are exactly three packs, each with its own curated allowlist, golden IR directory and
`pack_id`:

| Pack | Allowlist | IR | `pack_id` | Rebuilt |
|---|---|---|---|---|
| `pack-v1.jsonl.deflate` | `curated.toml` | `fixtures/zapret2/ir/` (19) | `2026.10.6` → `2026.11.2` | **yes** |
| `bobr-v1.jsonl.deflate` | `curated-bobr.toml` | `fixtures/zapret2/ir-bobr/` (1) | `2026.11.1-bobr` | no |
| `zapretgui-z2-v1.jsonl.deflate` | `curated-zapretgui-z2.toml` | `fixtures/zapret2/ir-zapretgui/` (2) | `2026.10.7-zapretgui` | no |

All 19 golden IR files changed because `pack_id` sits in every strategy's `provenance`; only
`flowseal-z2-general-fake-tls-auto-v2.json` has a content change (twelve `tcp_ts_up` tokens). The other
two packs' inputs did not move — the emptied `known-bad.toml` is read by the seeder, **not** by the pack
builder — and only `pack-v1` is embedded in the binary through `include_bytes!`. All three
`zapret-pack-check` runs report "up to date". The two explanatory sentences now live in
`fixtures/zapret2/README.md` so the question does not need asking twice.

Twelve test containers were stopped and removed, dangling images pruned (7.089 MB), no volumes or
networks left, and the 2080–3030 range is free. `nekotui-zapret-exit:latest` was kept deliberately —
it is the product image, not a test container.

### 13.3 The defect that surfaced: a placeholder that stops nfqws before it starts

`bystro292_1.txt` and `bystro292_2.txt` in the pinned corpus ship
`--ipset-ip=XXX.XXX.XXX.XXX/XX,XXX.XXX.XXX.XXX/XX` — bol-van's fill-in marker for the user's own
`googlevideo` CDN addresses. The option is a raw passthrough (IR v1 has no field for an inline address
list), so nothing in the converter could validate it, and it was imported verbatim. nfqws1 **cannot**
parse it: `IDX_IPSET_IP` calls `parse_ip_list` and exits 1 with "failed to add subnets to anonymous
ipset" (`nfq/nfqws.c:3294-3298`) before it touches a packet. A user who enables either strategy sees
an opaque engine failure and blames the compiler.

The fix keeps the option verbatim — repairing or dropping it would change a template the user is meant
to edit — and adds a `placeholder_value` warning at import naming the flag, the value and the fact that
the engine exits at startup. Three tests pin it: the rule, the absence of false positives on `0x…`
payloads and real CIDRs, and the two corpus files themselves. Two rows stay in the catalog; they are
not "broken by conversion", so they do **not** go into `known-bad.toml` (§3, §7.3).

### 13.4 Files

| File | Change |
|---|---|
| `crates/neko-import/src/zapret/batconv.rs` | `ConvertWarningCode::PlaceholderValue`, `placeholder_warning()`, three tests |
| `fixtures/zapret2/README.md` | why all 19 golden IR files change; the three independent packs; only `pack-v1` is embedded |
| `Cargo.toml`, `Cargo.lock`, `project.json` | `0.1.69` → **`0.1.70`** (ADR-0184: `0.1.<iteration>`) |
| `docs/iteration_reports/nekotui-rs-iteration-70-report.md` | this section, the Status pointer, §12 item 5 repointed |
| `CHANGELOG.md` | the finishing-work subsection |

### 13.5 Checks

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` | clean (run after the last source edit) |
| `cargo check --workspace --all-targets --locked` | clean |
| `cargo check --workspace --all-targets --all-features --locked` | clean |
| `cargo test --workspace --locked --no-fail-fast` | **1694 passed, 13 failed, 6 ignored** — re-measured after the last fix (§10.1's 1688 is the earlier run); the 13 are §10.2's sandbox refusals, none in a file this iteration touches, and the three new placeholder tests are in the passing count |
| `scripts/verify-static.py` | **238 passed, 0 failed, 1 warned** (the standing build-cache hygiene notice) |
| `zapret-pack-check` × 3 | 19/59/111 193 B, 1/8/11 615 B, 2/60/100 375 B — all "up to date" |
| packaged vs debug `zapret export` | `diff -r` byte-identical on three strategies |
| live catalog | 193 rows, 0 duplicates, 0 unusable, `integrity_check` ok |

---

## 20. The third wave: six `nfqws2` presets could not work, and the port now says what it owes

Written after §14–§19, on the maintainer's report that `flowseal zapret2 ALT11` was `harmful` again,
that `ALT8` and others showed partial results, and — the sentence that framed the whole wave —
«запрет1 версии нормальные а запрет2 багованые можешь понять посему и почнитть». The instruction that
followed was to read the zapret and zapret2 sources rather than to guess.

### 20.1 The report was accurate, and it was not one defect

The re-measurement of §14 left seven `harmful` rows in the catalog, six of them `nfqws2`. Every
`nfqws1` row that failed measured `unreachable` — some endpoints answered and some did not. **Not one
z1 row was `harmful`.** That asymmetry is the whole finding: a `harmful` row breaks traffic that works
without it (`ADR-0095`), so six of nineteen `nfqws2` rows were worse than useless.

What was ruled out first, because each would have been a different repair:

* **The renderer.** 21 of 21 exported bundles resolve every `--blob`, hostlist, `--lua-init`, function
  name and queue number, and the containers start cleanly — `we have 9 user defined desync profile(s)`,
  hostlists and ipsets loaded, queue 200 bound.
* **A cold exit or a probe race.** A warm exit left running still measured `harmful`, and
  `curl --socks5-hostname 127.0.0.1:2082 https://www.google.com` timed out while the user's own z1
  exit on 2095 and the direct host answered `200` in ~0.38 s.
* **The catch-all profile.** Removing the last profile restored `200`, which made it look like a
  catch-all problem. It was not: the catch-all is *where* the defect sat, not what it was.

### 20.2 The engine says which arguments may touch the real payload

`rawsend_dissect_segmented` opens with `options = options or desync_opts(desync)`
(`lua/zapret-lib.lua:1233`), and `rawsend_opts` reads `repeats` from the same place (`:394`). A
`--lua-desync` step that passes no explicit options therefore **inherits its own arguments as fooling**,
including when it is the step that transmits the real bytes.

The corpus's two idioms are different in kind, and the engine's comments say so: `fakedsplit` builds
`opts_orig` carrying only `tcp_ts_up` and passes it for the real parts — «do not apply fooling to
original parts except tcp_ts_up» (`lua/zapret-antidpi.lua:826`); `hostfakesplit` heads its body with
«FOOLING AND REPEATS APPLIED ONLY TO FAKES» (`:699`). `multisplit` (`:483`) and `multidisorder`
transmit `desync.dis.payload` and pass nothing at all.

Two classes follow, and the six rows fall into them exactly.

### 20.3 The measurements

Each row was brought up as a container exit on a loopback port and bisected by editing the bind-mounted
`argv.txt` and restarting the container — same exit, same endpoints, one argument changed. The engine
predicts a class; only the probe names the argument.

| Preset | Change | Before | After |
|---|---|---|---|
| `general ALT11` | `:repeats=8:tcp_ts=-600000` → `:repeats=8` on six `multisplit` | timeout 10.2 s | `google 200` ×3 |
| `general FAKE TLS AUTO ALT3` | same | timeout 10.2 s | `200` ×3 |
| `general FAKE TLS AUTO v2` | `:tcp_ack=-66000:tcp_ts_up:repeats=11` → `:tcp_ts_up:repeats=11` on six `multidisorder` | timeout 10.2 s | `200` ×3 |
| `general ALT8` | `tcp_seq=2` → `tcp_seq=1000` on seven `fake` | `000` in 0.33 s | `200` ×3, `cloudflare 200` |
| `general FAKE TLS AUTO ALT` | `tcp_seq=2` → `1000` on twelve `fake`/`fakedsplit` | — | `reachable 9/9` (§20.6) |
| `general SIMPLE FAKE ALT` | `tcp_seq=2` → `1000` on six `fake` | `SSL_ERROR_SYSCALL` in 0.24 s | `200` ×3 |

Two of those rows are worth stating on their own, because they are what kept the correction minimal:

* **`repeats` is not the defect.** Removing `repeats=8` as well was *not* necessary: `general ALT11`
  with `repeats=8` kept and only `tcp_ts` removed answered `200` three times, and
  `general FAKE TLS AUTO ALT2` — untouched — carries `repeats=8` on six `multisplit` steps and measures
  `reachable 9/9`. Duplicating a real segment at the same sequence number is wasteful; it is not what
  stalled the flow. `tcp_ts` rewriting the real segment's timestamp is.
* **`tcp_seq` is a natural experiment over the whole corpus.** Five presets use exactly two values and
  the split is perfect: `2` in `general ALT8`, `general FAKE TLS AUTO ALT` and `general SIMPLE FAKE ALT`
  (all three `harmful`), `1000` in `general ALT4` and `general FAKE TLS AUTO ALT2` (both
  `reachable 9/9`). No preset with `2` works and no preset with `1000` fails, which is why P6's
  threshold is a measurement rather than a theory. The mechanism is TCP, not zapret: the receiver keeps
  whichever segment arrives first, so a fake shifted by two bytes overlaps the real payload by all but
  two and *is* the payload — the peer reads a TLS record whose length field is off by two and resets.

### 20.4 The corrections, and what now refuses them

Six presets changed, by one argument per step: `:tcp_ts=-600000` off twelve `multisplit` steps,
`:tcp_ack=-66000` off six `multidisorder` steps, and `tcp_seq=2` → `1000` on twenty-five `fake` /
`fakedsplit` steps. `repeats` and `tcp_ts_up` stayed where upstream put them.

`scripts/zapret-z2-port-lint.py` gained **P5** (a step that sends the real payload must not forge
`tcp_ts`/`tcp_ack`/`tcp_seq`/`tcp_md5`) and **P6** (a fake's `tcp_seq` shift must be at least 1000), and
P2 was scoped to fakes — adding `tcp_ts_up` cannot repair a forged ack on a real segment, so P5 owns
that case. Both rules are proven non-vacuous: a copy of the corpus with the corrections reverted yields
**29 findings across five presets — 16 P5, 13 P6 —** and moves the summary line from `22 of 22` to
`17 of 22`. The committed corpus is `22 of 22`.

The pack moved `2026.11.2` → **`2026.11.3`** (19 strategies, 59 assets, 111 042 bytes), the 19 golden IR
files were regenerated, `curated.toml` carries a correction table with the reason per preset, and
`fixtures/zapret2/README.md` carries the six new digests. `ADR-0199` records the decision and the
boundary it keeps: a preset is corrected only when one argument explains it; one that needs a rewrite
is recorded as unusable instead.

### 20.5 Why the `flowseal·z2` band has no ALT9

The maintainer asked twice, having looked at the tester's group and at the curatorial file. The answer
is a **naming rule**, and it is now written where the entries are rather than in a report only.

* The pinned `zapret2-youtube-discord@7d5aec1` corpus has **70** presets. 49 fail a gate (G2: a Lua
  function the pinned index does not have; G4: a capture window past the 10 000-port cap). **21** pass
  every gate, and all 21 are `general*`.
* The allowlist takes **19** of those 21. The two it leaves out are `general ALT9 1.9.4` and
  `general ALT9 1.9.5`, excluded by §1.2's criterion — «no version in the name» — not by a gate.
* They are not missing from the catalog. `curated-zapretgui-z2.toml` installs the same two names on the
  same engine at sort **4000/4010**, `known-duplicates.toml` records that the pair is one lineage
  rather than two strategies, and both measured `reachable 9/9` in §15.

So `flowseal·z2` is nineteen rows with no ALT9 **by design**, and ALT9 on `nfqws2` appears under
`[zapretgui]`. `curated.toml` now states that in a table beside the source pin, the pack README repeats
it in the exclusion row, and `fixtures/zapret2/README.md` already said it at the corpus.

### 20.6 The live catalog, wiped and seeded again

On the maintainer's request the strategies were deleted and the pipeline was run from empty with the
rebuilt binary: `import` → `pack-install` → `pack-install-bobr` → `import-suppliers` →
`pack-install-zapretgui`. Backup: `catalog-v1.sqlite3.pre-reseed-20261111-231848.bak` (273 MB).

| Quantity | Value |
|---|---|
| rows | **193** — 171 `nfqws1`, 22 `nfqws2` |
| distinct names | 193 |
| `sort_order` | 0 … 4010 |
| packs | `2026.11.3` ×19, `2026.11.1-bobr` ×1, `2026.10.7-zapretgui` ×2 |
| `pragma integrity_check` | `ok` |

Then the six corrected rows were re-measured through the tester with `--refresh`:

| Preset | §14/§19 | Now |
|---|---|---|
| `general FAKE TLS AUTO ALT` | `harmful 0/9` | **`reachable 9/9`** |
| `general FAKE TLS AUTO ALT3` | `harmful 0/9` | **`reachable 9/9`** |
| `general FAKE TLS AUTO v2` | `harmful 0/9` | **`reachable 9/9`** |
| `general ALT11` | `harmful 0/9` | `unreachable 8/9` |
| `general ALT8` | `harmful 0/9` | `unreachable 7/9` |
| `general SIMPLE FAKE ALT` | `harmful 0/9` | `unreachable 7/9` |

**The catalog holds zero `harmful` rows, from six.** The three that stayed `unreachable` are the
ordinary shape: the strategy works and its `YouTube` coverage does not, which is §12 item 4's open
question about the wave and not a defect in the preset.

### 20.7 Files

| File | Change |
|---|---|
| `fixtures/zapret2/presets/flowseal/general ALT11.txt` | six `multisplit` steps: `:tcp_ts=-600000` removed |
| `…/general FAKE TLS AUTO ALT3.txt` | same |
| `…/general FAKE TLS AUTO v2.txt` | six `multidisorder` steps: `:tcp_ack=-66000` removed |
| `…/general ALT8.txt`, `…/general FAKE TLS AUTO ALT.txt`, `…/general SIMPLE FAKE ALT.txt` | `tcp_seq=2` → `1000` |
| `scripts/zapret-z2-port-lint.py` | rules **P5**, **P6**; P2 scoped to fakes; docstring carries the measurements |
| `packaging/zapret-pack/curated.toml` | `pack_id` `2026.11.3`, the source section, the ALT9 table, the correction table, six entry comments |
| `packaging/zapret-pack/pack-v1.jsonl.deflate`, `fixtures/zapret2/ir/*.json` | rebuilt and regenerated |
| `packaging/zapret-pack/README.md` | the `2026.11.2` → `2026.11.3` section, the band table brought up to date, the ALT9 exclusion row |
| `fixtures/zapret2/README.md` | «the one correction» → «the corrections», six new digests, both mechanisms |
| `docs/zapret-z1-to-z2-adaptation.md` | new §4.5 (the real-payload rule), §7's counts re-measured, §9.1 extended to the five that came after it |
| `docs/adr/ADR-0199-a-preset-that-cannot-work-is-corrected-and-measured.md` | new |
| `crates/neko-control/tests/zapret_slice.rs` | the pinned `pack_id` follows the artifact |
| `CHANGELOG.md`, `docs/working/nekotui-rs-iteration-70-working.md` | the third-wave subsection and §11 |

### 20.8 Checks

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` | clean (run after the last Rust edit) |
| `cargo check --workspace --all-targets --locked` | clean |
| `cargo check --workspace --all-targets --all-features --locked` | clean |
| `cargo test --workspace --locked --no-fail-fast` | **1707 passed, 13 failed, 6 ignored** — the 13 are §10.2's sandbox refusals (`ps failed: Operation not permitted` in `neko-platform::identity`/`owner_lock`, `neko-control::recovery_slice`, `neko-runtime::recovery`/`warp::engine`; `Can't assign requested address` in `zapret::lan_relay`), none in a file this wave touches. One genuine failure was found and fixed on the way: `zapret_slice` pinned `pack_id = "2026.11.2"` |
| `scripts/verify-static.py` | **238 passed, 0 failed, 1 warned** (the standing build-cache hygiene notice) |
| `scripts/zapret-z2-port-lint.py` | **22 of 22** presets satisfy P1–P6; the mutation probe over a reverted copy gives 29 findings (16 P5, 13 P6) and `17 of 22` |
| `zapret-pack-check` × 3 | `2026.11.3` 19/59/111 042 B, `2026.11.1-bobr` 1/8/11 615 B, `2026.10.7-zapretgui` 2/60/100 375 B — all "up to date" |
| live catalog | 193 rows, 0 duplicates, 0 `unusable`, **0 `harmful`**, `integrity_check` ok |
