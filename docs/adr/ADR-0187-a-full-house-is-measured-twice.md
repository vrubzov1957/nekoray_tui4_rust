# ADR-0187 — a full house is measured twice, and only the letter changes

**Status:** Accepted (iteration 69).
**Date:** 2026-11-11
**Related:** `ADR-0051` (the probe's client and why it is not pinned to a TLS version), `ADR-0092` (a run
that reached no endpoint is not a verdict), `ADR-0095` (a run cannot decide "harmful" by itself),
`tester-extensions-2026-11-11.md` §4, `docs/working/nekotui-rs-iteration-69-working.md`.

---

## Context

The tester asked nine endpoints one question, over HTTP/1.1, and reported `n/9`. The lab measured what
that question misses: **`general ALT4 [flowseal]` reads `9/9` over HTTP/1.1 and `8/9` over HTTP/2**,
failing exactly `redirector.googlevideo.com` (`000` after 3.00 s, against `404` in 0.16 s over h1),
while `ALT13` and `ALT9` are `9/9` on both. A real video download through `yt_dlp` agreed: ALT13 and
ALT9 pull 512 KiB of stream (`206`, `ftyp` container), ALT4 z2 cannot resolve the video at all — the
player API breaks with `SSL: UNEXPECTED_EOF`.

A browser speaks h2 to those hosts. So a `9/9` that only holds over h1 is a strategy that works for
the probe and not for the user, and it is the same shape of blindness as reading a score off the wrong
engine: the number is true about a question nobody asked.

The constraint from the maintainer was explicit and is the hard part: **do not change the mechanism.**
`n/9`, the grey/blue/green scale and the uppercase/lowercase letters stay. Anything added must be a
signal of *demotion*, not a new scale.

## Decision

**1. One extra pass: the same nine endpoints, asked again with ALPN `h2`.**

`Negotiation { Http1, Http2 }` is a **required** parameter of `ZapretProbe::probe`. Required rather
than defaulted, because an implementation that silently ignored it would make the second pass a copy
of the first, and a filter that silently does nothing is worse than no filter.

**2. The pass runs only on a full house, and only off the host route.**

Three conditions, each with its own reason:

* **Full house over h1.** A strategy that answered eight of nine already carries a lower-case letter;
  asking it nine more questions doubles the cost of the ~125 broken rows in a sweep to learn nothing.
  The lab's own cheap compromise, taken.
* **The same route, moments later.** That is what makes a failure attributable: the same host answered
  over h1 in this run, so an h2 failure is about the version, not about the endpoint having gone away.
* **Never `ProbeRoute::Host`.** No strategy is in the path there, so a second pass would be measuring
  the machine twice; the disagreement would be a fact about the network attached to a strategy's badge.

**3. The report keeps the two passes apart: `ZapretTestReport::http2`.**

Empty means "not measured", which is the normal case. A separate list rather than a marker on
`probes`, because the two answer different questions and the number a user reads must stay the h1 one
— comparable with every previous run and with the database.

**4. The demotion lands in `partial_groups`, and that is the whole display change.**

A group that answered every endpoint over h1 and lost one over h2 moves from `clear_groups` to
`partial_groups` — the bucket that already exists for a half-answered service, and the one the badge
already renders lower-case. `general ALT4 [flowseal]` therefore reads `9/9 D+G+C+y` in **blue**
instead of `9/9 D+Y+G+C` in green, and `ALT13`/`ALT9` do not change at all.

**5. `zapret_degree_color` gains one condition, and it only ever demotes.**

Green requires `partial_groups.is_empty()` as well as `answered == total && total > 2`. A group cannot
be moved *into* `clear_groups` by the second pass — a strategy that missed an endpoint over h1 was
never asked over h2 — so the rule can take a row from green to blue and never the other way. No fourth
colour, no new column, no new letter.

## Consequences

* Cost, measured by the lab: 9 probes per strategy become 18; typical time ~0.8 s → ~1.6 s; worst case
  ~5 s → ~10 s. Because the pass is gated on a full house, **no broken strategy costs anything**.
* The `n/9` a user has been reading for a hundred iterations is unchanged, and so is the database
  column behind it. What changes is the letter and the colour, which is exactly the "cheap, visible in
  colour/badge, not complicated" the maintainer asked for.
* The demotion survives a restart: `test_partial_groups` is already a column (`migration 0013`), so a
  reloaded row reads `9/9 D+G+C+y` blue without re-probing.
* `reqwest` gained the `http2` feature, which pulls `h2` into the build. That is the only way to issue
  an HTTP/2 request at all, and the alternative — a second HTTP client — would be a second client to
  keep in step with `ADR-0050`'s platform-TLS decision.
* The CLI prints the second pass as one `h2` line plus the endpoints it lost, so the finding is
  checkable without a UI.

## Alternatives considered

* **Replace the h1 count with an h2 one.** Loses comparability with every historical row and every
  other strategy, for a number that is *less* representative of the browser than the pair is.
* **A fourth colour for "h1 only".** The maintainer's constraint, and the honest reading: green means
  "this works", and a demoted row must not be green. Blue already means "works partially — try it",
  which is what a strategy that only works over h1 is.
* **Run the second pass always.** Doubles the cost of a sweep on 125 rows that are already known
  broken, to learn nothing.
* **A second h1 pass instead (H3 in the lab's report).** Measured: `P0b` = `P0` on every leg; the
  instability that matters is hours-scale, and it is what the 60-second rate-limit and a manual re-run
  are for.
