# Iteration 69 — the strategy that could not be imported, and the direction the IR was missing

**Status:** `SUCCESS` for `nekotui` — every item this iteration was asked for is implemented, and the
catalog was re-seeded and re-measured end to end (§11). `PARTIAL` for the task as a whole: item 4
(zscout's ranking, the other project's iteration 3) is **not started** — it needs the tester's new
signal, which now exists, and is the next thing to do (§12).
**Base:** `636fcda` (iteration 68).
**Branch:** none — the changes are in the working tree, uncommitted.
**Working document:** `docs/working/nekotui-rs-iteration-69-working.md`
**Records:** six ADRs — `ADR-0185` (a capture window has a direction), `ADR-0186` (a strategy-owned Lua
module is IR data), `ADR-0187` (a full house is measured twice), `ADR-0188` (a strategy measured bad is
filtered at seeding), `ADR-0189` (a name held on two engines carries its engine), `ADR-0190` (a verdict
with no numbers keeps its reason).
**Artifact:** `packaging/zapret-pack/bobr-v1.jsonl.deflate` (1 strategy, 8 assets, 11 591 bytes
deflated), the two existing packs rebuilt after the band renumbering, and a re-seeded catalog of
**186 strategies** (165 `nfqws1` + 21 `nfqws2`, zero names held twice).

---

## 1. What was asked, and where it ended

| # | Task | State |
|---|---|---|
| 1 | Vendor `general ALT13 mod+TIMER [bobr]` into the vendored folder, add the known-bad file, and fix the seeding band weighting | **done** — `just bobr-pack-build` builds it, the display name is exactly what was asked for, its Lua module is an asset, the pipeline installs it before the other suppliers' corpus, and the known-bad file is now **consulted by the seed** (§11.1) |
| 2 | Fix the 17 names that live twice (`nfqws1` + `nfqws2`), because `nekotui zapret test "<name>"` answers `names 2 strategies` and that is what made `9/9` look like a lie | **done** — a curated `display` override puts the engine inside the bracket (`general ALT11 [flowseal·z2]`); a fresh seed holds every name once and `ambiguous_names()` is empty (§11.2) |
| 3 | Improve the strategy tester, keeping the grey/blue/green scheme and lowering `Y` → `y` when the extra measurement disagrees | **done** — one HTTP/2 pass, gated three ways; a group the second pass loses moves to `partial_groups` and the row reads `9/9 D+G+C+y` in blue (§11.3) |
| 4 | Improve zscout's ranking/screening | **not started** — iteration 3 of the other project; it consumes the signal §11.3 now produces, and §12 says what it starts from |

Two items that were **not asked for** were found and fixed on the way, because the first was a
prerequisite of item 1 and the second was a gate that had never run:

| # | Found | State |
|---|---|---|
| 5 | The capture rule steered **outbound only**, and the pack builder **refused** any `--in-range` but `x` — so the `bobr` strategy could not be imported at all, and would have been actively harmful if it could | **done** — `WindowSpec::inbound`, an `input` chain in `capture::ruleset`, G3 relaxed (§2) |
| 6 | `restore_never_calls_ensure_primary` had no `#[test]`, so §16.2's in-crate half had never run | **done** — registered, green, the `dead_code` warning gone (§7) |

---

## 2. The finding: a strategy can ask for a direction, and the product had no word for it

The vendored strategy is not a preset from a repository. It is the measured `general ALT13` profile
plus an idle watchdog, and the watchdog only works if **both directions reach the engine**:

```
--lua-desync=stall_arm:after_ms=3000:goal=65536   # outbound ClientHello: start a timer
--in-range=a --out-range=x --payload=all --lua-desync=stall_progress   # inbound: cancel it
--in-range=x --out-range=a --payload=known --lua-desync=stall_progress # outbound: prove liveness
```

`stallaware.lua` says it in its own header: *"Both directions must reach nfqws2, otherwise the
progress half never runs and every healthy connection is killed 3 s in."* Three separate facts made
that impossible to express, and each was a real defect rather than a missing feature:

