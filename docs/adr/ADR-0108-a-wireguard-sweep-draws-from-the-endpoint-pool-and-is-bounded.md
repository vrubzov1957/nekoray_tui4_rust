# ADR-0108 — a WireGuard sweep draws from the endpoint pool, and is bounded

**Status:** Accepted
**Date:** 2026-10-09
**Introduced by:** iteration 37. The maintainer asked for the obtained config to be investigated: «найди в бд
конфиг этот, пробовать подключиться через бингарь — понять что получили, почему зависает», clarified as
«через xray подключить профиль — чтобы понять работает ли, и потом через код наш». The measurements that came
out of that are what this decision is built on, and one of them changed its shape.
**Rules invoked:** `ADR-0088` (an exit's identity is `(strategy, engine)`; one layer over, an attempt's identity
is its endpoint), `ADR-0100` (the catalogue), `ADR-0101` (a registration keeps its own X25519 key), `ADR-0102`
(Xray is the WireGuard engine), handbook §11.3 (the incident table).
**Amends:** `ADR-0101` decision 4 — the WireGuard attempt table is no longer "the profile's own address ×
every port the registration advertised". The address is one draw from the pool the sweep draws from, and the
table is bounded to `MAX_ATTEMPTS`.

---

## Context

The maintainer's report was that connecting to WARP froze the interface for about a minute. The freeze itself is
an interface defect (the sweep ran on the render thread, fixed in `ADR-0104`'s successors this iteration), but
the *sweep* was also wrong, and finding out why required measuring the subsystem on this network for the first
time. Three measurements, all made with this project's own renderer plus the bundled `xray`:

* **WARP through WireGuard + Xray works here, and a single attempt is flaky.** `162.159.192.3:2408` → 2 of 3
  `warp=on`; `162.159.192.6:4500` → 2 of 3; `8.6.112.0:2408` → 1 of 5. Pool addresses drawn one at a time:
  9 of 10. So the sweep is not belt-and-braces, it is a **requirement** — and 3 or 4 attempts are enough.
* **The registration's address is one draw from the same pool, not a privileged one.** `8.6.112.0` came from the
  registration and answered 1 of 5, while nine other pool addresses answered 9 of 10. The reference generator
  this project's pool was taken from (`warp-config-generator-vercel/lib/endpoint-pool.ts`) does not trust
  `endpoint.v4` either: it draws `prefix + random octet` from its own list and picks the port at random,
  independently.
* **`endpoint.ports` is not a constant.** One registration answered **50** ports — exactly `ENDPOINT_PORTS` —
  and the next two answered **4**. So "sweep the device's ports" gives no predictable sweep length, and 50
  attempts cannot be swept inside `UP_BUDGET` (40 s) at `PROBE_TIMEOUT` (8 s) anyway: the budget is five
  probes wide. The forty-five extra attempts were not a longer search, they were the same search made
  unfinishable.

MASQUE was re-measured and is still dead here (`h3 Unreachable`, `h2 Unreachable`, both after 8002 ms), which
is why the working combination is the one `ADR-0102` already made the default.

## Decision

1. **The WireGuard table is bounded: `MAX_ATTEMPTS = 4`.** The number is arithmetic, not taste. `UP_BUDGET` is
   40 s and one probe is `PROBE_TIMEOUT` 8 s, so a longer table cannot be swept — it is spent, not used. With a
   single attempt succeeding about two times in three and a pool address about nine times in ten, one
   own-address attempt followed by three pool draws fails about 3 × 10⁻⁴ of the time. Four attempts buy
   99.97 %; the fifty-attempt table bought nothing more for forty seconds of frozen interface.
2. **The own address is tried once, first.** It is the one address with a per-device provenance, and when it is
   a good draw it succeeds on the first probe — so it costs one attempt and saves three in the common case.
   Once, because the measurement is that it is sometimes a bad draw and three more attempts spent on it would
   be the defect this bound exists to remove.
3. **The port for that first attempt is `2408` when the registration advertises it**, and the registration's own
   first port otherwise (`own_endpoint_port`). `2408` is the port every successful measurement used; the two
   other ports tried on a profile's own address (`500`, `854`) produced 0 of 1 each. The registration's ports
   are not discarded outright, because their per-device provenance is the one thing the pool does not have.
4. **The rest of the table is the reference generator's own rule.** `pool_endpoint()` (a prefix, a random
   fourth octet) and the new `pool_endpoint_port()` (a random port from `ENDPOINT_PORTS`), drawn
   **independently** — which is what upstream does and what this project did only for the address. Draws that
   repeat an attempt already in the table are skipped, so no attempt is spent re-trying a known-bad endpoint;
   a bounded draw budget keeps that loop from being unbounded under a pathological RNG.
5. **A remembered endpoint is added to the table, not merely reordered.** `order_attempts` can only reorder, and
   once the table is mostly random draws a remembered `wg:addr:port` is almost never one of them — so the
   mechanism `warp_state.preferred_variant`/`last_ok_variant` exists for (try what worked last time, first)
   would have been silently forgotten. `promote_remembered` inserts it at the front and truncates the table back
   to `MAX_ATTEMPTS`: remembering something is a reason to make room for it, not a reason to widen the sweep.
   It refuses a label that is not a WireGuard endpoint (a state row written by another version must not block a
   profile) and one whose address is not an address (this build cannot dial a name, for the reason
   `attempts_for` already refuses one).
6. **MASQUE's variant table is untouched.** It is already short — the engine's own two transports — and its
   sweep has no pool to draw from.

## Consequences

* The reported freeze loses its *second* cause. The first was the render thread, fixed by moving the connect
  sequence and the variant sweep into the pending-work machinery; this decision is what makes the work being
  moved short enough to finish.
* `t` on a profile is bounded by the same table, so the variant sweep is fast as well as non-blocking.
* A profile whose own address is a bad draw now recovers within three more probes rather than after fifty.
  The worst case for a sweep is four probes ≈ 32 s, inside the 40-second budget for the first time — before
  this, the budget was the thing that ended the sweep, and it ended it in the middle.
* The table is **non-deterministic** by design, which is why its tests assert structure (count, first entry,
  distinctness, port provenance) rather than exact vectors. This is a real cost and it is accepted: the
  alternative is a deterministic table that does not vary, and the measurement is that varying the address is
  what makes the difference.
* `last_ok_variant` becomes a more useful column than it was: it now records an endpoint the table will
  actually try first next time, and it is what the `test result` column of the profile table shows.
* Nothing about the failure path changes. A table that produces no `warp=on` is still `WarpUnreachable` with the
  incident table naming what was tried (§11.3), and a four-row incident table is a *more* honest artefact than
  a fifty-row one — it says the sweep was bounded rather than implying it was exhaustive.
