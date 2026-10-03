# ADR-0072: A health observation asks more than once, inside the budget of the probe it replaces

Status: Accepted
Date: 2026-10-03

Relates to: **ADR-0071** (the resolver's address is the runtime's answer), whose measurements produced
this one, **ADR-0070** (a canary timeout is not a diagnosis), **ADR-0037/0052** (a state is derived from
observation, never from intent), **ADR-0067** (the resolver's container is independent of an exit). This
ADR concerns `ContainerDnsEngine::health`, which is the observation behind the status line and behind the
guard's rollback rule — not the readiness wait, which already retried.

## Context

ADR-0071's measurement established that the resolver is reachable from the host at the container
runtime's own address (`192.168.64.2:53` on macOS/Colima) over both UDP and TCP, and that the address —
not the port — was the variable that made the subsystem fail. While verifying the fix end to end, the
product's own probe reported the resolver as dead on a mapping that had just been created, and healthy on
the next run, with nothing changed in between.

### What was measured

macOS 26, Colima, the pinned AdGuard Home image, published with
`-p 192.168.64.2:53:53/udp -p 192.168.64.2:53:53/tcp`. The container was removed and recreated before
each round, and the first two queries were sent from a **fresh** UDP socket, one query per socket, to the
published mapping.

1. **The first datagram through a newly created mapping is lost — three times out of three.**

   ```
   round 0: first=None ms, second=124 ms
   round 1: first=None ms, second=204 ms
   round 2: first=None ms, second=186 ms
   ```

   `None` is a 4-second timeout with no answer at all. The second query — same client, same socket
   lifetime, nothing else changed — answers in 106–204 ms.
2. **The mapping comes up within about a tenth of a second of the datagram that created it.** With the
   first query given a deadline of `pause` and the second sent `pause` later:

   ```
   pause  50 ms -> first=None second=None
   pause 100 ms -> first=None second=131
   pause 200 ms -> first=None second=114
   pause 400 ms -> first=None second=106
   ```

   50 ms is too early; 100 ms already works. So the first datagram is not lost *because* it is first —
   it is lost while the runtime's forwarder for that mapping is being brought up, and the window is
   roughly 50–100 ms wide.
3. **The product's own probe saw the same thing.** A single `ContainerDnsEngine::health()` call against
   a just-created mapping returned `DnsHealth::Unanswered { detail: "example.com/A -> Timeout" }`, and
   the next run against the same container returned `Serving`. `dig` answered throughout — the resolver
   was never broken.
4. **It is not a per-socket effect.** Eight fresh sockets, one query each, all answered in 2–6 ms once
   the mapping was warm. The loss is a property of the mapping's creation, not of a new source port.

### Why this matters more here than it would elsewhere

`health()` is not one probe among many. It is the single observation behind two decisions:

* the **status line** — `Degraded` when we own the setting and the resolver is not serving;
* the **guard** — `enabled_by_us && !health.is_serving()` is the rollback rule, and the guard's own
  cheap repair is `engine_start_existing()`, which starts a stopped container and then asks
  `engine_health()` **immediately**. That is a freshly created mapping by construction, so the one path
  whose purpose is to recover a stopped resolver is also the path most likely to see a dropped datagram.

A false `Unanswered` there does not merely mislabel a status line: it makes the guard put the machine's
resolver back while the resolver is working, which is the subsystem silently turning itself off — the
outcome `guard`'s own documentation calls the thing it exists to prevent.

The readiness wait was never exposed to this, and that is worth stating so that the two are not confused:
`wait_until_ready` polls in a loop until a 20-second deadline, so a lost first datagram costs it one
iteration.

## Decision

**1. A health observation asks up to as many questions as fit in the budget of the single probe it
replaces, and the budget is unchanged.**

| Constant | Value | What it is |
|---|---|---|
| `HEALTH_BUDGET` | `SWEEP_TIMEOUT` (1500 ms) | the total a health observation may spend |
| `HEALTH_PROBE_SLICE` | 1000 ms | the deadline for one of its questions |
| `HEALTH_PROBE_PAUSE` | 200 ms | the pause between them, measured (50 ms was too early, 100 ms worked) |

The budget being the *same* as the probe it replaces is the load-bearing part: this observation runs on
the status-refresh path and on every pass of the guard's loop, so "more than one question" must not mean
"more expensive". A silent resolver therefore costs what it always cost — 1000 ms, then a 200 ms pause,
then whatever is left — and a lost first datagram costs one extra question of about 100 ms.

**2. The slice is smaller than the budget on purpose, and the cost of that is named.** The trade is a
resolver that is merely *slow*: one that answers a warm query in under `HEALTH_PROBE_SLICE` is `Serving`
exactly as before, and the window this narrows is a local resolver taking more than a second. That window
is accepted rather than papered over — a resolver that slow is a state the status line should be showing,
and the alternative (one long question) is the defect being fixed.

**3. The budget is spent, not counted.** The loop stops when the deadline is reached, and every pause is
clamped to what is left of it, so no configuration of constants can make an observation outlive its
budget. A budget smaller than one slice still buys one question, because reporting silence that was never
listened for would be a claim this module may not make (ADR-0037).

**4. The last failure is what is reported, not the first.** It is the most recent observation, and the
`detail` a diagnosis quotes should be the thing that was true when the observation ended.

**5. The retry is a general helper, not a loop inside `health`.** `probe_until_answered(budget, slice,
pause, probe)` takes the question as a closure, so the policy — "the first silence is not the answer" —
is a unit test with a fake, rather than something that could only be exercised against a live runtime
whose first packet is dropped on purpose.

## Consequences

**Positive.** The status line and the guard's rollback rule stop being decided by a single dropped
datagram. Measured after the change: three cold mappings in a row reported `Serving`.

**Positive.** The cost is bounded and unchanged in the case that matters. A working resolver answers in
milliseconds; a silent one costs its budget, which is exactly what it cost before.

**Negative, and accepted.** A resolver whose warm answer takes longer than `HEALTH_PROBE_SLICE` (1000 ms)
is now reported `Unanswered` where the previous single 1500 ms probe might have reported `Serving`. The
window is one second wide and it is on a *local* resolver; the alternative is the false rollback.

**Negative, and accepted.** A silent resolver now costs one extra question, so the work done in the
failure case is up to two probes instead of one. The wall-clock cost is unchanged, which is what the
status-refresh path cares about.

**Not fixed here, and recorded.** The root cause is the container runtime's own UDP forwarding, not this
product: the datagram that creates the mapping is the one that is lost, and nothing in our publish spec
changes that. A future runtime may not have the behaviour; the retry is harmless if it does not, and it
is one extra question of ~100 ms in the case where it does.

## References

* `crates/neko-runtime/src/dns/engine.rs` — `health`, `probe_endpoint`, `probe_until_answered`,
  `HEALTH_BUDGET`, `HEALTH_PROBE_SLICE`, `HEALTH_PROBE_PAUSE`.
* `crates/neko-control/src/dns.rs` — `DnsEffects::engine_health`, and the guard's
  `enabled_by_us && !health.is_serving()` rule.
* ADR-0037, ADR-0052, ADR-0067, ADR-0070, ADR-0071.
