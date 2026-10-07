# nekotui-rs — iteration 30 report (a zapret1 strategy is named like its zapret2 twin; the pack ships verbatim upstream; zapret2 still loses to zapret1)

**Status: COMPLETE for all three items of the brief, plus a fourth item the maintainer raised mid-iteration
and a fifth the measurements found.**

Task 1 (names) is done end to end and verified in the catalog. Task 2 (the zapret2 suspicion) is answered,
but **not the way it was first answered**: the recipe patch the maintainer approved was applied, measured,
and then **reverted as a regression** after the maintainer reported it made things worse — the shipped pack
is verbatim upstream again (`ADR-0089`). On one container, in one session, with one tester, zapret1 scores
**9/9** where the best zapret2 preset scores **6/9**, and the patch made three of four measured presets
*worse*, not better. Task 3 (missing universal strategies) is a **recorded refusal** with three independent
reasons, each sufficient on its own.

**Base:** `46216aa` (iteration 29). **New ADRs:** `ADR-0086`, `ADR-0087` (superseded), `ADR-0088`,
`ADR-0089` (Accepted). **Schema version:** unchanged — this iteration writes no migration.
**New dependencies:** none.

**The one thing to read if you read nothing else:** the patch of `ADR-0087` looked right on the preset it
was derived from and was wrong on the other eighteen. It rewrote a **wide** profile — one whose only filter
is a negative `--ipset-exclude` — with a desync, which is a profile that then matches traffic nobody asked
it to touch, including unblocked Cloudflare and Google. That is the mechanism behind the maintainer's
«*большинство ломает cloudflare*». The `netzapret` reference never does this: its Universal V11 Lite has
**no wide TCP catch-all carrying a desync at all**, and gives Cloudflare `pass`.

**Three things this iteration found that were not in the brief, and each mattered more than the brief.**

1. **The exit layer identified an exit by its strategy *name*, and `ADR-0086` had just made that name
   ambiguous.** With a zapret2 exit on the AUX port, a `1:general ALT11 [flowseal]` probe did not start a
   zapret1 probe at all — it measured the *running zapret2 container's* argv and reported the zapret1 row.
   `exit_down` had the same rule and is the destructive half: tearing a probe down by name removed the
   user's own transport exit. The entire measurement this iteration rests on would have been a measurement
   of the wrong engine. Fixed as `ADR-0088` (identity is `(strategy, engine)`).
2. **`ZapretExitTarget::Port(u16)` could never be serialized.** `#[serde(tag = "kind")]` flattens only
   variants whose payload serializes as a map, so the newtype failed at *serialization* — meaning every
   `exit down --port` had always failed on the daemon path and worked only in-process, where nothing is
   serialized. `All` was the only target that ever worked. Found by writing the round-trip test the fix
   needed; fixed by making both payload variants struct variants.
3. **`plan_test_route` reuses a running exit by `(strategy, engine)` — and that pair is not unique across
   homes.** A probe exit started from one `NEKOTUI_HOME` is a container like any other, so a test run from
   a *different* home finds it, matches it, and measures **its** argv while recording the answer against
   the other catalog's row. Measured, not theorised: `nekotui-zapret-exit-2081`, label
   `nekotui.zapret.strategy="general ALT4 [flowseal]"`, `nekotui.zapret.engine="nfqws2"`, mounted from
   `target/ab-home`, silently served a `target/verify-home` sweep whose own `general ALT4 [flowseal]` row
   held a **different** IR. The verify-home number was the other home's strategy, to the endpoint.
   **Not fixed this iteration** — it changes the identity model `ADR-0088` has just defined, and that is
   the maintainer's call. §6 states the reproduction and the shape of the fix.

---

## 1. Why this slice

The maintainer's three items, verbatim in intent:

1. **Names.** «*писать `general [flowseal]`, а версию движка не писать в имени… Сейчас только для zapret2
   это реализовано, нужно ещё для zapret1 стратегий так.*»
2. **The zapret2 suspicion.** «*zapret2 хуже себя показывает, в частности только одна стратегия смогла
   разблокировать ютуб, в то время как zapret1 смогли 5… а некоторые по доступности тестера 0/9
   показывает (ломая даже доступные).*» Requirement: re-check the docs, the internet, the container and the
   strategies' contents; test different strategies on the working container; compare with zapret1.
3. **Missing strategies.** The netzapret «Universal» presets are available from the vendoring channels and
   absent from the project. Add them **only if they are not duplicates of the flowseal strategies but
   independent**, and then wire both the vendoring channel and the install channel.

Plus the standing constraints: follow
`docs/architecture/nekors-zapret2-implementation-foundation-handbook-v1.md`, do not break the working
macOS/Colima and Windows routing, and survive context compression via a working doc.

## 2. What was done

### 2.1 Task 1 — the zapret1 corpus is named like its zapret2 twin

