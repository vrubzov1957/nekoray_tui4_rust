# ADR-0095 — `harmful`: a strategy that takes the controls down with it, and the reference that makes the claim measurable

**Status:** Accepted
**Date:** 2026-10-07
**Introduced by:** iteration 34. The user reported that "по некоторым доступность 0 (см бд), особенно для
zapret2 — это не значит что стратегии плохие, но нужно тебе проверить врено ли активируем, произвести
замеры через контейнеры с такими конфигами, понять в чем л дело, что именно как и почему блокируется и
починить". The production catalogue had 43 rows at `0/9` (35 `nfqws1`, 8 `nfqws2`) and nothing in the
verdict vocabulary could say what they were.
**Rules invoked:** §6.1 (the verdict vocabulary is a contract), §25 (no optimistic reporting), §22 п.26 (an
unconfirmed thing is marked explicitly), ADR-0092 (a run that reached no endpoint is not a verdict),
ADR-0089 (a recipe is a property of the service), ADR-0050 (a verdict is a verdict about a client).

---

## Context

The 0-availability class had two candidate explanations and no way to choose between them: the strategies
were bad (they unblock nothing), or the activation was wrong (we put the wrong command line in front of the
traffic). The user asked for measurements, not a guess.

### What was measured

One port, one image, one machine, one instant, four strategies, the same nine probes. The direct path is
the baseline, taken with the sandbox's `HTTP_PROXY`/`HTTPS_PROXY` explicitly ignored — the same precaution
`build_client`'s `no_proxy()` makes for the tester itself.

