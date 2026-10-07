# ADR-0093 — A service is whole, partly or absent; and the zapret2 flakiness is the address, not the engine

**Status:** Accepted
**Date:** 2026-10-07
**Introduced by:** iteration 33. The user reported that the zapret2 strategy tests "то открывает ютуб то
нет, хотя zapret1 стабильнее", and that YouTube works in the browser on runs where the test says it does
not.
**Rules invoked:** §22 п.26 (an unconfirmed thing is marked explicitly), §6.1 (the verdict vocabulary is
a contract), §25 (no optimistic reporting — unchanged here), ADR-0089 (the pack ships verbatim upstream;
a recipe is a property of the service).

---

## Context

`MVP_TARGETS` (tester.rs) is nine endpoints in four groups: Discord (3), YouTube (4), Google (1),
Cloudflare (1). A strategy's `test` cell shows the degree (`x/y` endpoints answered) and a badge naming
the groups that answered **in full** — `clear_groups`, and the rule was "every endpoint of the group".

Two complaints were open against that design:

1. **The badge flaps.** The user measured the same zapret2 strategy scoring `9/9` and `8/9` on
   different runs, with the loss always in the YouTube group.
2. **The badge disagrees with the browser.** On runs where the badge lost `Y`, YouTube worked in the
   browser.

The user's own hypothesis was that `youtube-video-redirect` (`https://redirector.googlevideo.com`) is
the problem, and their proposed fix was to mark a partly-answered service differently — "вместо Y писать
y".

## The finding

Measured on 2026-10-07, with two container exits held open side by side — `2:general ALT [flowseal]` on
`127.0.0.1:2081` and `1:general ALT12 [flowseal]` on `127.0.0.1:2082` — and with the direct path
(TUN off, DPI active) as the control.

**1. The direct path is a clean baseline.** All nine endpoints were probed with no proxy: every Discord
and every YouTube host failed (`000`), `www.google.com` and `www.cloudflare.com` answered `200`. The
target set is therefore split exactly as intended — two controls that must always answer, and seven
endpoints that only answer through a working strategy.

**2. `redirector.googlevideo.com` is a lottery, and it is the only target that is one.** Eight
resolutions of each name from inside the exit:

| name | answers per resolution | distinct answers over 8 resolutions |
|---|---|---|
| `redirector.googlevideo.com` | **1** | **6** (108.177.14.198, 173.194.73.198, 64.233.161/162/163.198, 74.125.131.198) |
| `i.ytimg.com` | 11–15 | 11–15 |
| `youtu.be` | 4 | 5 prefix variants |
| `www.google.com` | 8 | 1 set |
| `www.cloudflare.com` | 2 | 1 set |

It CNAMEs to `wide-youtube.l.google.com` and returns **one** address, drawn at random from a pool of at
least six. Every other target returns several addresses, and a client walks them in turn — which is why
only this one flaps.

**3. One address in that pool is dead, and it is dead for everybody.** Three of the pool's addresses,
probed with a literal IP so that no name resolution is involved:

| address | direct from the host | through the z1 exit | through the z2 exit |
|---|---|---|---|
| `74.125.205.198` | `301` in 0.14 s | `301` ×3 | `301` ×3 |
| `64.233.163.198` | **timeout** ×2 | **timeout** ×3 | **timeout** ×3 |
| `108.177.14.198` | `301` in 0.13 s | `301` ×3 | `301` ×3 |

**4. Therefore there is no zapret1/zapret2 difference here.** The same three literal addresses produce
the same three results through both exits, at the same instant. The interleaved measurement that
*looked* like a difference — `redirector.googlevideo.com` scoring `z1 = 20/20`, `z2 = 15/20` — is
explained by the exits having **separate resolver caches**: each container rolls its own dice, so
interleaving the probes does not interleave the addresses. `yt3.ggpht.com`, a target with a stable
address set, scored `12/12` through both engines in the same run.

**5. Neither a longer budget nor a retry rescues it.** With the budget raised from 5 s to 20 s the
endpoint still hung for the full 20 s; when it answers it answers in 0.12–0.22 s, so the failures are
hard hangs rather than slow responses. And because the route is `socks5h` — resolution happens *inside*
the exit — `ATTEMPTS_PER_TARGET = 2` re-resolves through the same cache and gets the same dead address.

**6. The badge made a two-state claim about a three-state measurement.** `clear_groups` requires **all
four** YouTube endpoints, so one endpoint's lottery decided whether the group was named at all. A row
where YouTube was three-quarters served and a row where YouTube was entirely cut rendered identically.

## Decision

**A service is reported in one of three states, and the tester keeps the endpoint that exposes the
difference.**

1. **`ZapretTestDegree` gains `partial_groups`** — the groups that answered at least one endpoint but
   not all of them, in target order, disjoint from `clear_groups` by construction. Both lists are built
   in one pass over the probes, so the disjointness is structural rather than a property two
   independent filters happen to have.