1. **`WindowSpec` had no direction.** The module documentation in `capture.rs` said so explicitly —
   "an inbound window is not merely unimplemented here, it is **unrepresentable in the IR**" — and
   the handbook recorded it as gap Z11.
2. **G3 refused the strategy.** `pack.rs`'s direction gate refused any `--in-range` other than the
   literal `x`, with the reason "asks for a direction the IR cannot express". That reason was true
   when it was written.
3. **The compiler already emitted `--in-range=`.** So the one half of the pipeline that had to
   *interpret* the direction compiled it faithfully into an argv the engine could not receive.

The fix is three lines of IR and one chain, and the interesting part is where the direction is
*decided*: once, by the preset parser, from the same scan the gates read
(`requirements.directed_in_range`). `capture.rs` only reads it. A second derivation in the compiler
would have been two answers waiting to disagree, which is the failure this project keeps recording.

`capture::ruleset` now renders, when and only when the window says so:

```
add chain inet nekotui-zapret input { type filter hook input priority -150; }
add rule inet nekotui-zapret input meta mark and 0x40000000 == 0 tcp sport { 443 } queue num 200 bypass …
```

`sport`, not `dport`: a packet arriving from the peer carries the *server's* port as its source, so a
`dport` match in the `input` chain would steer nothing and nft would accept the batch anyway. A
`Direction` enum keeps the chain and the port field together so a later rule cannot get that wrong.
The priority is upstream's `input_hook` (−150), before the default `filter` priority, for the reason
`postrouting` is at 99: a firewall that drops the packet first would hide the flow from the strategy
that exists to repair it.

**`--wf-*-in` is still refused**, and the reason did not change: it declares an inbound *port set* of
its own, the IR carries one set for both directions, and accepting it would steer the wrong ports and
look like success. `--in-range` is now accepted because it is a statement about which packets a
*step* sees, not about which ports the capture owns.

---

## 3. The strategy: `general ALT13 mod+TIMER [bobr]`

A pack of its own (`packaging/zapret-pack/curated-bobr.toml`, `upstream/bobr.toml`) rather than an
entry in `curated.toml`, because its provenance is two things and a pack header carries one: the
preset body is Flowseal's `general ALT13` (MIT, pinned by the licence digest the Flowseal pack
already pins), and `stallaware.lua` is authored in this repository's lab. `revision` is
`local-<sha256 of the preset>` — there is no commit that contains the assembled file, and a branch
name would be a lie.

What the watchdog is for, in the measurement's own words: ALT13 breaks rule A (the silent drop of a
ClientHello by SNI) and does nothing about rule B — the request is delivered and ACKed, the answering
ServerHello never comes, the client's stack has nothing unacknowledged so it never retransmits, and
zapret-auto's `standard_failure_detector` (which counts outgoing retransmissions) stays silent. The
flow hangs for 25 s. The same cache address answers 40–50% of the time, so the only lever is to make
a failed attempt cheap: 3 s. 3000 ms and not 1800 ms because the interleaved measurement (detector
off 15/20, 3000 ms 16/20, off 12/20, 3000 ms 13/20) showed the tighter budget converted healthy slow
handshakes into failures and bought nothing.

The measured IR is in `fixtures/zapret2/ir-bobr/bobr-z2-general-alt13-mod-timer.json` and contains
exactly what the bundle's `argv.txt` contains: window `{tcp: [443], udp: [443], inbound: true}`, four
blobs, three profiles, and `stall_progress` in both directions in **the same profile** — a separate
inbound profile placed after p1 would never be reached, because profiles stop at the first match and
`--ipcache-hostname=1` has already mapped the cache address to a name the p1 hostlist matches.

---

## 4. The Lua module is data, and that is the whole design

The pinned Lua is a closed `Copy` enum of six modules under `/opt/zapret2/lua`
(`lua_index.rs`), and the compiler resolves every `--lua-desync` name against it. A seventh file that
belongs to **one strategy** cannot be a variant of that enum — the enum's answer to "where does this
file live" is `container_path()`, and a strategy's file lives in the engine's working directory,
materialised from the pack's content-addressed store like any blob.

