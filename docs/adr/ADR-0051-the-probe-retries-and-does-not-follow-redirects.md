# ADR-0051: The probe retries an endpoint that did not answer, and does not follow redirects

Status: Accepted
Date: 2026-09-29

Amends: **ADR-0046 decision 3** (the cached-answer check happens before anything is started) by adding
two rules to the probe itself. Both are accuracy mechanisms borrowed from the reference tester, and
both are about the same thing: a verdict must be about the endpoint it names.

## Context

The reference tester (`utils/test zapret.ps1`) reaches its verdicts in a way this tester did not. It
issues **three variants per host** — `--http1.1`, `--tlsv1.2 --tls-max 1.2`, `--tlsv1.3 --tls-max 1.3`
— and takes the best of the three, and it does **not** pass `-L`, so a redirect is an answer rather
than a step to be followed.

The product's probe had neither property. Two consequences, both of which the user's report made
visible:

* **One handshake was one verdict.** A single TLS connection that did not answer within the budget was
  recorded as the endpoint failing. A `hostfakesplit` engine's whole job is to make the *first*
  connection on a path survive, and a first connection is exactly the one most likely to be lost to a
  cold path, a stale resolution or a slow exit start. The reference's three variants exist because one
  attempt is not a measurement.
* **A redirect became another host's verdict.** `reqwest` was configured with
  `redirect::Policy::limited(3)`, so `youtu.be`'s `303 → www.youtube.com` was followed, and the row
  labelled `youtu.be` reported whether `www.youtube.com` answered. The endpoint list exists to check
  several distinct SNIs, and following the redirect collapsed two of them into one.

## Decision 1 — `ATTEMPTS_PER_TARGET`, and why the retry replaces the reference's variants

`ZapretTestConfig::attempts_per_target` (default `ATTEMPTS_PER_TARGET = 2`) makes each target's probe
retry **while it has not answered**, up to the bound. The loop lives inside one target's future rather
than around the whole set, so a retry costs one endpoint's budget and never delays the endpoints that
answered; and it stops at the first attempt that answered, so a healthy endpoint costs exactly one
request and the extra budget is spent only where a verdict was at risk.

**The reference's three variants cannot be reproduced directly.** They pin the HTTP version and the TLS
version per request, and `reqwest` builds its client once — the version negotiation is the TLS stack's,
not a per-request knob. What *can* be reproduced is the mechanism those variants implement: **do not
decide an endpoint's fate on one handshake.** Two attempts is that mechanism at its minimum, and it is
two rather than three because the variants were not three attempts at the same thing — they were three
different questions, and two of the three were usually answered by the same connection.

A machine-level failure (`Dns`, `Connect`) is retried too, deliberately. The rule is "an endpoint that
did not answer is tried again", and carving out exceptions would make the retry a judgement about
*why* it did not answer — a judgement `classify_transport_error` refuses to make where it cannot.
Retrying costs one budget; it cannot turn a failure into a success, because only an answered response
is an answer.

## Decision 2 — redirects are not followed

`build_client` sets `redirect(reqwest::redirect::Policy::none())`, matching the reference's absent
`-L`. A `3xx` is a *response*, and a response is what the probe is asking for: the endpoint was reached
and something answered. Following it would replace the named endpoint's verdict with an unnamed
second host's — and the endpoint list's whole purpose is that each row is a distinct claim about a
distinct SNI.

## Decision 3 — the report counts the attempts, and says so only when there was more than one

`TargetProbe` carries `attempts`, the CLI's per-probe note renders `attempt N` only when `N != 1`, and
the report's header line states the bound (`up to N attempt(s) each`). A report that hid the retry
would make "answered on the second try" indistinguishable from "answered immediately", which is the
distinction the retry exists to create — and a note on every healthy line would bury it.

## Consequences

**Positive.** The verdicts agree with `curl` and with the user's own observation on the exit that
prompted the report. `youtu.be` and `www.youtube.com` are once again two rows about two hosts. A
flaky first handshake no longer decides a strategy's fate.

**Negative.** A run costs up to twice the probe budget in the worst case — bounded by
`max_parallel` and by the fact that only endpoints which did *not* answer pay it. A sweep of a large
catalog therefore takes longer on a bad network, which is the direction a measurement should err in.

**Neutral.** The attempt count is not persisted. It is a property of the run, and the store's schema
records the verdict and the degree, which is what a later reader acts on.

## References

* `crates/neko-runtime/src/zapret/tester.rs` — `ATTEMPTS_PER_TARGET`, `probe_target`, `build_client`,
  `TargetProbe::attempts`, and the three tests that pin the retry.
* `bins/nekotui/src/zapret.rs` — the report's attempt note.
* `docs/architecture/zapret-tester-ctl-ref.md` — the side-by-side with the reference tester.
* ADR-0046 (the probe enters the exit), ADR-0050 (the TLS stack the probe uses), ADR-0040 (a test is a
  sweep).