`ADR-0085` did this for the pack only. `batconv` now reads the upstream name out of the fixture's
`:: File:` header (the real Flowseal checkout's file name *is* the upstream name; the fixtures rename it to
`general-alt11.bat`, which is why the header and not the file name is the source), falls back to the file
name, and builds `<upstream name> [flowseal]`. The engine stays out of the name — the `1`/`2` badge says it.

**The two engines produce the same string, and that is deliberate.** Upstream's grouping parentheses
(`general (ALT11).bat`) are normalised away — `batconv::display_name` treats `(` and `)` as whitespace —
so `import` produces `general ALT11 [flowseal]` and `pack install` produces `general ALT11 [flowseal]`.
Measured: the catalog holds **41 strategies — 22 nfqws + 19 nfqws2** — and `general ALT11 [flowseal]`
appears **twice**, once per engine, in the one `zapret` group. What keeps them apart is `(group, engine)`
(next paragraph) and the engine-qualified selector, **not** the name. An earlier draft of this report
claimed the parentheses were kept so that the two names would differ; that was never true of
`display_name`, and it is corrected here and in the working doc (§3.2).

**A name is identity within `(group, engine)`, not within the group** — the maintainer's own rule.
`zapret_insert` scopes its lookup by `engine_family`, so `import` and `pack install` cannot overwrite each
other's rows. A legacy slug still resolves and is renamed in place, keeping the row's id and bindings;
`test_outcome` resets, as in `ADR-0085`. An engine-qualified selector (`nfqws2:general ALT11 [flowseal]`,
also `2:` / `z2:`) picks one of the two rows, and an ambiguous bare name is refused with both candidates
named. On the maintainer's question of a content hash: **not introduced** — the row already has an `id`,
and a hash would add a second identity beside the one that works.

### 2.2 Task 2, the fix — tried as a measured recipe, **withdrawn**; the pack ships verbatim upstream again

**What was tried.** `ADR-0087`. In every **exposed TCP profile** — wide (no positive hostlist, and no ipset
or only `ipset-all`) or target (positively matching `youtube`/`googlevideo`) — every `--lua-desync=` step was
replaced by the single line

```text
--lua-desync=multidisorder:pos=1,host+2,sld+2,sld+5,sniext+1,sniext+2,endhost-2:seqovl=1
```

placed where the profile's last step was. Filters, hostlists, ipsets, `--payload`, `--out-range`, `--blob`
and the header stayed upstream's, byte for byte. **67 profiles across the 19 presets.** Per the maintainer's
«*реши, где лучше*», the patch lived in the committed fixtures and **not** in the pack builder, so
`zapret-pack-check` still meant «same inputs, same bytes» and a reviewer diffed one file.
`fixtures/zapret2/README.md` recorded the rule and the digests in place of the old «No flag was reordered,
renamed or dropped» promise.

**Why it was withdrawn.** §2.6. The short version: the maintainer reported the pack had become *worse*, the
one-variable A/B below reproduced that, and the patch turned out to be a regression on three of the four
presets it was measured on. `ADR-0087` is marked **superseded**; `ADR-0089` records the withdrawal and the
rule that replaces it; the fixtures, the golden IR, `curated.toml`, the README and the built pack are back
at `HEAD`, byte for byte.

**What ships now.** `packaging/zapret-pack/pack-v1.jsonl.deflate`, **110 275 bytes**, 19 strategies, 59
assets, 0 excluded — the same size the pack had *before* this iteration, and the size `zapret-pack-check`
confirms is reproducible from a clean checkout. `git diff HEAD -- packaging/zapret-pack fixtures/zapret2` is
empty.

### 2.3 Task 2, the measurement — the suspicion is confirmed (measured against the **patched** pack)

> **Read this with §2.6.** The sweep below was taken while the `ADR-0087` patch was in the pack, so its
> `zapret2` column is the **patched** corpus, not the one that ships. It is kept because it is the evidence
> the maintainer's complaint arrived on top of, and because its zapret1 column is the control that did not
> move. The numbers for the **shipped** corpus are in §2.6.

Method: the product's own tester (`nekotui zapret test <selector> --refresh`), one strategy per run, one
exit at a time, 9 MVP endpoints, on the working Colima container. 19 zapret2 presets and 3 zapret1
references. Scripts `/Users/user/i30-sweep/sweep.sh` and `/Users/user/i30-ab/confirm.sh`.

| | zapret1 (3 strategies) | zapret2 (19 presets) |
|---|---|---|
| best | **9/9** (`general ALT9`, `general SIMPLE FAKE`), 8/9 (`general ALT11`) | **6/9** |
| worst | 8/9 | **3/9** (eleven of nineteen) |
| YouTube | **4/4, 4/4, 3/4** | never above **2/4** |
| Cloudflare (not blocked) | 1/1 in all three | cut in **16 of 19** |

