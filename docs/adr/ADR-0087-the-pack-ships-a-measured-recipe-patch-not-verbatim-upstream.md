# ADR-0087 — The pack ships a measured recipe patch, not verbatim upstream

> **SUPERSEDED by [`ADR-0089`](ADR-0089-the-pack-ships-verbatim-upstream-again-and-a-recipe-is-per-service.md).**
> The patch was measured, on the working container, to *cost* 2–3 endpoints on the 17 presets whose
> upstream profiles already worked, while delivering `3/9` (not the `9/9` claimed below) on the single
> preset it was derived from. The pack ships verbatim upstream again. This file is kept as the record
> of the reasoning and of the measurement that produced it — the measurement of `general ALT11` is
> still correct as a fact about `general ALT11`; what failed was generalising it to 18 other presets
> without measuring them.

**Status:** ~~Accepted~~ **Superseded by ADR-0089** (2026-10-07)
**Date:** 2026-10-06
**Supersedes:** nothing. **Amends:** `ADR-0081` decision 4 («vendored verbatim»), the
`fixtures/zapret2/README.md` promise «No flag was reordered, renamed or dropped», and the handbook's
§1.2 stance that the pack is upstream byte-for-byte after CRLF→LF.
**Introduced by:** the iteration-30 zapret2 measurement.
**Rules invoked:** §22.7 (the pack is rebuilt from committed inputs, never hand-edited),
§22.8 (a pack install touches only `Pack` rows), the iteration-29 A/B/C/D/E series.

---

## Context

The vendored z2 pack measured badly in the maintainer's own runs: no zapret2 strategy unlocked
YouTube, and four of them returned **0/9** in the tester — breaking even Google and Cloudflare, which
the network does not block. Iteration 29 isolated the cause on the exact export of `general ALT11`
(one container, nine endpoints, two runs per variant):

| Variant | Change from the exact export | Result |
|---|---|---:|
| A | none (control) | **0/9** |
| B | `+ --out-range=-d8` in p7 | 0/9 |
| C | p7: `multidisorder … seqovl=1` instead of `fake`+`multisplit` | 5/9 |
| D | C + `--out-range=-d8` | 5/9 |
| **E** | C applied to **p4 + p5 + p7** (every profile that reaches the target) | **9/9**, 4/4 groups clear |

What breaks the connection is a **direct `fake` whose only fooling is `tcp_ts=-600000`**: through
this exit's tunnel (own netns, sing-box, SOCKS — a *tunnel*, ADR-0041) the fake reaches the server
undistorted and the real handshake dies. The zapret2 manual says exactly that (§Fakes: «Direct fakes
always require some form of header distortion … otherwise, it will break the connection»), and
netzapret reaches the same conclusion from its own live measurements («под туннелем подделки
ломаются») while shipping the very recipe that measured 9/9:
`multidisorder:pos=1,host+2,sld+2,sld+5,sniext+1,sniext+2,endhost-2:seqovl=1` — a *hidden* fake
(`seqovl`, manual: «eliminates the need for fooling»).

Profile order decides which profile a connection hits: `nfqws2` takes the first match, so a wide
profile (no positive hostlist/ipset) answers for every unblocked site, and the YouTube-specific
profiles answer for the target before it. Leaving those profiles on the direct fake is what produced
both failure modes — 0/9 (wide profile kills the controls) and «no YouTube» (target profiles kill
the target).

The maintainer's decision, after the measurement was shown: «да, правим все на лету — реши, где
лучше: на этапе вендоринга или где».

## The decision

**1. The patch lives in the vendored fixtures — at the vendoring stage — not in the pack builder.**
`fixtures/zapret2/presets/flowseal/*.txt` is edited and the builder keeps building byte-for-byte
from what is committed (§22.7). A silent rewrite inside `xtask zapret-pack` would make the committed
input differ from the shipped artifact, break `zapret-pack-check`'s «same inputs, same bytes»
statement, and hide the deviation from the one file a reviewer diffs.

**2. The rule is structural, not a hand-edit per preset.** In every **TCP** profile that is
*exposed* —

* **wide**: no positive `--hostlist`/`--hostlist-domains`, and either no positive `--ipset` or only
  `ipset-all` (the services mega-list — it contains the Cloudflare ranges, so it answers for
  unblocked traffic too); or
* **target**: positively matching `youtube`/`googlevideo` hostlists;

— every `--lua-desync=` step of that profile is replaced by the single line

```text
--lua-desync=multidisorder:pos=1,host+2,sld+2,sld+5,sniext+1,sniext+2,endhost-2:seqovl=1
```

placed where the profile's last desync step was. Filters, hostlists, ipsets, `--payload`,
`--out-range`, `--blob`, the header — everything else stays upstream's, byte-for-byte. UDP/QUIC
profiles and profiles bound to specific service lists (the Discord & co. hostlists, measured
working) keep upstream's steps verbatim.

The rule patches **67 profiles** across the 19 presets; `fixtures/zapret2/README.md` records the
rule and the digests of the patched files.

**3. Profiles outside the rule are left alone deliberately.** The direct fake in a
service-bound profile is upstream's own and was not measured as breaking (Discord answered 3/3 with
it in variant E); widening the rule without a measurement would trade a known state for an unknown
one.

## Consequences

* The pack is no longer a byte-copy of upstream: it is *upstream + one measured recipe* on a
  structurally defined subset of profiles. This is stated in `fixtures/zapret2/README.md`, in
  `curated.toml`'s per-entry comments and here, instead of the old «verbatim» promise.
* Re-vendoring from a fresh clone must re-apply the rule; `zapret-pack-check` is what catches a
  missed application (the committed pack would not rebuild to the same bytes).
* The digests in `fixtures/zapret2/README.md` are of the patched files; the pinned revision itself
  is unchanged in `upstream/zapret2-youtube-discord.toml`.
* Variant E on the exact export measured **9/9 (4/4 groups clear)** — better than z1
  `general-alt11` (8/9). Per-preset results for all 19 patched presets on the working container are
  in `docs/iteration_reports/nekotui-rs-iteration-30-report.md`; that table is the evidence this ADR
  rests on, and a future re-vendor that changes the rule must re-run it.
* Upstream blobs/lists referenced only by replaced steps stay declared and shipped: `--blob=`
  declarations are header lines, untouched by the rule, and the engine must still open them.