So it is IR data:

```rust
pub struct Nfqws2LuaModule {
    pub name: String,           // the file stem; the asset is `<name>.lua`
    pub asset: AssetRef,
    pub functions: Vec<String>, // what the module defines as globals
}
```

and the pipeline carries it end to end:

| Stage | What it does |
|---|---|
| `curated-bobr.toml` | `lua = "stallaware.lua"` — one string, because the file name is the module name |
| `pack.rs` `lua_functions` | reads the bytes and extracts the globals; `local function` and `function a.b` are not exports |
| G2 | accepts a `--lua-desync` name the module defines, and refuses one it does not |
| V9 | refuses a module whose asset name is not `<name>.lua`, a non-identifier name, a non-identifier export, or one export twice |
| `compile_nfqws2` | builds a `custom` map and refuses a custom name the pinned Lua already defines — the pinned module loads first and would win |
| argv | `--lua-init=@/zapret/stallaware.lua`, after `lib`/`antidpi` and **before** `auto`/`obfs` |
| `assets.rs`, `pack_assets` | the file is a referenced asset, so it is materialised under the name `--lua-init` names |

The order is asserted by a test, not by a comment: a module loaded after a caller that uses it is a
Lua error at activation, which is the class of failure this iteration exists to stop shipping.

---

## 5. The bands, and why two packs may not share a range

`sort_order` is one integer per row and every writer shares one number line, so two packs that claim
the same range do not "sort roughly" — they interleave. `curated-z2` and `zapretgui-z2` were **both**
2000–2999, and both are installed into the same database by the same pipeline. The 149 supplier rows
make it worse: `zapret_insert` gives an imported row `MAX(sort_order) + 10`, so the corpus lands in
whatever range is free at the moment it is imported.

| Band | `sort_order` | Filled by |
|---|---|---|
| `flowseal-z1` | 0–999 | the `.bat` corpus |
| `flowseal-z2` | 1000–1199 | `curated.toml` |
| `bobr-z2` | 1200–1299 | `curated-bobr.toml` |
| (appended) | 1300–2999 | `import-suppliers` |
| `curated-z2` | 3000–3999 | hand-picked non-Flowseal presets (empty) |
| `zapretgui-z2` | 4000–4099 | `curated-zapretgui-z2.toml` |
| user/imported | 4100+ | `Manual`, `Imported`, `BatConvert` |

and the pipeline is `import` → `pack-install` → `pack-install-bobr` → `import-suppliers` →
`pack-install-zapretgui`, in all three recipes that compose it (`zapret-ctr-import`,
`zapret-ctr-import-app`, `zapret-ctr-setup`).

**The residual is stated rather than hidden.** The append rule makes the *imported* range
order-dependent: a hand-run `import-suppliers` on an empty database numbers its rows from 0 and a
later `pack-install` writes 1000+ on top of them. The recipes always run the pipeline in the order
above. The fix, if that stops being true, is a `--sort-base` on `zapret import` — which needs
`zapret_insert` to take an explicit order, the way `ZapretPackRow` already does for packs.

---

## 6. Files

