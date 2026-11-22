# ADR-0225 — A lagging embedded event consumer resyncs; it never detaches from the backend

**Status:** Accepted (iteration 85).
**Date:** 2026-11-22
**Related:** `ADR-0019` (events carry a sequence), `ADR-0221` (a group row carries its last
tester), `crates/neko-api/src/client.rs::forward_embedded_events`,
`crates/neko-api/src/server.rs::events` (the SSE arm that already did this).

---

## Context

The interface is event-driven. A test changes a row through the store and emits `ServerPatched`;
a subscription refresh emits `CatalogInvalidated`; the footer follows `OperationProgress` and
`OperationFinished`. Direct API answers update the screen only when the user pressed the key that
asked for them, so everything that happens *after* that answer depends on the event stream.

The embedded client subscribed to the event hub's `broadcast` channel and forwarded it with:

```rust
while let Ok(env) = sub.recv().await {
    if tx.send(env).await.is_err() {
        break;
    }
}
```

`broadcast::Receiver::recv` does **not** return `Err` only when the hub is gone. A consumer that
falls more than the channel capacity behind receives `Err(RecvError::Lagged(skipped))`, and the
loop treated that exactly like "the backend closed": the forwarder ended, dropped its sender, and
the TUI's `EventStream` returned `None`. From that moment the process had no events at all.

The trigger is ordinary work. A chain-mode group test starts and finishes every row: two
`ServerPatched` events per row plus log batches, against a 512-message ring. While a frame is doing
`block_on` work (a catalogue reload, a connect) the forwarder blocks on its own `mpsc` send, the
ring wraps, and the next `recv` is `Lagged`. The symptoms are exactly the ones reported:

* pressing `l`/`s` in chain mode shows "test started" in the footer — that came from the direct API
  answer — but no row turns yellow and no result arrives, because the row events are gone;
* pressing `U` says "requested", but the catalogue never reloads, because `CatalogInvalidated` is
  gone;
* switching groups and back makes the changes appear, because a group switch asks the API for the
  catalogue directly and does not need an event;
* the footer keeps the last operation forever, because `OperationFinished` was also lost.

The remote SSE arm already had the right answer: `neko-api/src/server.rs::events` turns a `Lagged`
into `ResyncRequired` and keeps the subscription. The embedded arm did not.

## Decision

**A lag is a request to reload, not the end of the stream.**
`forward_embedded_events` handles all three outcomes of `broadcast::Receiver::recv`:

* `Ok(event)` — forward it;
* `Err(Lagged(skipped))` — send an `EventEnvelope` carrying `Event::ResyncRequired` with a reason
  that names how many events were missed, then **continue** the subscription. The TUI's
  `ResyncRequired` arm rebuilds the interface from a fresh bootstrap (including the current group's
  catalogue), so the screen catches up to the database and every later event is delivered normally;
* `Err(Closed)` — the hub is gone; stop.

The envelope uses the backend's own `InstanceId` and `seq: 0`; the interface ignores sequence
metadata and the `ResyncRequired` payload is what it acts on, exactly as it does for the SSE arm.

## Consequences

- A chain sweep, a mass import, or any burst larger than the event ring no longer silently detaches
  the interface. The worst visible effect is one extra fresh bootstrap, after which progress and
  results resume.
- The fix is in the **client bridge**, so it covers every embedded consumer of `Client::events`,
  not only the TUI. The remote path is unchanged and keeps its own resync.
- No capacity was raised. A larger ring delays the same failure and costs memory; a resync is the
  correct behaviour at any capacity, so the capacity is not load-bearing.
- A regression test drives a capacity-1 broadcast with three messages and asserts that the first
  forwarded event is `ResyncRequired` and the second is the oldest retained message. It fails on the
  old `while let Ok` loop.
- `scripts/verify-static.py` pins the three parts (the helper, the `Lagged` arm and the reason), so a
  future simplification back to `while let Ok` fails the static check.

## Alternatives considered

- **Increase the broadcast ring.** It only moves the threshold and cannot remove it: any finite ring
  can be outrun by a stall. The event hub already keeps a 4096-entry replay ring for the remote arm;
  the embedded arm was not using it.
- **Poll the catalogue on a timer.** It would hide the problem at a cost of constant reads and a
  visible lag between the database and the screen; it also cannot deliver operation progress.
- **Make the TUI re-subscribe when the stream ends.** The embedded stream does not end for a
  recoverable reason; the correct handler is to stay on the same subscription and resync, which is
  what this ADR does. A remote stream still reconnects inside `Client::events`.
- **Ignore `Lagged` and continue with the retained events.** The interface would silently miss the
  row updates that were overwritten — the exact stale-screen failure this fixes.