2. **The badge renders whole services in uppercase and partial ones in lowercase** — `8/9 D+G+C y`
   reads "Discord, Google and Cloudflare are whole; YouTube is not". A service that answered nothing
   appears in neither case, and that absence is the signal.
3. **`redirector.googlevideo.com` stays in `MVP_TARGETS`.** It is upstream's own target
   (`Flowseal/zapret-discord-youtube`, `utils/targets.txt`), it is covered by the strategy's YouTube
   hostlist (`wide-youtube.l.google.com` is in `youtube.txt`), and it is blocked on the direct path and
   served through a working exit — so it is a real measurement. Removing it would trade a legible
   partial result for a silent one, and would delete the only probe of the video plane.
4. **Nothing in the zapret2 pack changes.** ADR-0089 stands: the pack ships verbatim upstream, and there
   is no engine defect to patch. What was read as "zapret2 is less stable" is a property of one name's
   address pool.
5. **`PROBE_TIMEOUT` stays at 5 s.** The reference tester's value (`Flowseal`, `$dpiTimeoutSeconds = 5`)
   is a deliberate calibration, and the measurement above says a larger budget buys nothing: healthy
   endpoints answer in 0.10–1.03 s, and the failures are hard hangs that 20 s does not clear.
6. **The retry stays a second wave.** `probe_all` issues every first attempt before any retry, so a
   retry is a second sample of a *burst* rather than a repeat of the first sample's conditions. It is
   explicitly **not** claimed to rescue the dead-address case — the resolver cache defeats that — and
   the code says so.

## Why "some" is data and not a rendering rule

The alternative was to keep one list and derive the lowercase case in the view. Rejected: the view does
not hold the probe results, so it would have to re-derive per-group counts from `answered` and `total`,
which do not carry them — the derivation is impossible, not merely duplicated. Keeping the distinction
in `ZapretTestDegree` is what lets the TUI, the CLI report and any future consumer read the same two
lists, and it is the same reasoning that put `clear_groups` in the runtime rather than in the view in the
first place.

## Alternatives considered

**Drop `redirector.googlevideo.com` and replace it with a stable host.** Rejected, and this was the
closest call. Candidates were measured through both exits at 12 tries each: `yt3.ggpht.com` `12/12` on
both, `i.ytimg.com` `12/12` on both, `m.youtube.com` `12/12`/`11/12`, `music.youtube.com`
`12/12`/`10/12`, `s.ytimg.com` `1/8`. A swap would have worked. It was rejected because it treats the
*symptom*: the badge would stop flapping and the measurement would stop reporting a real property of the
path, and the next rotating-anycast target added to the set would reintroduce exactly this. The
three-state badge fixes the reporting for every target, including the ones nobody has measured yet.

**Change `clear_groups` to a quorum (e.g. three of four).** Rejected: a group with a genuinely blocked
endpoint would be reported as working, which is the optimistic reading §25 forbids. "Some answered" is
the honest statement, and it is what the lowercase badge says.

**Make the probe resolve and pin an address, retrying the others.** Rejected: the route is `socks5h`
precisely so that resolution happens inside the exit, where the resolver and the rule are (ADR-0044).
Moving resolution to the host would make the probe measure the host's DNS and not the exit's path — the
defect `ProbeRoute` was introduced to fix.

**Give the retry a longer budget than the first attempt.** Rejected on the measurement: 20 s did not
clear the hang. A longer retry would only make a blocked strategy's sweep four times slower.

**Raise `ATTEMPTS_PER_TARGET`.** Rejected: the resolver cache pins the address across attempts seconds
apart, so a third attempt is the same coin. The cost is a full `PROBE_TIMEOUT` on every endpoint of every
blocked strategy, which is the common case.

## Consequences

- **A partly-answered service is now visible.** `8/9 D+G+C y` and `8/9 D+G+C` are different cells, and
  the second means YouTube answered nothing. Before this ADR they were the same cell.
- **The badge still moves between `Y` and `y` on zapret2 rows**, because the underlying observation
  genuinely moves — one address in `redirector.googlevideo.com`'s pool is unreachable from this network.
  That is now a legible downgrade rather than a disappearing badge, and it is a statement about the
  path, not about the engine.
- **A schema step.** `0013` adds `test_partial_groups` to `zapret_strategies`, `NOT NULL DEFAULT ''`.
  Rows written before it read as "no partial group", which is the only honest reading — the code that
  wrote them could not produce one.
- **`clear_groups_to_db`/`clear_groups_from_db` are renamed `group_list_to_db`/`group_list_from_db`**,
  because one encoding now serves two columns and the old name named one of them.
- **The measured facts are now the record.** A future maintainer who sees `y` on a zapret2 row and
  reaches for the pack should find this ADR first: the difference is the address, and both engines
  behave identically on a literal IP.