| File | Change |
|---|---|
| `crates/neko-domain/src/zapret.rs` | `Nfqws2LuaModule`; `Nfqws2Program::lua`; `WindowSpec::inbound` (not serialised when false); rule **V9** |
| `crates/neko-runtime/src/zapret/compile_nfqws2.rs` | the `custom` map, the shadow refusal, `--lua-init=@/zapret/<file>`, two new tests |
| `crates/neko-runtime/src/zapret/capture.rs` | `Direction`, `INPUT_CHAIN`, `INPUT_HOOK_PRIORITY`, the inbound chain, four new tests |
| `crates/neko-runtime/src/zapret/assets.rs` | a strategy module is a referenced asset |
| `crates/neko-runtime/src/zapret/compiler.rs`, `exit.rs` | `inbound: false` in the window literals; no logic |
| `crates/neko-import/src/zapret/pack.rs` | `CuratedEntry::lua`; `lua_functions`; `is_lua_identifier`; G2 accepts a custom name; G3 relaxed; `pack_assets` includes the module |
| `crates/neko-import/src/zapret/z2preset.rs` | `parse_with_lua`; `window.inbound` derived from the scan |
| `crates/neko-import/src/zapret/known_bad.rs` *(new)* | the ignore file: parser, matcher, seven tests |
| `crates/neko-import/Cargo.toml`, `Cargo.lock` | `toml` (already a workspace dependency, used by `neko-runtime`) |
| `crates/neko-control/src/layer.rs` | the orphan test registered (§7) |
| `packaging/zapret-pack/curated-bobr.toml` *(new)*, `upstream/bobr.toml` *(new)* | the pack and its manifest |
| `packaging/zapret-pack/curated.toml`, `curated-zapretgui-z2.toml` | the band table and the numbers |
| `fixtures/zapret2/presets/bobr/general ALT13 mod+TIMER.txt` *(new)* | the preset |
| `fixtures/zapret2/assets/bin/stallaware.lua`, `tls_clienthello_sochi_park.bin` *(new)* | the module and the blob it needed |
| `fixtures/zapret2/ir-bobr/` *(new)* | the golden IR |
| `justfile`, `scripts/zapret-ctr.sh` | `bobr-pack-build`, `bobr-pack-install`, `pack-install-bobr`, the pipeline order |
| `packaging/zapret-pack/{pack,zapretgui-z2,bobr}-v1.jsonl.deflate` | rebuilt (the first two changed only by their `sort_order`) |

## 7. A gate that had never run

`crates/neko-control/src/layer.rs` carried `fn restore_never_calls_ensure_primary()` with **no
`#[test]`**, and its doc comment (§16.2) had drifted onto the test below it. The only symptom was a
`dead_code` warning, and it is pre-existing at `HEAD` (commit `37de296`, the snapshot layer) — not
this iteration's. Registered, and it passes: the production half of the file names no
`ensure_primary(`. A gate that never fires is indistinguishable from a gate that always passes, which
is why it was fixed rather than deleted or silenced.

## 8. What was designed here, and finished in §11

The four items below were **designed** in the first half of this iteration and left unimplemented; the
second half implemented all three that belong to `nekotui`. The sections are kept as the design record,
because the reasoning that chose each shape is what §11.1–§11.3 then had to honour.

### 8.1 The known-bad file is read by nothing yet

`known_bad.rs` parses `packaging/zapret-pack/known-bad.toml`, refuses an unknown engine/verdict and a
duplicate triple, maps `broken-by-conversion` onto `TestOutcome::Unusable` (the vocabulary has three
outcomes and the file has three verdicts; the third is a cause, not a fourth outcome), and matches on
`(source, engine, upstream name)`. Seven tests pass, including `the_committed_file_parses` over the
real file.

What is missing is the wiring, and it is **two sites, not one**: `import_directory` (the z1 corpus,
where six of the seven entries live) and `pack_install` (the one z2 entry, `general ALT11 [flowseal]`,
which is the harmful one). Each needs an `include_skipped` flag threaded to the CLI, and the batch
outcome needs a `skipped` list that is not a failure list — a skip is the intended behaviour and must
not make the command exit non-zero. Estimated at nine call sites; deferred rather than half-wired,
because a filter that covers the z1 half and not the z2 half would hide the one entry a user is most
likely to hit.

### 8.2 The duplicate names: the fix is a curated `display` field

Seventeen display names exist twice, one row per engine, and that is **by design** (ADR-0086: the name
lookup is scoped to `(group, name, engine_family)`). The complaint is not that two rows exist; it is
that a bare name cannot address one of them, and that a `9/9` read off one row was taken for the other.

What already exists: the refusal names each candidate's id and the qualified form
(`nfqws1:…`/`2:…`), and the snapshot restore uses exactly that (`exit_selector`, iteration 68).