| run | D1 | D2 | D3 | Y1 | Y2 | Y3 | Y4 | G | C |
|---|---|---|---|---|---|---|---|---|---|
| **no exit at all** (the machine's own path) | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | **200 @ 0.25 s** | **200 @ 1.33 s** |
| `1:general ALT12 [flowseal]` (nfqws) | 200 | 404 | 403 | 200 | 303 | 404 | 404 | 200 | 200 |
| `2:general ALT4 [flowseal]` (nfqws2) | 200 | 404 | 403 | 200 | 303 | 404 | **6.00 s** | 200 | 200 |
| `2:general ALT11 [flowseal]` (nfqws2) | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | **6.00 s** | **6.00 s** |
| `2:general ALT7 [flowseal]` (nfqws2) | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | 6.00 s | **6.00 s** | **6.00 s** |

The machine is censored: Discord and YouTube time out on the direct path and Google and Cloudflare answer
in a quarter of a second. So the two control endpoints are exactly what `MVP_TARGETS` says they are, and
`ALT12` proves the exit machinery works end to end — 9 of 9 through a container.

### The activation is correct

Checked on `2:general ALT11 [flowseal]` while it was running:

* `rule.nft` installed, `hook postrouting priority srcnat - 1`, `tcp dport { 80, 443, 2053, 2083, 2087,
  2096, 8443 } queue flags bypass to 200` — the rendered rule matches the strategy's declared window;
* the engine is alive and bound: `binding this socket to queue '200'` in its own log, and
  `/proc/net/netfilter/nfnetlink_queue` reads `200  <pid>  0 2 65531 …  1` (peer portid present,
  `NFQA_CFG_F_FAIL_OPEN` set);
* `verify-z2-apply.py` reports 21/21 exported, 203 profiles token-identical, 0 substantive differences —
  the argv is upstream's, verbatim (ADR-0089).

Deleting the capture rule from the container's netns does **not** restore the controls, which rules out
"the queue is holding packets" as the mechanism and leaves the strategy itself.

### The mechanism

`ALT11` and `ALT7` end their TCP profile list with a profile whose **only** filter is negative:

```
--name=p7
--filter-tcp=80,443
--ipset-exclude=ipset-exclude.txt          <- 11 private subnets, and nothing else
--lua-desync=fake:blob=tls_max:repeats=8:tcp_ts=-600000
--lua-desync=multisplit:pos=2:seqovl=664:seqovl_pattern=tls_max:repeats=8:tcp_ts=-600000
```

`ALT4`, which reaches 8 of 9, has the same slot but with a **positive** filter beside it
(`--hostlist-exclude=netrogat.txt` plus its own hostlist). This is the same finding ADR-0089 recorded
from the other side — *a profile whose only filter is negative matches everything unclaimed, including
unblocked Google and Cloudflare* — and the recipe applied to that catch-all is `tcp_ts=-600000`, which this
project had already measured as fatal to unblocked traffic. So the strategy claims Google's and
Cloudflare's TLS connections and kills them.

**This is the strategy's own design, faithfully applied.** There is no compiler defect to fix, and
patching the preset is what ADR-0087 tried and ADR-0089 measured and rejected. What was broken is the
*vocabulary*: `0/9` was the only thing the product could say about it.

## Decision

**1. `TestOutcome::Harmful`: nothing answered, and the control endpoints answered on the machine's own path
in the same run.**

`overall_outcome` gains the arm between the `Unreachable`/`Error` split and the cut test:

```
every endpoint answered                      -> Reachable
some answered                                -> Unreachable
none answered, controls answered directly    -> Harmful
none answered, at least one cut              -> Unreachable
none answered, nothing cut                   -> Error
```

The distinction is the difference between a reader's two next moves, and it is not about the number:
`unreachable` means "try another strategy", `harmful` means "this strategy is the reason nothing works".
Folding the two together — which is what the vocabulary did before this ADR — showed `0/9` for both, and
`0/9` reads as "unblocks nothing".

**2. The claim is a comparison, so the tester measures the second half of it.**

`ZapretTestReport` gains `baseline: Vec<TargetProbe>`: the control endpoints, probed on
`ProbeRoute::Host`, in the same run. `overall_outcome` takes it as a second parameter, and
`controls_answered_directly` requires **every** control in it to have answered.

An inference from the shape of the failure was available and was rejected: "none answered and at least one
was cut" is derivable from the run alone and would have labelled all 43 stored `0/9` rows `harmful`. That
is a claim about 43 strategies nobody measured. Requiring the reference makes `harmful` a statement about
two measurements taken moments apart, and it degrades correctly: a machine whose own path cannot reach the
controls never produces `harmful` at all, which is the right answer for a network where Google and
Cloudflare are blocked directly.

**3. The reference is measured only when it could change the verdict.**

Three conditions, each of which keeps it from being two extra probes on every strategy of a sweep of
nearly two hundred:

* the strategy's probes answered **nothing** — otherwise the verdict is already decided from them;
* the strategy's probes did **not** run on `ProbeRoute::Host` — otherwise the reference *is* the
  measurement, and probing the same endpoints again through the same path would compare a thing with
  itself;
* the configuration **has** controls.

It is probed once per control with **no retry**. `ATTEMPTS_PER_TARGET` exists because a strategy's desync
makes a handshake a coin flip; nothing is in the path here, so a control that did not answer on the first
attempt is a fact about the machine.

**4. `Harmful` carries an empty degree, so the row shows the verdict.**

`degree()` returns an empty degree for it, joining `Error` and `Unusable`. `Harmful`'s probes *did* run, so
`0/9` is arithmetically true — but the TUI prints the degree in preference to the verdict whenever the
degree is non-empty, so a `harmful` row with a `0/9` degree would render as `0/9` and say nothing. The
number is also the wrong one: `0/9` is the cell a merely-ineffective strategy gets. This is the same trade
ADR-0092 made for `Error`, applied to the one other verdict whose number says something other than what
happened.

**5. The vocabulary widening is a schema step: migration `0014`.**

`test_outcome`'s `CHECK` was `IN ('unknown','testing','reachable','unreachable','error')` and no later
migration touched it. `unusable` had been added to the domain enum and to the store's encoder in iteration
34 and **the write path would have failed**: verified against the shipped catalogue, `UPDATE … SET
test_outcome='unusable'` returns `CHECK constraint failed` (rc 19), and so does `'harmful'`. SQLite cannot
redefine a `CHECK`, so `0014` rebuilds the table — with `PRAGMA foreign_keys` off around the batch, because
`zapret_engine_state.active_strategy_id` references it with `ON DELETE SET NULL` and an enforced
`DROP TABLE` would clear the user's active strategy.

## Rejected alternatives

* **Derive `harmful` from the cut count alone.** See decision 2. It is cheaper by two probes and it is a
  guess, and the guess is specifically that this machine's path to Google and Cloudflare works — which is
  a property of the *network* the tester is measuring, not of the tester.
* **Call the controls' direct answer a constant.** `MVP_TARGETS`' doc already says the control group is
  part of the design, so "the controls answer without a strategy" could have been assumed. Rejected: it is
  an assumption about the user's network, and the whole class under investigation is a network where
  assumptions about reachability were the problem.
* **Reuse `Error` for this.** ADR-0092 considered a variant for "did not measure" and rejected it; this is
  not that. `Error` means the run reached nothing, which is a statement about the machine. `Harmful` means
  the run reached the network and the strategy took it down, which is a statement about the strategy.
* **Patch the preset's catch-all filter.** ADR-0087 shipped a measured recipe patch and ADR-0089 measured
  it and went back to verbatim upstream: patching lost in 3 of 4 arms. A recipe is a property of the
  service, and this one is upstream's.
* **Suppress the strategy from the catalogue.** Hiding a strategy because it behaves badly on one network
  is the silent-degradation shape this subsystem exists to remove, and the same preset is the right answer
  on a different network.
* **A third colour for `harmful` in the TUI.** The word carries the distinction; a colour that encoded it
  would be a second encoding of the verdict in the view, which is what `clear_groups` was moved out of the
  view to avoid. It reads in the same `RED` band as `unreachable` and `error` and *not* in the muted band
  `unusable` uses.

## Consequences

* **The 43 stored `0/9` rows are not relabelled.** `harmful` needs a reference, and no stored row has one;
  the next sweep writes it. Until then those rows keep reading `0/9`, which is what they were measured as.
* **A `0/9` run that cannot make the claim still reads `0/9`.** That is the case for a machine whose own
  path cannot reach the controls, and it is unchanged from ADR-0092.
* **`harmful` is a measurement, and the CLI prints both halves of it.** `nekotui zapret test` prints the
  nine strategy lines, then a `baseline` header and the control lines beneath it, so the claim can be
  checked rather than taken on faith. The sweep's summary counts it apart from `partial`:
  `9 ok · 4 partial · 1 harmful · 0 unusable · 0 error`.
* **The exit image still needs a rebuild for ADR-0094's reader fix**; this ADR needs no rebuild. The two
  are independent.
* **A schema step was needed for a value this ADR's sibling already wrote.** The write path for `unusable`
  was dead code from the moment it was written, and only the fact that the sweep stopped before reaching
  one kept it from failing in the field. That is the second time a `test_outcome` value has been added
  without widening the `CHECK`; the guard test in `migrations::tests` compares the rebuilt table's
  `PRAGMA table_info` against a freshly migrated one, and the new test asserts both new values are
  *rejected* before the migration and *accepted* after it.
