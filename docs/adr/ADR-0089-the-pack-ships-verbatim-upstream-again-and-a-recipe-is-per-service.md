# ADR-0089 — The pack ships verbatim upstream again; a recipe is chosen per service, not by rule

**Status:** Accepted
**Date:** 2026-10-07
**Supersedes:** `ADR-0087` (the measured recipe patch). **Restores:** `ADR-0081` decision 4
(«vendored verbatim»), the `fixtures/zapret2/README.md` promise, and handbook §1.2's stance that the
pack is upstream byte-for-byte after CRLF→LF.
**Introduced by:** the iteration-30 regression report and its re-measurement.
**Rules invoked:** §22.7 (the pack is rebuilt from committed inputs, never hand-edited),
§22.8 (a pack install touches only `Pack` rows).

---

## Context

`ADR-0087` replaced every `--lua-desync` step of every *exposed* TCP profile with one fixed line:

```text
--lua-desync=multidisorder:pos=1,host+2,sld+2,sld+5,sniext+1,sniext+2,endhost-2:seqovl=1
```

It did so on the strength of a single measurement — the exact export of `general ALT11`, where the
control scored `0/9` and the patched variant scored `9/9`. The rule then patched **67 profiles across
all 19 presets**, including 17 presets whose upstream profiles were already working.

The maintainer reported the result as a regression: «стало стабильно хуже — почти все или 3 или 6
открывают, большинство ломает cloudflare, ни один zapret2 не разблокировал ютуб».

### What the re-measurement showed

Two independent lines of evidence, both in this iteration.

**(a) A natural control in the shipped catalogs.** The packaged catalog taken before the patch (17 of
19 `nfqws2` rows verbatim, 2 patched) and the one taken after (19 of 19 patched) were both tested with
the **same tester** — `crates/neko-runtime/src/zapret/tester.rs` is untouched by this iteration's diff.
The `nfqws1` rows are the control: their configuration did not change, and all ten that were re-tested
scored **identically** (within ±1 in the 2–3/9 band):

| z1 strategy | before | after |
|---|---:|---:|
| `general ALT9` | 9/9 | 9/9 |
| `general EXP` | 9/9 | 9/9 |
| `general SIMPLE FAKE` | 9/9 | 9/9 |
| `general SIMPLE FAKE ALT2` | 7/9 | 7/9 |
| `general SIMPLE FAKE ALT` | 5/9 | 5/9 |
| `general FAKE TLS AUTO ALT` | 2/9 | 3/9 |
| `general FAKE TLS AUTO ALT2` | 3/9 | 2/9 |
| `general FAKE TLS AUTO ALT3` | 2/9 | 2/9 |
| `general FAKE TLS AUTO` | 0/9 | 0/9 |
| `general` | 2/9 | 2/9 |

So the network is the same before and after; the change is specific to `nfqws2`. The `nfqws2` rows
moved from a spread of 6–9/9 to a ceiling of 6/9, YouTube went from clear in two rows to clear in
none, and Cloudflare went from clear in six rows to three.

**(b) A one-variable A/B on the working container.** Three arms were built in one catalog and swept
alternately (`A→B→A→B`), two rounds, one exit at a time, with `nfqws1 general ALT9 [flowseal]` as the
reference at four points (9/9 every time — no drift). The arms differ **only** in the `ir_json` of the
same preset; `pack install` was not involved and no other variable moved.

| preset | VERBATIM (upstream) | TARGET-ONLY (p4+p5 patched) | PATCHED (ADR-0087) |
|---|---:|---:|---:|
| `general ALT4` | **8–9/9** | 7/9 | 6/9 |
| `general FAKE TLS AUTO ALT2` | **7–9/9** | 7/9 | 6/9 |
| `general ALT` | **8–9/9** | 7/9 | 6/9 |
| `general ALT11` | 0/9 | 2/9 | **3/9** |
| reference `nfqws1 general ALT9` | 9/9 | 9/9 | 9/9 |

Both rounds reproduced every cell, and the whole run was repeated with `docker rm -f` on every
`nekotui-zapret-exit-*` before **each individual probe** — so no probe could have been a reused
container — and the pattern held. Reading it:

* **Upstream wins on three of four presets, and decisively** (8–9/9 against 6/9).
* The patch wins only on `general ALT11` — the one preset it was derived from — and delivers **3/9**,
  not the `9/9` ADR-0087 claims. The ADR's headline number does not reproduce from the shipped pack.
* **Narrowing the rule does not rescue it.** The `TARGET-ONLY` arm applies the rule only to the
  positively-scoped `googlevideo.com`/`youtube.txt` profiles and leaves the wide catch-all verbatim; it
  recovers one point on `ALT11` and loses one on `ALT4` and `ALT`. The loss is in the *replacement*, not
  in its scope.