The fix that does not ripple: a curated entry may declare its own display name
(`display = "general ALT11 [flowseal] (z2)"`), and `PresetSource` grows a `display_override` used
**only** by `display_name()` — never by `slug()`, which is the pack's reconciliation key. Seventeen
lines of TOML, one field, no runtime lookup, no idempotency trap. The suffix is data rather than a
rule, which is also why `general ALT13 mod+TIMER [bobr]` keeps the name that was asked for: bobr has
no z1 twin, so nothing appends anything to it.

Rejected alternatives, and why: suffixing every z2 row (breaks the bobr name, which was an explicit
requirement); renaming at insert time in the store (needs an idempotency rule, because a re-import
would compute `name (z2)` from a row already called `name (z2)`); a build-time lookup of the z1 corpus
(couples the pack builder to a corpus it is not given).

### 8.3 The tester: one HTTP/2 pass, and a letter that can go down

Confirmed: `reqwest` is built with `default-features = false` and no `http2`, so the tester is
HTTP/1.1 only; and `zapret_degree_color` reads `answered/total` alone, so a full house is green
whatever the groups say.

The measurement that motivates it: ALT4 z2 reads `9/9` over h1 and `8/9` over h2 —
`redirector.googlevideo.com` returns `000` after 3.00 s — while ALT13 and ALT9 are `9/9` on both. So
the h1 full house cannot tell a strategy that works from one that breaks the browser, and that is the
same shape of blindness as the duplicate names.

The design, unchanged from the working document: add `http2` to `reqwest`; run **one** h2 pass only
when h1 answered every endpoint (so an h2 failure is attributable — the same host answered moments
earlier in the same run); feed an h1→h2 mismatch into `partial_groups`; and make green require
`answered == total && partial_groups.is_empty()`. The letters follow: a group whose extra measurement
disagrees loses its capital (`Y` → `y`), and `n/9` stays the h1 count. The `≤2` grey / `3–8` blue /
full-house green scale is untouched.

### 8.4 zscout

Iteration 3 of the other project. The ranking rule the audit asks for (separate a 7/7 that breaks the
browser from a 7/7 that works, using the h2 and `yt_dlp` data the run already has) is the same
insight as §8.3 and should be written after the tester produces the signal, not before.

## 9. Checks

| Check | Result |
|---|---|
| `cargo check --workspace --all-targets --locked` | **pass** (27.68 s, pinned toolchain 1.99.1) |
| `cargo test -p neko-runtime --lib zapret::capture` | **16 passed / 0 failed** (4 new) |
| `cargo test -p neko-runtime --lib zapret::compile_nfqws2` | **9 passed / 0 failed** (2 new) |
| `cargo test -p neko-import --lib zapret::pack` | **20 passed / 0 failed** (2 new, one replaced) |
| `cargo test -p neko-import --lib zapret::known_bad` | **7 passed / 0 failed** (all new) |
| `cargo test -p neko-control --lib restore_never_calls_ensure_primary` | **1 passed** (§7) |
| `cargo check -p neko-control --all-targets --locked` | **no warnings** — the `dead_code` one is gone |
| `just bobr-pack-build` (`xtask zapret-pack --curated curated-bobr.toml …`) | **1 strategy, 8 assets, 0 excluded, 11 591 bytes deflated** |
| the two existing packs rebuilt after the renumbering | **19 + 2 strategies, 0 excluded**, and the 21 golden IR files are byte-identical to `HEAD` |
| `cargo test --workspace --locked --no-fail-fast` | **3 targets failed, none of them this iteration's** — see below |
| `cargo fmt --all -- --check` | **pass** (no output, exit 0) |
| `scripts/verify-static.py` | **238 passed, 0 failed, 1 warned** — the warning is the recorded "repository has no generated build caches" (`dist/`, `target/`, `.git/`), not a finding |
| clippy | run in §11.5, after the second half — the gate is attribution, not exit status |

The workspace run's failures, attributed:

