# ADR-0211 — A proxy sidecar is admitted on its listener, and a sweep queues

**Status:** Accepted (iteration 78, post-delivery correction).
**Date:** 2026-11-21
**Related:** `ADR-0210` (an Xray-required AUX is a sidecar with a hop), `ADR-0209` (the second sidecar
engine), `ADR-0118` (one OS-chosen port per node), `ADR-0133` (a chained measurement marks its row),
`ADR-0037` (a state must be nameable, not merely visible), `ADR-0212` (XHTTP moves to lx in 79).

---

## Context

The first live run of iteration 78 produced two reports that looked like one bug:

1. chain-mode latency testing of `AetrisVPN.txt` marked **every** `*x` row `error`, then a second run
   marked even more;
2. a node could be shown as a red `error` before anything had tried to reach it.

Neither was a node verdict. Three separate mechanisms were involved, and each was measured rather
than inferred.

### The hop credentials had the wrong shape

The Xray sidecar's chain hop was written by hand as
`settings.auth: {user, pass}`. Xray ignores that object for a SOCKS client; the correct shape is
`settings.servers[].users[].{user, pass}` — the one `chain::chain_hop_xray` already builds for the
WARP path. The sidecar therefore reached the Primary's `chain-in` unauthenticated, and the handshake
was rejected in 0–1 ms. Every chained `*x` probe failed before `test_server` ran, so
`measured_via_chain` was `0` and the row carried no evidence at all.

The fix is one builder (`chain_hop_xray`) used by both engines, pinned by
`a_chained_xray_sidecar_names_its_hop_credentials_as_servers_users`. Live proof after the fix: a
local XHTTP node measured **direct 157 ms**, **through the chain 255 ms with `measured_via_chain=1`**;
a real WARP Primary's `chain-in` answered `204` to `curl`.

### A parallel sweep overflowed the actor's queue

The sidecar actor holds one command queue of eight (`COMMAND_QUEUE`, handbook §12.2) and answers
`RuntimeBusy` when it is full. That is right for a second `Enter`; it is wrong for a latency sweep,
which asks for one sidecar per row at once (`buffer_unordered(32)`).

Measured on the 17-row `AetrisVPN.txt` group: nine sidecars started, **five rows were refused before
any process existed**. Their five `error` timestamps all precede the first sidecar start by eight
seconds — proof that no probe was involved. The second run, started while the first queue was still
draining, refused almost everything, which is the "now all error" report.

### A dead node was turned into a red error before the test

`up_single` started the Xray sidecar and then ran `upstream::probe` before admitting it. For an
ordinary node that probe is a second measurement: the tester is about to measure the same path, and
its `Unavailable` is the honest verdict. The pre-probe meant a dead node never reached the tester at
all; it surfaced as `SidecarUnreachable` — `unavailable` under the new mapping, but `error` before
it. The row was being judged by the admission step rather than by a test.

## Decision

**1. One hop builder.** `xray::sidecar_config` uses `chain::chain_hop_xray`; no second spelling of
the SOCKS credential exists in the sidecar path.

**2. Set-wide commands wait; interactive commands do not.** `WarpEngineHandle` gains
`send_waiting`, used by `UpSpec`, `Retain` and `Stop`. It waits up to `COMMAND_WAIT` (180 s) for a
queue permit and only then answers `RuntimeBusy`. `Exited` and `LivePorts` keep `try_send`: they are
read-only and their callers already treat "busy" as "not known yet". A sweep therefore drains
serially behind the actor instead of failing rows.

**3. Contention is not a verdict.** `verdict_after_a_sidecar_failure` maps
`SidecarUnreachable` → `Unavailable`, `RuntimeBusy` → **no verdict** (the row keeps its last mark,
the same contract as a refused chained measurement), and every configuration/installation refusal →
`Error`.

**4. An ordinary node's sidecar is admitted on its listener.** `up_single` returns the port as soon
as `RunningSidecar::start` has proved the engine accepted the config and bound its port. The test —
not the admission step — decides whether the node answers. `AmneziaWG` keeps the tunnel probe,
because there the sidecar **is** the tunnel and a process that carries nothing is a rendering
failure, not a remote node's state. WARP keeps its variant/SNI probe for the same reason.

**5. A port lost between reservation and bind is retried (iteration 86).** The port is chosen with
`bind(0)` and released before the child spawns. When another socket takes it, the loss arrives either
as `PortBusy` (the reservation observed it) or as a child that exits during startup. The engine
usually writes `bind: address already in use` to stderr, which is streamed to the log panel rather
than kept in the file `wait_ready` tails, so the retry recognises the **shape** ("the child exited
during startup") and, when available, the bind line in `detail`. A refused config has the same shape;
it is retried a bounded three times and still ends as `error` with its own detail, so the retry costs
time and never hides the refusal. A spawn failure (missing or non-executable binary) is not retried.

## Consequences

- The 17-row chained sweep after the fix: **0 errors**, 7 reachable, 10 genuinely unreachable,
  **12.5 s** (previously ~90 s with five `error` rows).
- The 195-row sweep: **0 queue errors in 82 s**. Its 46 red rows were a different fact — Xray
  refusing `vless without TLS` — and are handed to `ADR-0212`.
- A connect to an Xray-required AUX whose node is dead now comes up and carries nothing, exactly as
  an ordinary dead node does. The pre-probe had made this one class of node fail at connect while
  every other class did not; the asymmetry is gone.
- A sidecar that fails to start for a real reason (missing engine, refused config, timeout) still
  produces `error`, and the message names the reason.
- An XHTTP latency sweep on the 2,156-row `converted.txt` produced 35 red `error` rows, all XHTTP,
  all with a sidecar that logged `starting` and never `up`. They were lost-port starts, not dead
  nodes: the second shape above is now retried, and a genuine start failure logs its `detail` so a
  later report can tell the two apart.
- The actor is still serial. With the probe removed from the ordinary-node path a start is
  ~50–100 ms, so a 173-row group fits in the queue's wait without a second concurrency mechanism.
  A future engine whose start is slow would need the actor to process independent keys concurrently;
  that is not required by any current engine.

## Alternatives considered

- **Raise `COMMAND_QUEUE` to the sweep width.** It would hide the overflow instead of describing it,
  and a queue of 64 slow WARP starts would make a double `Enter` wait behind all of them. Waiting is
  bounded by time, not by a guessed row count.
- **Let the sweep mark `RuntimeBusy` as `error`.** It would keep the red row for a node no process
  touched — the defect this ADR exists to remove.
- **Keep the probe and treat its failure as `unavailable`.** Still two measurements of one path, and
  still a row decided before the test. The probe remains where it is *the* measurement: AWG and WARP.
