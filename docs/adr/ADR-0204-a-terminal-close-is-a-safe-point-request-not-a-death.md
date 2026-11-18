# ADR-0204 — a terminal close is a request handled at a safe point, and a backend handoff is never abandoned

**Status:** Accepted (iteration 74).
**Date:** 2026-11-18
**Related:** `ADR-0007` (per-user daemon), `ADR-0118` (the sidecar's OS-chosen port), `ADR-0158`
(the console reader), `ADR-0202` (control files beside the data), handbook §5.1 (startup order).

---

## Context

**The report.** Closing the terminal while the TUI was attached to the daemon backend lost access to
the backend and dropped its connections. On the next start, `zapret` could not be started: a red
line advised `colima start` although Colima was running, and ports were reported as taken by other
processes. The daemon had been up since 13 November.

**What the uniform log and launchd still show.** At **06:55:03.868** launchd logged

```
booting out service: caller = launchctl <- nekotui[57162] <- just[57140] <- zsh <- nexus-terminal
```

and removed the daemon (pid 18765). The plist was re-registered at 06:55:14 and a new daemon was
spawned at 06:55:27. The `launchctl print` counters still read `runs = 2` and
`last terminating signal = Terminated: 15`. The file logs rotate at 10 MB and no longer reach the
00:00–07:00 window; the unified log is the source that survives.

**Why the TUI could do that.** A backend switch is two steps in `main`: stop/uninstall the daemon,
then create the embedded owner. The second step is the only window in which nothing owns the
installation. `nekotui` installed **no** signal handler, so a terminal close (`SIGHUP`) killed it at
an arbitrary instruction — measured in that window, the process could die after the daemon was
stopped and before the embedded owner existed. The daemon was then not merely unreachable: it was
unregistered.

**Why a leaked embedded owner made the rest worse.** `AppService` spawns two infinite supervisors
that clone the service. Dropping the client handle therefore does not drop the service; the engines
it started keep their loopback ports, and the next start reports `PortBusy`. The `zapret` advice was
the carrier's own text (`the {runtime} daemon is not answering — start it (macOS: colima start)`), a
read reporting a stale carrier socket — not a fault in Colima.

## Decision

**1. A termination signal is a flag, read at a safe point.** On Unix, `SIGHUP` and `SIGTERM` are
installed once in `neko_tui::run`; the handler sets an `AtomicBool` and returns. The render loop
checks it at the top of every iteration, where no keystroke is being processed and no transaction is
half-applied by this thread. The gesture already in progress finishes; the process does not die at an
arbitrary instruction. Windows is unchanged in this release: a console close cannot be turned into a
callback without `unsafe`, which the workspace forbids.

**2. What the exit does depends on who owns the backend, and only that.**
`TerminationExit` is a pure function of `BackendMode`: **embedded** stops its own runtime (so its
engines and their ports go away), **daemon** sends the backend **nothing**. An ordinary quit never
stops, unregisters or reconfigures the service. The service action belongs to the explicit
"switch engine"/"remove service" gesture, not to leaving the interface.

**3. A failed embedded handoff restores the service.** After the daemon is stopped, if the embedded
owner cannot be created within the handoff budget, `main` re-installs and starts the background
service before returning the error. The installation is never left with no owner. The error text says
which half failed, and says that the background service was restored.

**4. Embedded ownership is released before any transition.** The `OwnerLock` is dropped before the
next backend is created (the single-owner rule), and that ordering is kept as one path for daemon,
embedded and remote.

## Alternatives

- **Ignore `SIGHUP` and let the terminal close be a `SIGKILL`.** It hides the handoff window only for
  the cases that do not use `kill`; the window remains for `SIGTERM`, and the process can still leave
  an embedded runtime behind. Rejected.
- **Run signal cleanup in the handler.** The handler may only set a flag: a backend call from a
  signal context is not async-signal-safe, and the whole point is to run the call where the state is
  consistent. Rejected.
- **Always stop the runtime on exit, embedded or daemon.** That is the reported incident in the
  daemon case: the daemon belongs to another process and outlives the client by design. Rejected.
- **Never stop an embedded runtime and rely on journal recovery.** Recovery cannot free the ports a
  leaked engine still holds, which is the `PortBusy` state the next start reports. Rejected.
- **A shell wrapper that restarts the daemon after the TUI exits.** It treats the symptom, covers
  only the entry points the wrapper knows, and cannot know whether the daemon was deliberately
  stopped for a handoff. Rejected.

## Consequences

- Closing the terminal with a daemon backend leaves the daemon, its connections and its
  registration untouched.
- Closing the terminal with an embedded backend stops the runtime before leaving, so the next start
  does not find ports held by an orphan.
- A handoff that fails restores the previous backend instead of leaving the installation ownerless.
- The TUI's only new dependency is `tracing`, for the two lines that explain the exit path once the
  screen is gone.