Four findings worth carrying forward:

* **YouTube never exceeds 2/4 under any zapret2 preset, and always the same two endpoints answer** —
  `i.ytimg.com` and `redirector.googlevideo.com` — while the two interface hosts (`www.youtube.com`,
  `youtu.be`) stay cut. zapret1 opens all four. The recipe takes the CDN and not the interface.
* **Cloudflare is cut in 16 of 19 zapret2 runs although it is not blocked.** zapret1 holds it, and so does
  the no-engine baseline measured in iteration 29. The wide ipset profiles break a working site — exactly
  the «*ломая даже доступные*» symptom.
* **What the patch did fix: the `0/9` catastrophe is gone.** The maintainer's screenshot (`tests.png`)
  shows ten `[flowseal]` rows at `0/9`; the sweep has none, worst is `3/9`. **This is the one real effect of
  the patch, and withdrawing it brings the `0/9` rows back** — see §2.6, which is why the withdrawal is a
  trade the maintainer chose knowingly rather than a clean win.
* **The gap is not noise.** An alternating A/B (`z2 → z1 → z2 → z1`, one session) reproduces it exactly:
  zapret2 `3/9`, `3/9`; zapret1 `9/9`, `9/9`.

### 2.6 The regression — the `ADR-0087` patch is withdrawn

**The maintainer's report, verbatim:** «*после наших мнений с конфигами в итерации 30 — стало стабильно
хуже — почти все или 3 или 6 открывают, большинство ломает cloudflare, ни один zapret2 не разблокировал
ютуб (до итерации 30 хотя бы одна разблокирована)*». Two screenshots: `tests1.png` before, `tests2.png`
after.

Three independent lines of evidence were taken. **All three agree, and the patch is the cause.**

**(a) A natural control inside the catalogs.** The pre-patch and post-patch catalogs were probed with the
**same tester**, which this iteration did not touch. The `nfqws1` rows are the control: their
configuration did not change at all between the two states, and all ten re-tested rows scored identically
within ±1 in the 2–3/9 band. **The network did not move.** Only `nfqws2` moved, and it moved down: from a
spread of 6–9/9 to a ceiling of 6/9, YouTube from clear-in-2-rows to clear-in-0, Cloudflare from 6 rows to 3.

**(b) A one-variable A/B, three arms, two rounds, alternating.** The three arms are the *same preset* in
the *same catalog*, differing only in `ir_json`; the order alternates `V → T → P` and the whole set runs
twice; `nfqws1 general ALT9 [flowseal]` brackets every round as a reference and scored **9/9 at every one
of the eight checkpoints**, so the machine and the network were healthy throughout.

| preset | VERBATIM (ships) | TARGET-ONLY (p4+p5) | PATCHED (`ADR-0087`) |
|---|---:|---:|---:|
| `general ALT4` | **9/9** | 7/9 | 6/9 |
| `general FAKE TLS AUTO ALT2` | **7/9** | 7/9 | 6/9 |
| `general ALT` | **9/9** | 7/9 | 6/9 |
| `general ALT11` | 0/9 | 2/9 | **3/9** |

Every cell reproduced in both rounds. **Upstream wins three of four, decisively** (9/9 against 6/9 is not a
one-endpoint wobble). The patch wins only on `general ALT11` — the single preset it was derived from — and
delivers **3/9, not the `9/9` `ADR-0087` claims**; the ADR's headline number does not reproduce from the
shipped pack. **Narrowing the rule does not rescue it:** the `TARGET-ONLY` arm, which patches only the two
positively-scoped YouTube profiles, recovers one point on `ALT11` and loses two on `ALT4` and `ALT`.

**(c) The mechanism, and the reference that avoids it.** The patch did not only touch the two
positively-scoped YouTube profiles. It also rewrote the **wide** profile — the one whose only filter is a
negative `--ipset-exclude`, with no positive `--hostlist` or `--ipset`. Under `nfqws2` a profile matches
when any of its filters matches, and it takes the **first matching profile**; a profile with *only* a
negative filter therefore matches everything nothing earlier claimed — including unblocked Google and
Cloudflare. Adding a desync there is what cuts a site that was never blocked, and it is the exact signature
in every `PATCHED` row above: `cloudflare-web` cut, `google-web` still 200.

`/Users/user/Dev/netzapret` — the reference both our patch and the netzapret project drew the recipe from —
**never does this.** Its `presets/Universal V11 Lite.txt` has 70 sections, a recipe per service, and **no
wide TCP catch-all carrying a desync at all**; Cloudflare TCP is `pass`. The recipe
`multidisorder:pos=1,host+2,sld+2,sld+5,sniext+1,sniext+2,endhost-2:seqovl=1` is used there **24 times, every
one of them inside a positively-scoped section**. We took the line and dropped the scoping — that is the
whole regression, and it is why `ADR-0089` decision 2 states the rule as *a recipe is a property of a
service, not of a rule*.

