# ADR-0199 — a preset that cannot work on the pinned engine is corrected, and the correction is measured

**Status:** Accepted (iteration 70).
**Date:** 2026-11-11
**Related:** `ADR-0194` (the presets stay text and their structure is checked), `ADR-0081` (the vendored
pack's source), `ADR-0095` (what `harmful` means), `ADR-0195` (a verdict carries its comparison),
`docs/zapret-z1-to-z2-adaptation.md` §6, `scripts/zapret-z2-port-lint.py` P5/P6,
`fixtures/zapret2/README.md`, `packaging/zapret-pack/curated.toml`.

---

## Context

Iteration 70 shipped the corrected corpus and then measured it. Nineteen `nfqws2` rows and 171
`nfqws1` rows went through the tester, and **six of the nineteen came back `harmful`** — no probe
answered through the strategy while both control endpoints answered on the machine's own path
(`ADR-0095`). Every `nfqws1` row that failed did so as `unreachable` (some endpoints answered, some
did not); not one of them was `harmful`. The maintainer's report was exactly that asymmetry: «запрет1
версии нормальные а запрет2 багованые».

`harmful` is not a weak verdict that a second run might improve. It means the exit breaks traffic that
works without it, so the row is worse than useless — a user who picks it loses connectivity. Six of
nineteen is a third of the tier.

Two hypotheses were live: our compiler renders the preset wrong, or the preset itself cannot work. The
first was already excluded for these rows — 21 of 21 exported bundles resolve every `--blob`,
hostlist, `--lua-init`, function name and queue number, and the containers start cleanly (`we have N
user defined desync profile(s)`, hostlists and ipsets loaded, queue bound). What was left was the
preset text, and the only way to judge it was to read the engine it targets.

## What the engine says

The pinned `nfqws2` dispatches a `--lua-desync` step to a Lua function that either sends its own bytes
or returns and lets the engine send the original packet. The sending helper is
`rawsend_payload_segmented(desync, payload, seq, options)` → `rawsend_dissect_segmented`, and its first
line is `options = options or desync_opts(desync)`: **a step that passes no explicit options inherits
the whole fooling set of its own arguments** (`lua/zapret-lib.lua:1233`). `rawsend_opts` reads
`repeats` from the same place (`:394`).

That makes the corpus's own two idioms different in kind, and the engine says so in comments:

* `fakedsplit` builds `opts_orig` with only `tcp_ts_up` and passes it for the real parts — its comment
  is «do not apply fooling to original parts except tcp_ts_up» (`lua/zapret-antidpi.lua:826`).
* `hostfakesplit` heads its body with «FOOLING AND REPEATS APPLIED ONLY TO FAKES» (`:699`).
* `multisplit` (`:483`) and `multidisorder` transmit `desync.dis.payload` — the **real** bytes — and
  call the helper with no options at all.

So `fake`-family steps are where `tcp_ts`, `tcp_ack`, `tcp_seq` and `repeats` belong, and a
`multisplit`/`multidisorder` step carrying them applies them to the real payload.

## What the measurement says

Each of the six rows was brought up as a container exit on a loopback port, probed with
`curl --socks5-hostname`, and then bisected by editing the bind-mounted `argv.txt` and restarting the
container. The bisect is the point: the engine reading predicts a *class* of defect, and only the probe
says which argument in which preset is the one that breaks the flow.

**Cause 1 — a header field forged on the real payload.** `general ALT11` and
`general FAKE TLS AUTO ALT3` carried `repeats=8:tcp_ts=-600000` on six `multisplit` steps;
`general FAKE TLS AUTO v2` carried `tcp_ack=-66000:tcp_ts_up:repeats=11` on six `multidisorder` steps.
Removing **only** the header-forging argument turned all three into `google 200`. Removing
`repeats=8` was *not* necessary: `general ALT11` with `repeats=8` kept and `tcp_ts` removed answered
`200` three times, and `general FAKE TLS AUTO ALT2` — untouched — carries `repeats=8` on six
`multisplit` steps and measures `reachable 9/9`. Duplicating a real segment at the same sequence number
is wasteful; it is not what stalled the flow.

**Cause 2 — a fake parked inside the stream.** `general ALT8`, `general FAKE TLS AUTO ALT` and
`general SIMPLE FAKE ALT` carried `tcp_seq=2` on their `fake` steps. A TCP receiver keeps whichever
segment arrives first, so a fake shifted by two bytes overlaps the real payload by all but two and
**is** the payload: the peer reads a TLS record whose length field is off by two and resets. Changing
`tcp_seq=2` → `tcp_seq=1000` turned both presets probed that way into `google 200` (three for three,
plus a `cloudflare 200`).

Cause 2 arrives with its own natural experiment, which is why the threshold is a measurement rather
than a guess. The corpus uses exactly two values across five presets:

| Presets | `tcp_seq` | Measured |
|---|---|---|
| `general ALT8`, `general FAKE TLS AUTO ALT`, `general SIMPLE FAKE ALT` | `2` | `harmful 0/9` |
| `general ALT4`, `general FAKE TLS AUTO ALT2` | `1000` | `reachable 9/9` |

No preset with `2` works and no preset with `1000` fails. `tcp_ts` is the other way to make the peer
drop a fake (`general SIMPLE FAKE ALT2` uses it), which is why the rule refuses a *small* `tcp_seq`
rather than demanding `tcp_seq`.

## Decision

**1. The six presets are corrected, and the correction is the smallest one the measurement names.**

One argument per step: `:tcp_ts=-600000` off six `multisplit` steps in two presets, `:tcp_ack=-66000`
off six `multidisorder` steps in one, `tcp_seq=2` → `tcp_seq=1000` on the `fake`/`fakedsplit` steps of
three. `repeats` and `tcp_ts_up` stay where upstream put them, because the measurement says they are not
the defect and a correction wider than its evidence is a rewrite in disguise.

**2. A correction requires a before/after pair, not a reading of the engine.**

The engine tells us which shapes *can* break; it does not say which of two arguments in one step is the
one that did. Each correction above is backed by a probe of the same preset with and without it, taken
through a real exit against the same endpoints the tester uses. A preset whose defect cannot be
isolated that way is not corrected — see 5.

**3. The rules are enforced by the lint, not by this document.**

`scripts/zapret-z2-port-lint.py` gains **P5** (a step that sends the real payload must not forge
`tcp_ts`/`tcp_ack`/`tcp_seq`/`tcp_md5`) and **P6** (a `fake`'s `tcp_seq` shift must be at least 1000).
Both name the measurement they encode, and both were proven non-vacuous by a mutation probe: reverting
the corrections on a copy of the corpus yields 29 findings across five presets — 16 P5, 13 P6 — and the
summary line moves from `22 of 22` to `17 of 22`.

**4. The deviation is recorded where the "verbatim" claim lives.**

The pack id moves (`2026.11.2` → `2026.11.3`), `curated.toml` gains a correction table with the reason
per preset, `fixtures/zapret2/README.md` gains the six new digests, and the pack README states the two
causes. A `git diff` against a fresh checkout of `7d5aec1` shows these six files and nothing else.

**5. The boundary: a preset is corrected only when one argument explains it.**

If a preset's failure cannot be attributed to a single argument, it is recorded as unusable with the
measurement that showed it, rather than repaired by rewriting its steps. A corpus this project silently
improves is a fork of the community's work; a corpus it documents is a port.

## Consequences

* Six of nineteen `nfqws2` rows stop being worse than useless, and the z1/z2 asymmetry the maintainer
  reported is explained: the z1 corpus never forged a header on a real segment, and its `fake` steps
  used `badseq`-scale shifts rather than two bytes.
* The pack is no longer byte-identical to `7d5aec1`. That cost was already paid by `ADR-0194`; this
  decision widens it from one file to six and makes the table the record.
* P6 encodes a number (`1000`) that is empirical. It will need re-measuring if a payload larger than
  the client's first flight ever becomes the norm — the rule refuses *small* shifts, which is the
  durable half, and its docstring says so.
* `general ALT4` and `general FAKE TLS AUTO ALT2` are now the corpus's own reference for the working
  shape, and they were already shipped uncorrected. The corrections make the six match them.
* The remaining `unreachable` rows are a different problem: some endpoints answer and some do not, so
  the strategy works and its hostlist coverage does not. No correction here touches them, and
  `ADR-0198` records why near-duplicates among them are documented rather than filtered.