| Target | Tests | Cause | Attribution |
|---|---|---|---|
| `neko-runtime --lib` | 4 (`zapret::lan_relay`) | `Can't assign requested address` binding `127.0.0.2` — macOS puts only `127.0.0.1` on `lo0` | **pre-existing and documented**: iteration 67's report records the same four, and `lan_relay.rs` is untouched by this iteration (`git diff` empty). The remedy is `sudo ifconfig lo0 alias 127.0.0.2 up` |
| `neko-platform --lib` | 4 (`identity`, `owner_lock`) | `ps` is refused by the sandbox | **pre-existing**: the recorded sandbox class in the project's memory |
| `neko-control --test recovery_slice` | 2 | the same identity lookup, via the recovery path | **pre-existing**, same class |

## 10. Records

- **ADR-0185** — *a capture window has a direction*: `WindowSpec::inbound`, the `input` chain at
  priority −150, `sport`, one queue for both directions, and why `--wf-*-in` is still refused.
- **ADR-0186** — *a strategy-owned Lua module is IR data*: `Nfqws2Program::lua`, V9, the
  `--lua-init=@/zapret/<file>` token position, and why the pinned `LuaModule` enum stays closed.
- **ADR-0187** — *a full house is measured twice*: the three gates on the HTTP/2 pass, the demotion
  into `partial_groups`, and the one condition `zapret_degree_color` gained.
- **ADR-0188** — *a strategy measured bad is filtered at seeding*: `known-bad.toml`, the three
  verdicts, `SeedFilter`, and why the corpus keeps every file.
- **ADR-0189** — *a name held on two engines carries its engine*: the curated `display` override, the
  `·z2` suffix inside the bracket, and the uniqueness check in the pack builder.
- **ADR-0190** — *a verdict with no numbers keeps its reason*: `test_reason` (`migration 0022`), the
  unconditional write, and why the TUI still shows one word.

---

## 11. The second half: the filter, the names, the tester, the reason

Everything below was done after the report's first draft. The design sections it honours are §8.1–§8.3;
the two items that are new to this section (the reason column, and the re-seed) were found while
implementing them.

### 11.1 The known-bad file is now the seed's filter, and a skip is reported

`SeedFilter { known, include_skipped }` (`neko-control/src/zapret.rs`) is **one predicate with two
callers**: `import_directory` consults it before `import`, and `pack_install` consults it through
`pack_install_filtered`. One predicate because the pack path holds the one entry a user is most likely
to hit — `general ALT11 [flowseal·z2]`, the `harmful` row — and a filter wired into the importer and
forgotten here would install exactly that row.

`ZapretSkip { source_file, name, engine, verdict, reason, evidence }` rides on both reports and counts
toward `total()`, so the counts add up and the CLI can print `144 of 149` rather than a number that
silently disagrees with the corpus. `--include-skipped` is the per-invocation override; the corpus is
never edited.

`Verdict` is its own three-value enum rather than a `TestOutcome`: `broken-by-conversion` is a defect
in **our** packing (`bystro292_1` never got `tls_clienthello_1.bin`), and flattening it into `unusable`
is what made the audit's class B invisible.

Measured through the real CLI on a throwaway home, and pinned by two integration tests:

```
imported 144 of 149 strategies — 5 skipped
  unusable            general FAKE TLS AUTO [flowseal]                     could not mod tls
  unusable            original_bolvan_v2_badsum [bolvan]                   could not mod tls
  unusable            original_bolvan_v2_badsum_3 [bolvan]                 could not mod tls
  unusable            YTDisBystro_31_1 [zapretgui]                         could not mod tls
  broken-by-conversion bystro292_1 [zapretgui]                            could not read bin/tls_clienthello_1.bin
```

### 11.2 The seventeen names: the engine goes inside the bracket

`CuratedEntry::display: Option<String>` → `PresetSource::display_override` → `display_name()`. The
override replaces the **name** and never the slug, and the pack builder refuses two entries with one
display name (an empty one too), so uniqueness is checked where names are assigned rather than hoped
for in a catalog seeded from three sources.

The audit prescribes the shape and it is right: the bracket already means "where this came from", so
`general ALT11 [flowseal·z2]` reads as one fact rather than as a qualifier bolted on after it. A `(z2)`
suffix, which this iteration wrote first, reads as part of the strategy's own name.