**What was done about it.** `git checkout HEAD` on `fixtures/zapret2/presets/`, `fixtures/zapret2/ir/`,
`fixtures/zapret2/README.md`, `packaging/zapret-pack/curated.toml` and the built pack; `just
zapret-pack-build` → **110 275 bytes**, 19 strategies, 59 assets, 0 excluded; `just zapret-pack-check` →
*ir is up to date (19 files)* and *pack-v1.jsonl.deflate is up to date (… 110275 bytes)*. A 3 896-line
safety copy of the withdrawn diff is at `/tmp/i30-adr0087-patch.diff`. `ADR-0087` is marked superseded;
`ADR-0089` records the withdrawal, the per-service rule, and the two conditions a future patch must meet.

**The cost, stated rather than hidden.** Withdrawing the patch restores the maintainer's own pre-iteration-30
behaviour — the state in which «*хотя бы одна* [zapret2] *разблокирована*» YouTube — and it also restores
the `0/9` rows of `tests1.png`, `general ALT11` among them. Those rows are not a defect of the withdrawal:
`general ALT11`'s **upstream** preset scores 0/9, in this container, before and after. The honest fix for
them is per-service and per-preset, which is what `ADR-0089` says, not a blanket rewrite of every exposed
profile.

### 2.7 Task 1's real question — is the strategy *applied* correctly?

The maintainer drew a line this iteration and it is the right one: «*мы не меняем стратегии (может
багованные), а проверяем что верно применяется*». §2.3 answers a different question (is the strategy
any good); this section answers that one, and it is the section that should have existed before
`ADR-0087` was written.

**Method.** For each of the 19 presets, `nekotui zapret export "2:<name> [flowseal]"` writes the exact
command line the container executes. Both that `argv.txt` and the upstream preset are split into
profiles on `--new` and compared as **multisets of tokens**, normalising only the asset path prefix
(`@lua/x` ↔ `@/opt/zapret2/lua/x`, `lists/x` ↔ `x`) — a container detail, not a strategy detail. The
check is committed as `scripts/verify-z2-apply.py` so it can be re-run in one command.

**Result: 165 of 165 profiles match. Zero substantive differences.**

Exactly one difference remains, uniform across all 19 presets, and it is asserted rather than waved
through:

| Difference | Preset | Our argv | Why it is not a defect |
|---|---|---|---|
| `--lua-init` | 6 modules | 2 modules | All 249 `--lua-desync` calls resolve to the two we load |
| `--wf-tcp-out` / `--wf-udp-out` / `--wf-raw-part` | present | absent | Windows-only (`#ifdef __CYGWIN__`); our `rule.nft` *is* the Linux equivalent |

