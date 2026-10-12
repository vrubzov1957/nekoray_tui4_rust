# ADR-0144 — a live sidecar is asked whether it is still a tunnel

**Status:** Accepted (iteration 52).
**Date:** 2026-10-12
**Related:** `ADR-0117` (spec-driven sidecars), `ADR-0118` (the port comes back, and the lifecycle),
`ADR-0134` (the exit watcher), `ADR-0143` (the child's environment).

---

## Context

A WARP node is not a server the plan dials directly. It is a **sidecar**: a local process the product
starts, which holds a long-lived session to Cloudflare — a userspace WireGuard session (`wgx`, through
the pinned Xray) or a MASQUE/HTTP-3 session (`mu`, through `usque`) — and exposes a loopback SOCKS port
that the plan's primary dials.

`ADR-0134` gave that lifecycle one watcher: `try_wait`, once per applied sidecar per tick, which finds
a sidecar whose **process** has exited. That is one of the two ways a sidecar dies, and it is the
quieter one to diagnose: the process is gone, `up_spec` restarts it on the next apply, and the port
comes back.

The other way is the one that was reported and had no watcher at all:

> *"After about a day, or after the machine wakes from sleep, a connection through an Xray-backed
> primary (a WireGuard node in the WARP group) hangs. Switching to another node and back fixes it.
> sing-box primaries do not show this."*

The process is **alive**. `try_wait` returns `Ok(None)`, so `exited` reports nothing, the supervisor
does nothing, and the snapshot keeps saying the plan is applied while every connection through that
node hangs. "Switching node and back fixes it" is the diagnosis: switching node recompiles the plan,
which restarts the sidecar, which rebuilds the session. The user had found the workaround for a
restart that nothing was performing.

### Why a suspend breaks a session that a restart repairs

* **The userspace session does not survive a suspend.** The machine is frozen mid-handshake or
  mid-keepalive; on resume the sidecar's WireGuard session is stale from Cloudflare's side and the
  `keepAlive` cannot re-handshake a session the OS froze. A sing-box primary does not show this because
  it re-dials per TCP connection — there is no long-lived session to go stale, which is exactly why the
  report distinguishes the two engines.
* **Nothing in the product could see it.** `try_wait` asks the operating system about a process. The
  process is fine. The question that would have found it — *is this still a tunnel?* — was never asked.
* **And the schedule that would have asked it was stale too.** `last_probe` and every other deadline
  here are `Instant`s, and `Instant` is the monotonic clock, which **stops while the machine is
  suspended**. After a wake the supervisor fires on time and then reads its own table as saying
  "probed three seconds ago", because the hours the machine was away are not monotonic seconds. A
  liveness probe added without noticing this would have been correct and still up to a full interval
  late, every time, in exactly the case it was written for.

## Decision

**1. Ask the tunnel, not the operating system.** `neko_runtime::warp::probe` — the same question
`warp test` asks: an HTTPS request to `cdn-cgi/trace` **through the sidecar's own SOCKS port**, whose
answer must say `warp=on|plus`. It is the only honest test. A TCP connect to the port succeeds against
a sidecar whose tunnel is dead, and a request that merely succeeds proves only that something answered.

**2. Two questions, two clocks, two mechanisms.** `exited` asks the operating system, every
`SIDECAR_SUPERVISOR_TICK` (2 s). The probe asks the tunnel, every `SIDECAR_PROBE_INTERVAL` (20 s), and
only for the sidecars `exited` did not already condemn. Twenty seconds and not the tick, because the
question costs an HTTPS request through the tunnel: asking it thirty times more often would spend the
tunnel's own bandwidth on the question and would make a momentarily slow link look like a dead one.

**3. Two strikes, not one.** `SIDECAR_PROBE_STRIKES = 2`. A single `Unreachable` is what a congested
link, a machine whose radio is still coming back after a wake, or a Cloudflare edge having a bad second
looks like; tearing down a working tunnel on one would turn a transient into a reconnect. Two
consecutive failures twenty seconds apart is a statement about the tunnel rather than about the moment.
A success clears the count, so a flapping link does not accumulate strikes across good probes.

**4. A silent sidecar is stopped before the re-apply.** This is the part that is not obvious, and
without it the whole mechanism is a no-op: `up_spec` **reuses** a live process whose spec still matches
(`Disposition::Reuse`, guarded by `reusable`), and a liveness failure is precisely the case where the
spec did *not* change and the tunnel did. Re-applying the plan would hand the same frozen session
straight back and the sidecar would stay silent for the life of the application. So the supervisor
stops exactly the keys the probe condemned — a new `Command::Stop` on the actor, the counterpart of
`Retain` — and the apply that follows finds no record and starts a fresh process. `Retain` is not
reused for this: it kills everything unnamed, which is right for a sweep that knows the whole plan and
wrong for a supervisor that has found one sidecar, and it would catch a sidecar belonging to a test in
flight in the blast radius of a heal. The two share one stop loop, so they cannot disagree about what
an unkillable orphan does.

**5. A suspend is detected off the wall clock, and it makes the first probe immediate.** The supervisor
keeps `last_tick_ms` from `SystemTime` — which *does* run through a suspend — and reads a gap of more
than `SUSPEND_DETECTION_FACTOR × tick` (30 × 2 s = 60 s) as "the machine was away". It then clears
`last_probe`, `strikes` and `last_heal`: all three are monotonic and all three are stale in the same
direction, so all three are forgotten rather than waited out. The first probe after a wake is therefore
immediate, and a sidecar that healed on its own while the machine was asleep is not condemned by a
count it earned before it.

The threshold is chosen against the product's own apply budget rather than a guess: one command is
allowed up to forty seconds (`WarpEngineHandle::send`'s `RuntimeBusy` contract), so a supervisor tick
that spans an apply can be forty-odd seconds late with nothing wrong. Sixty is past that and far below
any sleep a user would report. A false positive costs one extra probe request; a false negative is the
bug this exists for.

**6. A failed probe is reported through the chain's own event.** `CHAIN_LOG_SIDECAR_RESTARTED` — already
§9's event for "a sidecar was restarted, and here is the reason" — carries `reason = "the tunnel stopped
carrying traffic"`, the verdict, and the strike count. Reusing it rather than adding an event means one
query still finds every restart, and the reason field is what separates a liveness restart from a
spec-hash or epoch one.

## Consequences

* **The worst case after a wake is bounded and stated.** Immediate first probe, then one more strike
  interval, then a re-apply: the tunnel is repaired within about half a minute of the machine coming
  back, and within twenty seconds of a sidecar that goes silent while the machine is awake. The user's
  workaround — switch node and back — is still faster, and still correct; it is now what the product
  does on its own.
* **A heal is still an apply, with everything that implies.** It goes through `apply_runtime`, so it
  recompiles the plan, re-derives the sidecar's port, and reports through the same operation and error
  paths as any other apply. The `SIDECAR_HEAL_COOLDOWN` gate is unchanged and now covers liveness heals
  too, which is what stops a sidecar that cannot be restarted from being restarted in a tight loop.
* **The probe is not free and is not on the draw path.** It runs in the supervisor's own task, with the
  other probes, and nothing the interface does waits for it. A probe that hangs costs the supervisor's
  task up to `PROBE_TIMEOUT` (8 s), never a frame.
* **`mu` is covered by the same loop.** Both sidecar kinds are found by `secrets_from_spec`, both are
  keyed by node id, and both are in the applied plan's connection list. The reported symptom was about
  the Xray-backed kind because that is the one with a WireGuard session; the MASQUE session has the
  same shape and gets the same repair.
* **Not verified live, and recorded as such.** The causal claim rests on the code paths: the
  reproduction needs a stand where a machine is suspended with a live `wgx` primary, which this
  iteration did not have. The two halves that *are* verified without a stand are pinned by tests — the
  suspend threshold (`a_late_tick_is_a_suspend_only_when_it_is_later_than_any_apply_could_be`) and the
  reuse that makes the stop mandatory (`a_running_sidecar_is_reused_only_for_its_own_spec`). The report
  carries the reproduction command and the reason it was not run.
