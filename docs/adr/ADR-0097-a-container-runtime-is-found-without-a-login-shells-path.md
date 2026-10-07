# ADR-0097 — a container runtime is found without a login shell's `PATH`

**Status:** Accepted
**Date:** 2026-10-07
**Introduced by:** iteration 34 follow-up. The user reported that with the engine in **Background (service)**
mode, pressing `z` wrote `no container runtime - run 'just zapret-ctr-doctor' to see what to install`, while
the same installation in **Temporary (embedded)** mode reported the exit ready — and that the Zapret group's
strategies could not be shown at all, because arming is what makes them reachable and arming is what the
refusal blocked.
**Rules invoked:** §25 (no optimistic reporting), §22 п.26 (an unconfirmed thing is marked explicitly),
ADR-0041 (the exit is a container), ADR-0018 (a stable daemon entrypoint), ADR-0057 (a child of the TUI never
inherits the terminal), ADR-0095 (a verdict needs a reference).

---

## Context

`ZapretService::arm` reads `exit_status()`, which begins with `Carrier::detect`. `detect` ran
`Command::new("docker")` — a bare name, resolved by the operating system against `PATH`. That is correct for
the TUI, which inherits the shell that started it. It is not correct for the daemon.

`install` writes `~/Library/LaunchAgents/app.nekotui.nekotuid.plist` with **no `EnvironmentVariables` key at
all**, so launchd starts the daemon with its own default environment, whose `PATH` is
`/usr/bin:/bin:/usr/sbin:/sbin`. `docker` is installed at `/usr/local/bin/docker` (Homebrew on Intel; Docker
Desktop's own symlink lands there too). The daemon therefore cannot see the runtime the TUI can.

### What was measured

One staged binary, two environments, the same machine:

```
$ env -i HOME=$HOME USER=$USER PATH=/usr/bin:/bin  dist/darwin-arm64/nekotui zapret exit status
runtime  none — this machine cannot start an exit yet
         this machine has no container runtime for a zapret exit; the ecosystem tier installs one:
           just zapret-ctr-carrier    on Windows, start a native dockerd inside WSL2 (Docker Desktop cannot desync)
           just zapret-ctr-doctor     what this machine can do, and what to install if it cannot
           just zapret-ctr-setup      check the carrier, build the exit image, convert the strategy corpus
         then nekotui owns the exits:  nekotui zapret exit up <strategy>

$ dist/darwin-arm64/nekotui zapret exit status
runtime  docker · daemon answering · image nekotui-zapret-exit:latest (built)
advice   the container exit is ready on docker — `nekotui zapret exit up <strategy>`
```

The first block is the modal the user saw, verbatim. The daemon was not broken, the image was built, and the
daemon answered; the process simply could not spell the name of the program it needed.

### Why this is a resolution problem and not a service problem

The refusal is `Carrier::detect`'s, and it is reached identically by `exit status`, `arm`, `exit up` and the
DNS resolver's engine — `crates/neko-control/src/dns.rs` calls the same constructor. So one spelling decides
every container the product can start, and the fix belongs at that spelling rather than in the service
definition.

## Decision

1. **`Carrier::detect` tries the bare name first, then absolute candidates from a fixed prefix list.**
   `runtime_candidates(cli)` yields `cli` and then `<dir>/<cli>` for every directory in `RUNTIME_DIRS` plus the
   per-user prefixes under `$HOME` that actually hold an executable. Every candidate is tried, not only the
   first that exists, because "installed" and "answers" are different questions — a stale shim on `PATH` that
   fails to run must not hide the real one a prefix over, which is the shape a half-finished Docker Desktop
   upgrade leaves behind.

2. **The fallback is a fallback.** The bare name is first and is never dropped, so a machine with two runtimes
   still gets the one its `PATH` names, and an interactive run behaves exactly as it did. The absolute
   candidates are reached only when the bare name did not answer.

3. **`NEKOTUI_CTR_RUNTIME` is searched the same way.** Resolving a *named* runtime through the prefix list is
   not falling back to another runtime — it is the same one, found without a `PATH` — so the named runtime is
   tried exactly like the default pair.

4. **A name that already holds a path separator is taken as given** and returned alone. A caller who spelled a
   path meant that path, and searching for it by name would run a different program than the one they named.

5. **`Carrier` gains `program`; `cli` stays the display name.** `invocation` spawns `program`, while every
   refusal and every error still says `docker`. Resolving inside `invocation` instead would make every argv
   assertion in the module depend on whether the test machine happens to have a runtime installed.

6. **`is_executable` checks the mode bits, not only the file type.** A runtime unpacked from a tarball can land
   without `+x`, and spawning it fails with `EACCES` — a second, more confusing spelling of "not found" that
   would send a user looking for the wrong problem.

7. **The prefix list is absolute and ordered by likelihood rather than read from the environment.** The daemon
   has no login shell to read a `PATH` from; see the rejected alternative below.

### Rejected alternatives

* **Write the user's `PATH` into the plist as `EnvironmentVariables`.** It freezes the environment at install
  time and goes stale the first time the user changes their shell, and it copies the whole of a personal `PATH`
  into a world-readable file. The stale `com.nekotui.daemon.plist` left in `~/Library/LaunchAgents` by an
  earlier checkout is a 1500-character demonstration of exactly this shape.
* **Write a canonical minimal `PATH` into the plist instead.** A second source of truth for the same list, on
  one platform only, and it fixes nothing for a systemd user unit or a Task Scheduler task — the two other
  launchers this product installs.
* **`which docker` through a shell.** It puts a shell in the spawn path, which `ADR-0057` exists to keep out,
  and it re-introduces the very dependency being removed.
* **Hardcode `/usr/local/bin/docker`.** Wrong on Apple Silicon Homebrew (`/opt/homebrew/bin`), wrong on a
  distribution that uses `/usr/bin`, and wrong for a rootless install.
* **Make the daemon report a different refusal so the message is less alarming.** The message was already
  correct and already actionable; the machine really could not start an exit from that process. Changing the
  text would have hidden a working installation.

## Consequences

* **The daemon can serve exits.** Measured with the fix under the same minimal `PATH`: `runtime docker · daemon
  answering · image nekotui-zapret-exit:latest (built)`.
* **The zapret tier survives the engine switch.** Arming no longer depends on which launcher owns the process,
  so the strategies are reachable in Background mode and the `z` refusal is gone.
* **The prefix list is a maintenance surface.** A runtime installed somewhere none of these directories covers
  is still found when `PATH` names it — the interactive case, and the common one — but a daemon-only install in
  an unusual prefix needs the list extended. `RUNTIME_DIRS` is where that happens, and the per-user entries are
  derived from `$HOME` rather than listed.
* **The resolution is testable without a container runtime.** The tests assert the *shape* of the answer — the
  bare name first, every fallback absolute and executable, a spelled path taken as given, an unexecutable file
  rejected — because which prefixes exist is the machine's business and a test that demanded
  `/usr/local/bin/docker` would fail on a runner that has it in `/usr/bin`.
* **This ADR needs no image rebuild and no migration.** It is a host-side resolution change; the container is
  untouched.