*The `--lua-init` allowance, checked against source rather than assumed.* All 19 presets declare the
same six modules. The 249 `--lua-desync=` calls in the corpus use exactly seven functions — `fake`
(157), `multisplit` (47), `fakedsplit` (13), `hostfakesplit` (10), `syndata` (9), `multidisorder` (7),
`multidisorder_legacy` (6) — and **every one of them is defined in `zapret-antidpi.lua`**, which we
load (checked by `grep` over `/Users/user/Dev/zapret2/lua/`, i.e. bol-van's own tree). `zapret-auto.lua`
serves `--hostlist-auto`, which appears in **none** of the 19 presets. And `custom_funcs.lua`,
`custom_diag.lua`, `zapret-multishake.lua` **do not exist in bol-van/zapret2 at all** — they are
Flowseal-fork modules from the Windows build, so their absence is a difference between two
distributions of one engine, not a loss.

*The `--wf-*` allowance, likewise.* Every `--wf-*` option in upstream's `nfqws.c` is declared inside
`#ifdef __CYGWIN__`; passing one to a Linux `nfqws2` would be a fatal parse error. The capture they
express is reproduced exactly by our `rule.nft`:

| | TCP | UDP |
|---|---|---|
| preset `--wf-tcp-out` / `--wf-udp-out` | `80,443,2053,2083,2087,2096,8443` | `443,19294-19344,50000-50100` |
| our `rule.nft` | `{ 80, 443, 2053, 2083, 2087, 2096, 8443 }` | `{ 443, 19294-19344, 50000-50100 }` |

A residual gap exists and it is **not ours**: profile filters also name TCP `1080` (35 profiles) and
the range `444-65535` (1 profile), neither of which is in upstream's own `--wf-tcp-out` either. The
presets carry that gap; we reproduce it. The `--wf-raw-part` extras (discord media, STUN, WireGuard)
widen the Windows capture by content and have no Linux counterpart — and could not change which
profiles fire anyway, because **no profile in the corpus is unfiltered** (0 of 165 lack a `--filter-*`),
so an extra captured packet would still be rejected by the destination-port filter.

**The `--hostlist-exclude` ordering question, closed.** The previous window found that `general ALT6`
profile 8 has our compiler emitting `--hostlist-exclude` before `--ipset` where upstream writes
`--ipset` first, and left it open. It is **not significant**, and the source says why: `--ipset` /
`--ipset-exclude` fill `dp->ips_collection` / `dp->ips_collection_exclude`, `--hostlist` /
`--hostlist-exclude` fill `dp->hl_collection` / `dp->hl_collection_exclude` — four independent
collections. The traversal order is fixed in code, not by argv: `dp_match()` in `desync.c` calls
`IpsetCheck()` then `HostlistCheck()`, and each walks its own exclude collection before its include
collection. Reordering the flags cannot change behaviour. **No strategy was modified** — `git diff HEAD
-- fixtures/zapret2 packaging/zapret-pack` is empty and the pack is 110 275 bytes.

### 2.8 Task 4 — WhatsApp, Notion and the other services

The maintainer added a fourth check: «*запрет2 может разблокировать иным ресурсам — ватсап, ноушен и
т.п. — проверь применяется ли верно у нас это*». The 19 presets reference **18** list files. All 18 are
present in the fixtures *and* in the exported bundle (`assets/`, 69 files), compared byte-for-byte.

* **WhatsApp** — `whatsapp.txt` (72 bytes, 6 domains: `whatsapp.com`, `whatsapp.net`, `whatsapp.co`,
  `wl.co`, `wa.me`, `whatsappbrand.com`), referenced by **18 of 19** presets.
* **Notion** — no `notion.txt`, but `notion.so` is line 100 of `other.txt` (2 578 bytes), which is also
  wired into **18 of 19** presets.
* Other covered services in this revision: discord, youtube, facebook, instagram, twitter, soundcloud,
  roblox, itch.io, rutor, rutracker, plus `list-general.txt` (Cloudflare domains, `dis.gd`, …).

The mechanism closes: the profile that wires these lists filters on `--filter-tcp=80,443` and
`--filter-udp=443`, both of which are in the capture rule above — so WhatsApp and Notion over 443 do
reach the desync. **Applied correctly, and unchanged**: no strategy was touched.

### 2.9 Task 2 — tachyon reference docs, copied with provenance

`docs/reference/tachyon/` holds 8 files copied verbatim from tachyon's `docs/knowledge-base/` (`04`,
`10`, `11`, `14`, `15`, `16`, `17` and upstream's `INDEX.md`), with `LICENSES/tachyon.txt` (GPL-2.0)
and `upstream/tachyon.toml` pinning the repository, commit `6f9de48b…`, the licence file's SHA-256 and
each copied file's SHA-256. The directory's README states plainly that the material is **indirectly
related** to this project — the two share the problem (DPI evasion via `nfqws`/`nfqws2`), not code or
design — that nothing in the workspace reads it, and that our own documents win any disagreement.
Upstream is GPL-2.0 against this workspace's MIT, so the copy is held to inert documentation and the
licence text travels with it. `THIRD_PARTY_NOTICES` records the same. Fifteen of upstream's 23
knowledge-base files were deliberately not copied (they describe an OpenWrt daemon).

### 2.4 Task 3 — the universal presets are refused, with reasons

Three independent reasons, each sufficient. Full evidence in §7 of the working doc.

1. **G2 refuses V6…V11 and the Default family.** They call `hostfakesplit_multi` (`zapret-multishake.lua`),
   `tls_multisplit_sni`/`tls_aggressive` (`custom_funcs.lua`) and `diag_once` (`custom_diag.lua`) — private
   modules of `07-zapret2-youtube-discord/lua` that are **not in the pinned upstream** the Lua index is
   built from. Universal V5 does pass G2.
2. **G4 refuses all of them.** `--wf-tcp-out=80,443-65535` is 65 094 ports against `MAX_WINDOW_PORTS =
   10 000`; V5's UDP window is `443-65535` too. V11 Lite narrows UDP to 1 054 ports (passing) but keeps the
   TCP window.
3. **They are not independent, and this is the decisive one.** Their YouTube sections are the *same
   recipe*, byte for byte, that `ADR-0087` already ships in our `p4`/`p5`. For the maintainer's stated goal
   they are a duplicate, not a new capability — and a duplicate of the very recipe §2.3 measures at 2/4 on
   YouTube. Everything else they carry is either a `--lua-desync=pass` no-op under their global wide
   window, or a technique the zapret1 corpus already has (`send`+`syndata`, `hostfakesplit`).

**So the vendoring and install channels are not wired.** Wiring a channel means promising strategies the
gates must refuse. The return condition is external and recorded: the private Lua modules land in upstream
under MIT, **and** someone measures their YouTube path to be *different* rather than the one already in the
pack.

### 2.5 A measurement that corrected a load-bearing claim

The maintainer asked to «*замерить, поднять лимит*». Measured directly (`/Users/user/i30-g4/g4.sh`): one
zapret1 exit, one container, probe seven endpoints, then rewrite the capture rule **inside the container**
from the corpus window to `tcp dport { 80, 443-65535 }` — the window the netzapret presets declare — and
probe again. **Nothing changed: all seven endpoints answered identically.**

The reason is worth writing down: the capture rule hands **every** outgoing packet to the engine, but the
*desync* is applied by a **profile**, and `--filter-tcp`/`--filter-udp` is a destination-port filter. A
reply to a client's ephemeral source port reaches `nfqws2` and comes back unchanged because no profile
names that port. **The exposure is a property of the pair (window, profile filters), not of the window
alone** — which is why G4 is stated on the window: the window is the half a gate can read. For our corpus
a wide window costs CPU (not measured) and breaks nothing; for the netzapret presets it is real, because
their profiles *do* declare `80,443-65535`. `capture.rs`'s comment is corrected to say this.

## 3. Files

**Code**

| File | Change |
|---|---|
| `crates/neko-import/src/zapret/batconv.rs` | `FLOWSEAL_SOURCE`, `upstream_file_name()` (reads `:: File:`), `display_name()`, `legacy_name()`; `project()` takes the derived name |
| `crates/neko-store/src/actor.rs` | `zapret_insert` gains `aliases`; the lookup is scoped by `engine_family`; `UPDATE` writes `name`; a legacy slug renames in place |
| `crates/neko-control/src/zapret.rs` | `duplicated_names()` keyed on `(name, engine)`, `engine_selector()`, `ambiguous_name()`; `ZapretExitTarget::{Port,Strategy}` as struct variants; the free function `exit_matches()`; `PlannedTestRoute::started`; teardown by port |
| `crates/neko-runtime/src/zapret/exit.rs` | `LABEL_ENGINE` is now **written** (`nekotui.zapret.engine`); `ExitRecord::engine`; `parse_records` reads it back |
| `crates/neko-runtime/src/zapret/carrier.rs` | `LIST_FORMAT` carries the engine label; `ExitRun::engine`; `labels()` writes it |
| `crates/neko-domain/src/zapret.rs` | `EngineFamily::from_display_name()` — the inverse of `display_name()` |
| `crates/neko-tui/src/{state,table,app}.rs`, `crates/neko-tui/src/modal/mod.rs` | the per-row exit helpers take `(name, engine)` |
| `crates/neko-api/src/wire.rs` | `an_exit_down_target_round_trips_in_every_shape` — **this is what caught the serialization defect** |
| `crates/neko-runtime/src/zapret/capture.rs` | the ephemeral-exposure comment corrected by the §2.5 measurement |
| `fixtures/zapret2/presets/flowseal/*.txt` | the ADR-0087 patch (67 profiles across 19 presets) **applied, then reverted to `HEAD`** — the working tree is byte-identical to `HEAD` again |
| `fixtures/zapret2/ir/*.json`, `fixtures/zapret2/README.md`, `packaging/zapret-pack/curated.toml`, `packaging/zapret-pack/pack-v1.jsonl.deflate` | patched and regenerated, then **reverted to `HEAD`**; the pack is back to **110 275 bytes** |

**Documents:** `docs/adr/ADR-0086-…`, `ADR-0087-…` (superseded), `ADR-0088-…`, `ADR-0089-…` (new);
`docs/working/nekotui-rs-iteration-30-working.md` (reconnaissance, closed decisions, the measurement
tables, the task-3 refusal, the §3.2 naming correction, §10 the apply-correctness checks); `CHANGELOG.md`
(a new `Unreleased — iteration 30` section, including the struck-through `ADR-0087` entry and the
`REVERTED` entry); `docs/zapret-dev-runbook.md`.

**New in the apply-correctness pass (§2.7–§2.9)**

| File | Change |
|---|---|
| `scripts/verify-z2-apply.py` | **new** — exports all 19 presets and diffs each profile against its upstream preset as a token multiset; exits 1 on any substantive difference. One command re-answers «верно ли применяется» after any parser/compiler/pack change |
| `docs/reference/tachyon/*.md` (8 files) + `README.md` | **new** — the DPI/desync reference material, copied verbatim, with the "indirectly related" statement |
| `upstream/tachyon.toml` | **new** — revision, licence, licence SHA-256 and a per-file digest table; read by nothing |
| `LICENSES/tachyon.txt` | **new** — the GPL-2.0 text upstream ships, beside the other third-party notices |
| `THIRD_PARTY_NOTICES` | a Tachyon section stating that the copy is documentation only, is not a dependency, and is not shipped |

## 4. Architectural decisions

* **`ADR-0086` — a zapret1 strategy is named like its zapret2 twin, and a name is identity within an
  engine.** Five decisions: the display-name rule, uniqueness within `(group, engine)`, the legacy slug
  alias, the engine-qualified selector, and that a pack `UPDATE` writes both `name` and `search_key`.
* **`ADR-0087` — the pack ships a measured recipe patch, not verbatim upstream.** Amends `ADR-0081`
  decision 4 and the README promise; carries the A/B/C/D/E table the rule rests on.
  **Superseded later in this same iteration by `ADR-0089`** — kept as the record of what was tried and of
  the measurement that failed to reproduce.
* **`ADR-0088` — an exit is identified by its strategy and its engine.** Six decisions: the label, the
  target enum shape, the free-function rule, the no-label-never-matches rule, teardown by port, and the
  TUI helpers. Also repairs the `Port(u16)` serialization defect.
* **`ADR-0089` — the pack ships verbatim upstream again, and a recipe is a property of a service, not of a
  rule.** Four decisions: withdraw `ADR-0087` and ship verbatim (110 275 bytes); a recipe is chosen **per
  service**; a future patch must be justified per preset and must not touch a profile whose only filter is
  negative; the `multidisorder…seqovl=1` recipe stays available for **positively-scoped** profiles.

## 5. Checks

Run from a clean tree with `PATH="/opt/homebrew/bin:$PATH"`.

| Check | Command | Result |
|---|---|---|
| formatting | `cargo fmt --all -- --check` | clean (re-run after the last edit) |
| compile | `cargo check --workspace --all-targets --all-features --locked` | clean, **warning-free** |
| tests | `cargo test --workspace --locked --no-fail-fast` | **896 passed, 2 failed, 1 ignored** — the 2 are the known `neko-platform::identity` pair |
| pack | `just zapret-pack-check` | `ir is up to date (19 files)`; `pack-v1.jsonl.deflate is up to date (19 strategies, 59 assets, 0 excluded, 110275 bytes)` — **the pre-iteration-30 size**, after the revert |
| static verifier | `python3 scripts/verify-static.py` | **173 passed, 1 failed** — the known «repository has no generated build caches» |
| apply-correctness | `python3 scripts/verify-z2-apply.py` | **19/19 exported, 165 profiles identical, 0 substantive differences**, exit 0 (§2.7) |

Behavioural checks, on the working container: `zapret import` → 22 strategies named
`general ALT11 [flowseal]`; `zapret pack install` → 19 strategies carrying **the same** names — the two
engines collide on purpose and are told apart by `(group, engine)`; `zapret list` → `catalog 41 strategies
in 1 group` and `22 nfqws + 19 nfqws2`; SQLite by family → `nfqws1|22`, `nfqws2|19`, with
`general ALT11 [flowseal]` present once in each; a second `import` renames legacy rows in place rather than
doubling the catalog; a bare ambiguous name is refused and both candidates are named.

## 6. Limitations

* **The test baselines are environment-dependent.** `neko-platform::identity` (2 tests) and
  `warp::engine` (4, only with `--features warp`) fail because this sandbox refuses `/bin/ps`. They are
  not code defects and they are not fixed by this iteration.
* **`verify-static.py`'s one failure is the known «no generated build caches»** check.
* **The apply-correctness check is textual, not behavioural.** `scripts/verify-z2-apply.py` proves our
  `argv.txt` is token-identical to the upstream preset; it cannot prove that the resulting engine
  behaviour matches upstream on Windows, because the two capture in different ways (§2.7). What it rules
  out is the class of defect that was actually suspected — a parser or compiler dropping, reordering or
  rewriting something — and it rules that class out completely: 0 differences in 165 profiles.
* **One residual coverage gap is upstream's, and is reproduced rather than fixed.** Profile filters name
  TCP `1080` (35 profiles) and `444-65535` (1 profile); neither is in upstream's own `--wf-tcp-out`
  either, so our capture rule is faithful and the gap travels with the presets. If it ever matters, it is
  a per-service decision under `ADR-0089` decision 2 — not a compiler fix.
* **The zapret2-vs-zapret1 gap is measured, not explained.** Why `multidisorder` takes the YouTube CDN
  hosts and not the interface hosts is the open question, and it needs packet-level work, not another
  sweep. **The plan for it is the first item of §7.**
* **Iteration 29's isolated stand measured 9/9 on this same recipe**; the product path measures 2/4 on
  YouTube. The discrepancy is not explained. The most likely difference — and the first thing to test —
  is that the product creates the container fresh for every run (a cold `--ipcache`), while the stand held
  one container.
* **The pack's future is genuinely open.** Neither the patch nor its withdrawal made zapret2 competitive
  with zapret1, and deleting the pack is a legitimate outcome under the handbook's own removal criteria.
  What the withdrawal *did* establish is that the pack is now the honest baseline: any future change can be
  measured against it without wondering what else moved.
* **The wide-window CPU cost is not measured.** §2.5 measured correctness only.
* Handbook §3.2 names CPU as the trigger for revisiting the wide window, but the real obstacle for the
  netzapret presets is the ephemeral exposure, which has no chosen fix (`zapret-open-work.md` §5.2).
  **That table row should be corrected**, or the next executor will look for the wrong thing.
* **NOT FIXED: `plan_test_route` can reuse an exit that belongs to a different `NEKOTUI_HOME`.** The reuse
  predicate is `(strategy, engine)` and neither half is unique across homes, so a probe exit left running by
  one catalog is a candidate for another catalog's test. It is not a theory: it happened during this
  iteration's own verification and it produced a wrong number. Reproduction, in full:

  1. A sweep from `NEKOTUI_HOME=target/ab-home` leaves a probe container behind —
     `nekotui-zapret-exit-2081`, started `2026-10-06T21:53:06Z`, labels
     `nekotui.zapret.role=probe`, `nekotui.zapret.strategy="general ALT4 [flowseal]"`,
     `nekotui.zapret.engine="nfqws2"`, mounted from `target/ab-home/data/zapret-ctr/exits/2081`.
  2. That home's row `general ALT4 [flowseal]` carries the **`ADR-0087`-patched** `ir_json`.
  3. A sweep from `NEKOTUI_HOME=target/verify-home` then tests `2:general ALT4 [flowseal]`. Its **own**
     row holds the **verbatim** `ir_json` — verified equal to
     `fixtures/zapret2/ir/flowseal-z2-general-alt4.json`.
  4. `plan_test_route` finds the running container in step 1, matches on `(strategy, engine)`, returns
     `ProbeRoute::socks(2081)` with `started: None`, and the measurement is taken **through the patched
     container**. verify-home reported `6/9` — the patched number, to the endpoint — for a row whose IR is
     verbatim. Forcing a fresh container (`docker rm -f` before every run) removes it.

  **The shape of the fix, for whoever takes it:** the exit's identity needs the home in it. The container
  already carries `LABEL_STRATEGY`, `LABEL_ENGINE`, `LABEL_PORT`, `LABEL_QUEUE`, `LABEL_LAN` and
  `LABEL_ROLE`; a `LABEL_HOME` (the canonical exit root, or a digest of it) written by `ExitRun::labels()`,
  added to `LIST_FORMAT` before `.Status`, read by `parse_records` into `ExitRecord::home`, and required in
  `plan_test_route`'s `find` — and, for consistency, in `exit_matches()` — closes it. **Not done here**: it
  changes the identity model `ADR-0088` has just defined, and that is a decision for the maintainer, not a
  side effect of a regression fix. It needs its own ADR and a round-trip test.
* **Consequence for this iteration's numbers, stated plainly.** The `verify-home` end-to-end check of the
  revert was contaminated in exactly one cell (`general ALT4`, whose leftover twin existed) and clean in the
  other three. The three-arm table of §2.6 was taken from the *other* home, where the arms have distinct
  names, so it is unaffected; the guarded re-run with `docker rm -f` before every single run reproduces it.
  **Anyone repeating this must scrub `nekotui-zapret-exit-*` containers first** — that is now written into
  the runbook.

## 7. Next iteration

0. **Put the home into the exit's identity** (`LABEL_HOME`, §6). First, because it is a *correctness* item
   and because every measurement below is taken through this path: while it stands, a test can silently
   answer with another home's strategy, and the answer looks like a number rather than like an error. It
   needs its own ADR and a round-trip test, and it touches `exit_matches()` as well as `plan_test_route`.
1. **Answer the `www.youtube.com` question.** One container, one zapret2 preset, and a packet-level look
   at why the interface hosts stay cut while the CDN hosts answer. Test the cold-`ipcache` hypothesis
   first: run the same strategy twice in the same container and compare.
2. **Decide the pack's fate** on that answer: fix the recipe, or delete the pack and say so. If it is fixed,
   `ADR-0089` decision 3 fixes the shape of that work: **per service, per preset, never a rule over all
   exposed profiles**, and never a desync on a profile whose only filter is negative.
3. **Correct handbook §3.2's wide-window trigger** from CPU to the ephemeral exposure, and link
   `zapret-open-work.md` §5.2 from it.
4. **Consider a per-endpoint column in the UI's test table.** `6/9` hides the fact that the failing three
   are always the same three; the per-endpoint rows the tester already prints are the informative view.
5. **Consider a stale-probe sweep.** A `zapret test` whose process is killed leaves its probe container
   behind, and nothing ever collects it — that leak is what produced the container in §6 step 1. `exit
   status` shows it, but a `role=probe` container whose owner is gone has no owner at all; whether
   `zapret test` should collect such probes (only for *its own* strategy, only in *its own* home) is an open
   question, and it interacts with the fix in item 0.
