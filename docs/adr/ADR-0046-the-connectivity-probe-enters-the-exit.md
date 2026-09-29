# ADR-0046: A strategy probe enters the exit that runs it, and the route is part of the report

Status: Accepted
Date: 2026-09-29

Extends: ADR-0040 decision 1 (a test is a sweep: activate → probe → record) — that decision named the
shape of a test and assumed the probe measured the activated strategy. This ADR is the missing half:
what "the probe measures the strategy" *requires*, now that ADR-0044 moved the engine into a container.

Extends: ADR-0037 decision 3 (the UI must not claim a state it is not in) — a verdict is a claim too,
and a verdict measured on the wrong path is that claim made about the wrong thing.

## Context

The connectivity tester (`neko-runtime::zapret::tester`, handbook §9.4) sends an ordinary HTTPS
request and counts how many of the fixed endpoints answer. Its whole value rests on one assumption,
and the assumption was inherited from the reference: the request is **direct**, and the engine under
test is in the **same network stack** the request travels.

That is what made the reference tester work. `Flowseal/zapret-discord-youtube` runs `curl` with no
proxy and `winws` desynchronises the machine's own traffic through WinDivert, so a plain request
really does traverse the strategy. Our deprecated host engine worked the same way — `enable` installed
a host rule and `nfqws`/`zapretd`/`winws` desynced the host's own packets.

ADR-0041 and ADR-0044 ended that. A container exit's network namespace **is** the scope: the rule and
`nfqws` live inside it, and nothing host-side is touched. A request issued from this process therefore
never meets an engine. The probe kept working, and kept answering — it measured the **direct** path
under every strategy's name. The user's report is the symptom: «сейчас стабильно неверно на любой
стратегии выдаёт 2/9, хотя раньше выдавало разное, включая 9/9». The 2/9 was simply "two of the nine
endpoints answer from this machine unproxied", and it was stable because nothing the sweep did could
change it. `docs/architecture/zapret-tester-ctl-ref.md` is the analysis.

This is the same class of lie ADR-0037 decision 3 exists to keep out of the subsystem — a row claiming
a verdict that was never about that row — arrived at from the other direction: the row is honest and
the *measurement* was not.

## Decision 1 — a probe is routed, and the route is a parameter of the run

`ZapretProbe::probe` takes a `ProbeRoute`:

```rust
enum ProbeRoute {
    Host,          // the machine's own stack — where the deprecated host engine steers
    Socks(u16),    // the SOCKS5 listener a container exit publishes on 127.0.0.1:<port>
}
```

The route is a parameter rather than a property of the probe because it is a property of the *run*:
one probe implementation measures both placements, and which is in play is a decision the caller makes
per test. A `HttpsProbe` builds the client per route — the `Host` client once, a SOCKS client per
probe, because an exit's published port is an identity that gets re-pointed between strategies and a
memoised keep-alive pool would outlive the container it pointed at.

## Decision 2 — the SOCKS route resolves names **at the proxy**, and `Host` is a real route

The route configures `socks5h://127.0.0.1:<port>` and not `socks5://`. The `h` is load-bearing: it
makes the exit resolve the name, so the DNS query is issued inside the namespace and travels the path
the connection does. With `socks5` the name is resolved on the host and handed to the exit as an
address — leaking the query onto exactly the path this subsystem exists to repair, and possibly
choosing an address the exit would not have picked. The exit is given a resolver of its own
(`ExitNetwork`) for the same reason.

`Host` is not a legacy afterthought. It is the route of the deprecated per-platform engine, whose
whole mechanism is intercepting this process's traffic, and it is the route a machine with no container
runtime takes. On such a machine it reports the direct path, which is an honest answer to "what does
this machine do right now"; the outcome vocabulary already separates "a strategy failed" from "the path
was not what we tested" (`Error` rather than `Unreachable`).

## Decision 3 — the check for a cached answer happens *before* anything is started

The service that drives a test starts an exit when none is running — that is what makes a bare
`nekotui zapret test` honest, because otherwise the probe would measure the direct path and file it
under the strategy's name. But planning a route has a side effect (a container), and §9.4's window
exists to bound how often this product touches the network. So `test` consults the rate-limit window
**first**, and a cached answer costs no container. The exit a test started is torn down after the
measurement, best effort, because the report is already true and already recorded.

## Decision 4 — the route travels on the report

`ZapretTestReport` carries `route: Option<ProbeRoute>`, `None` exactly when no probe ran (a cached
report or a cancelled run). "This strategy scores 2 of 9" and "this strategy scores 2 of 9 measured
through the exit at `127.0.0.1:2081`" are different claims, and the second is the one a user
comparing two strategies needs. A report that could not name its path could not tell a measurement
from the direct-path number the container placement used to produce under every strategy's name.

## Consequences

**Positive.** The tester measures the strategy again, for the first time since the engine moved into
the container. The route is explicit in the type system, so a future placement cannot silently be
measured on the wrong path without someone removing an enum variant. The `Host` arm keeps the
deprecated engine and the no-runtime machine measurable.

**Negative.** A test can now start a container, so `nekotui zapret test` on a cold machine costs a
`docker run`. That is bounded by §9.4's window and by the fact that a sweep already starts one per
strategy. The probe now depends on the exit's SOCKS listener being up, so a test through a `Socks`
route fails with the exit's errors rather than with the network's — which is the correct attribution
and a new failure mode to explain.

**Neutral.** The reference probe sends a ranged **POST** of 64 KiB, not the ranged GET this tester
sends. The route is the load-bearing fix and the method is orthogonal; if a measurement ever disagrees
with the reference's on the same machine and the same exit, the method is the first thing to change.
Recorded here so that decision is not rediscovered.

## References

* `docs/architecture/zapret-tester-ctl-ref.md` — the analysis, and the side-by-side with the reference.
* `docs/architecture/zapret-open-work.md` §3 — the original "the tester does not test the way the
  reference tester does".
* `crates/neko-runtime/src/zapret/tester.rs` — `ProbeRoute`, `HttpsProbe`, `ZapretTestReport::route`.
* `crates/neko-control/src/zapret.rs` — `test`, `plan_test_route`.
* ADR-0040 (the sweep), ADR-0041/0044 (why the engine left the host stack), ADR-0037 (do not claim a
  state you are not in).