`verify-static.py`'s pack check was repointed, not removed: an entry with a `display` must start with
`"<upstream name> ["`, so an override may rename the source token and nothing else.

### 11.3 The tester: one HTTP/2 pass, and a letter that can only go down

`Negotiation { Http1, Http2 }` is a **required** parameter of `ZapretProbe::probe` — an implementation
that silently ignored it would make the second pass a copy of the first. `ZapretTestReport::http2`
holds the second pass, empty meaning "not measured", and `degree()` moves a group from `clear_groups`
to `partial_groups` when the two passes disagree.

The pass runs only after a full house over h1, only over h1's own route, and never on
`ProbeRoute::Host` — the three conditions in `ZapretTester::test`'s comment, each with its own reason.
`zapret_degree_color` gained one condition (`partial_groups.is_empty()`), and the rule can only ever
demote: a strategy that missed an endpoint over h1 was never asked over h2, so nothing can be promoted.

The visible result, asserted end to end in `a_group_the_second_pass_lost_takes_the_cell_out_of_green`:

```
before:  9/9 D+Y+G+C   green      (h1 only)
after:   9/9 D+G+C+y   blue       (h2 lost YouTube's CDN endpoint)
```

`n/9` is still the h1 count, the database columns are unchanged, and the demotion survives a restart
because `test_partial_groups` is already a column (`migration 0013`).

### 11.4 The reason a verdict has no numbers

`ZapretTestReport::reason`, `unusable_report(id, reason)`, `zapret_strategies.test_reason`
(`migration 0022`, schema 22) and a `why` line in the CLI. The column is written on **every**
observation with `''` when there is nothing to explain, so a strategy that was `unusable` yesterday
cannot keep its refusal text beside today's green row.

The TUI does not show it, by the maintainer's decision for this iteration: `ADR-0092`'s one-word row is
untouched and the column exists so the reason outlives the daemon's 10 MB log rotation.

`migration 0022` is the first step to change an **existing** table, so the two additivity guards were
repointed: `migration_20_is_additive`/`migration_21_is_additive` undo the column in their rewind and
compare the altered table by **column superset** rather than by byte equality — no column may
disappear, which is the property the handbook's rebuild warning is about. The v13 rebuild test compares
the pre-migration shape as a **prefix** of the post-migration one, for the same reason.

### 11.5 The re-seed: what was deleted, what came back, and what it proves

The maintainer asked for the zapret strategies to be deleted from the **system** database and nothing
else, then re-seeded. Done with the TUI and the daemon down:

| Step | Evidence |
|---|---|
| Backup | `catalog-v1.sqlite3.pre-reseed-20261111-155856.bak`, `PRAGMA integrity_check` = `ok`, 192 rows |
| Delete | `DELETE FROM zapret_strategies` with `PRAGMA foreign_keys = ON`; the two `ON DELETE SET NULL` references (`zapret_engine_state.active_strategy_id`, `last_strategy_id`) were nulled by the cascade, every other table's row count unchanged |
| Re-seed | `import` 21 of 22 → `pack install` 18 → `pack install bobr` 1 → `import-suppliers` 144 of 149 → `pack install zapretgui` 2 = **186 strategies** |
| Invariants | 165 `nfqws1` + 21 `nfqws2`; **zero names held twice**; 16 `·z2` rows; every known-bad row absent; `general ALT11 [flowseal]` resolves unambiguously; `general ALT11 [flowseal·z2]` correctly absent |

One count moved on its own and was checked rather than assumed: `runtime_layer_auto` went from 1 row to
0. It was **already 0 in the pre-delete backup** — the row disappears when the TUI is killed, and the
table has no foreign key to `zapret_strategies` at all, so the delete did not touch it.

### 11.6 Files