* **The `VERBATIM` column is the only one that wobbles, and all of its wobble is one endpoint.** Every
  deviation from a clean `9/9` in that column is `youtube-video-redirect` — the 404 endpoint, which also
  flaps under `nfqws1`. The two arms that lose endpoints lose `youtube-web`, `youtube-short` **and**
  `cloudflare-web`, in every single run, without exception. The three arms are not a noisy spread; they
  are three distinct signatures.
* **The patch does not achieve the goal it was introduced for.** Under `PATCHED`, YouTube is clear in
  **none** of the four presets. Under `VERBATIM`, `general ALT4` and `general ALT` clear **all four**
  YouTube endpoints and `FAKE TLS AUTO ALT2` clears three of four — which is exactly the pre-iteration-30
  behaviour the maintainer reported losing («до итерации 30 хотя бы одна разблокирована»).

### Why the wide profile was the mechanism

`nfqws2` takes the **first matching profile**, and a profile with only a negative filter
(`--ipset-exclude=…`, no positive `--hostlist`/`--ipset`) matches everything that nothing earlier
claimed — including Google and Cloudflare, which the network does not block. ADR-0087 patched that
profile too. The reference implementations do not: `netzapret`'s Universal V11 (`presets/`, revision
`5ce5d49`) has **70 sections and no wide TCP catch-all with a desync at all** — every desync section is
positively scoped, and the services that need nothing get `--lua-desync=pass`, Cloudflare among them
(`Cloudflare TCP`). Applying a desync to traffic that is not blocked is what "ломает cloudflare".

## The decision

**1. `ADR-0087` is withdrawn and the pack ships verbatim upstream again.** The presets, the golden IRs
and the pack are restored to their pre-patch bytes; `zapret-pack-check` passes at 19 strategies, 59
assets, 110275 bytes. The previous state measured 6–9/9 on 17 of 19 presets and is the state to return
to before anything else is attempted.

**2. A desync recipe is a property of a *service*, not of a rule.** The reference corpus is explicit:
`netzapret` assigns a *different* recipe per section — `multidisorder` for facebook/instagram/twitter/
googlevideo/youtube, `hostfakesplit`/`hostfakesplit_multi` for Discord and Amazon,
`fake:blob=tls_google:ip_autottl=-1,3-20:…` for Google/ChatGPT/Twitch, and `pass` for GitHub, Apple,
Riot/Valorant, cloudfront and Cloudflare. `tachyon`'s `dpi-presets.json` is the same shape: 19 `zapret2`
entries, each one recipe for one service or one protocol class. A rule that rewrites every profile
identically cannot express that, and this measurement is what it costs.

**3. A future patch must be justified per preset, not per recipe.** The evidence ADR-0087 rested on was
one preset. `general ALT11`'s upstream really is broken (0/9) and really is improved by that recipe
(3/9) — but that is a fact about `ALT11`, and generalising it to 18 other presets without measuring
them is what produced the regression. Any replacement must show, for the preset it changes, that the
preset improved and the controls survived.

**4. The recipe stays available for positively-scoped profiles.** Nothing here says the
`multidisorder:pos=1,host+2,sld+2,sld+5,sniext+1,sniext+2,endhost-2:seqovl=1` string is wrong — it is
`netzapret`'s own, used 24 times in one preset, and the `TARGET-ONLY` arm shows it is not harmful when
confined to `googlevideo.com`/`youtube.txt`. It is wrong as a *replacement for every profile*.

## Consequences

* The pack is a byte-copy of upstream again; `fixtures/zapret2/README.md` and `curated.toml` say so, and
  the "no flag was reordered, renamed or dropped" promise holds.
* The `nfqws2` tier is back to the state the maintainer originally reported, and that state is **mixed,
  not simply bad**: `general ALT4` and `general ALT` clear all four YouTube endpoints, `FAKE TLS AUTO
  ALT2` clears three, and `general ALT11` scores `0/9` — measured against the shipped pack, end to end,
  after the revert. Reverting fixes the regression the patch introduced; it does not make the tier
  competitive with `nfqws1` (`general ALT9` is 9/9 every time). The honest position is that *this
  corpus* (`flowseal general*` ports, `BuiltinVersion 2.11`) is what upstream ships and includes presets
  that are broken upstream, and that the remedy for the `0/9` rows is a **different, per-service
  corpus** — chosen and measured per preset — not a rewrite of this one.
* What the references contribute is therefore **structure, not files**: `netzapret`'s repo carries its
  presets but none of the 119 `lists/`/`bin/`/`windivert.filter` assets they reference, nor the five
  private Lua modules its header loads — all of those come from a ZapretGUI installation, which
  iteration 26 already measured as unextractable (handbook §1.4). `tachyon`'s
  `files/usr/share/tachyon/dpi-presets.json` is the one self-contained, vendorable artefact found; its
  `zapret2` entries use only functions already in `packaging/zapret-pack/lua-index.txt`.
* The three-arm harness used here — verbatim / narrowed / patched as three rows in one catalog,
  alternated, with an `nfqws1` reference at both ends — is the form a re-vendor measurement should take.