| File | What changed |
|---|---|
| `crates/neko-runtime/src/zapret/tester.rs` | `Negotiation`, the required probe parameter, `ZapretTestReport::{http2, reason}`, the three gates on the second pass, `degree()`'s `second_agrees`, `HttpsProbe::host_http2`, `unusable_report(id, reason)` |
| `crates/neko-tui/src/table.rs` | `zapret_degree_color` takes the whole degree; green requires `partial_groups.is_empty()` |
| `crates/neko-store/migrations/0022_zapret_test_reason.sql` *(new)* | the additive column |
| `crates/neko-store/src/{migrations,actor,layer}.rs` | register 0022, schema 22; `test_reason` on the write path; the two additivity guards repointed |
| `crates/neko-control/src/zapret.rs` | `SeedFilter`, `ZapretSkip`, `pack_install_filtered`, `ambiguous_names()`, the reason on both record sites |
| `crates/neko-control/tests/zapret_slice.rs` | two new tests: the 149/144/5 filter and the pack's one skipped row, plus `ambiguous_names()` |
| `crates/neko-import/src/zapret/{pack,z2preset,batconv}.rs` | `display` on a curated entry, the uniqueness check, `PackOrigin` |
| `crates/neko-import/src/zapret/known_bad.rs` | `Verdict` as a three-value enum |
| `bins/nekotui/src/zapret.rs` | `--include-skipped`, the skip report, the `h2` block, the `why` line |
| `packaging/zapret-pack/curated.toml` | 17 `display` lines and the band table annotated with the measured seed |
| `scripts/verify-static.py` | the pack check honours `display`; the schema pin moves to 22 |

### 11.7 Checks

| Check | Result |
|---|---|
| `cargo check --workspace --all-targets --locked` | **pass**, no warnings |
| `cargo test -p neko-runtime --lib tester` | **36 passed / 0 failed** (6 new: the demotion, the agreement, the two gates, the route through both passes, the reason) |
| `cargo test -p neko-tui --lib zapret_table` | **12 passed / 0 failed** (2 new: the demotion out of green, and a partial row staying blue) |
| `cargo test -p neko-store --lib` | **51 passed / 0 failed** (2 new: the reason round-trip and the v21→v22 step) |
| `cargo test -p neko-control --test zapret_slice` | **8 passed / 0 failed** |
| `cargo test -p neko-import --lib` | **212 passed / 0 failed** |
| `cargo test --workspace --locked --no-fail-fast` | **3 targets failed, none of them this iteration's** — the same sandbox classes §9 records (`127.0.0.2` binds, `ps` refusals, the recovery slice), plus one load-flaky port test that passes in isolation |
| `cargo fmt --all -- --check` | **pass** (exit 0, no output) |
| clippy (attribution, not exit status) | 345 findings at the tree's baseline, **0 on a line this iteration added** — measured by intersecting `clippy`'s `--> path:line` with `git diff -U0`'s added ranges |
| `scripts/verify-static.py` | **238 passed, 0 failed, 1 warned** — the warning is the recorded "repository has no generated build caches" |

Two findings on added lines were fixed rather than accepted: three `doc_markdown` items and four
`assert_is_empty` items (rewritten as `assert_eq!(…, Vec::new())`, which also prints the contents on
failure).

---

## 12. What is still open

**zscout iteration 3 — not started.** The ranking rule the audit asks for is "separate a 7/7 that
breaks the browser from a 7/7 that works", and it needs the signal §11.3 now produces: a strategy that
answered every endpoint over h1 and lost one over h2 is not a 7/7, whatever the run's own table says.
The other project's run data already carries the h2 and `yt_dlp` observations
(`zapret-yt-lab-202611/docs/zscout-2026-11-11.md`), so the work is a ranking rule over data that
exists, not a new measurement.

**The audit's `harmful` numbers item (§4.4 item 2) — declined, with a reason.** It asks for
`answered = 0, total = probes.len()` to be written for `harmful` and suppressed in the display. That
puts a `0/9` in the database for a verdict whose whole content is "both controls answered and none of
the strategy's endpoints did", and it makes the display the second place the suppression rule lives.
`test_reason` (§11.4) answers the question the item was really asking, and `degree()` keeps one reader
(`ADR-0190`).

**`plan_test_route` still reuses an exit that is already up**, which the working document records as
known-and-not-fixed: a test started while an exit for that strategy runs measures through it rather
than through an instrument of its own.
