# ADR-0033: The raw tier belongs to the runtime that owns it — embedded by default, an installed service only when asked

Status: Accepted
Date: 2026-09-28

Amends: ADR-0029 (the macOS daemon), ADR-0031 decision 3 (the installer does not install the jobs)

## Context

ADR-0029 decided that on macOS the raw tier runs as a **system LaunchDaemon** owned by launchd, and
ADR-0031 decision 3 moved its installation from the installer to the first `Enable` because a daemon
cannot start without a strategy. Both are internally coherent, and the shape they produce is a
rooted packet interceptor that

* has `RunAtLoad true` and `KeepAlive{SuccessfulExit:false}` in its plist, so it comes back across
  sessions and boot;
* has `--strategy nekotui-active` baked into the plist, so a restart resumes the last strategy;
* is accompanied by a second job (`…zapretd.guard`) that runs `zapretd guard` every 5 s to flush the
  pf anchor when no daemon owns it.

That is the correct shape for exactly one requirement — *the raw tier must be up while no TUI runs* —
and it was never chosen against the alternative. Four failures followed from it, all measured against
the code rather than reasoned about:

1. **`stop` from a fresh process never reached the daemon.** `coordinator.rs`'s `Command::ZapretStop`
   read `match zapret.as_mut() { Some(slot) => slot.stop().await, None => Ok(()) }`. `zapret` is
   `Option<ZapretEngineSlot<HostEngine>>`, an **in-memory, per-process** value. `just zapret-dev-stop`
   spawns a brand-new runtime, so the slot was `None`, the arm returned `Ok(())`, and **no `stop` was
   ever sent on the control socket**. `ZapretdEngine::stop_inner`'s doc comment promises "always sent,
   even when `active` is `None`" — that promise only holds once a slot has been built, which the stop
   path never does. This is the direct cause of the user's "just zapret-stop не помогает".
2. **The job was never removed.** `neko_platform::zapret_daemon::uninstall_steps` existed, was
   tested, and had **no production caller at all** — only tests and docs referenced it.
   `ensure_daemon` calls `install_steps` + `bootstrap_steps`; nothing called the reverse. So the
   daemon, its five-second guard, and its baked-in strategy survived every stop.
3. **The TUN exclusion read the wrong liveness.** Both sides of the check
   (`plane.health.is_alive()` and `tun.is_some()`) are per-process. Because the daemon outlives the
   process, a *fresh* TUI saw `plane = idle` while the daemon was really steering, and enabling TUN
   proceeded on top of it.
4. **The default was a persistent rooted packet filter.** A user who merely wanted to look at the
   feature got a system service that restarts at boot, with no action that removed it.

The user's requirement is the opposite of the fourth point, and it is the requirement that decides
the rest:

> по умолчанию никакой демон не ставится … если TUI закроется, он тоже должен закрыться; никаких
> автозапусков после перезапуска машины; но когда в интерфейсе жмём "установить сервис" —
> устанавливается и nekotuid, и zapretd.

The user also supplied the fact that makes a single model possible: **`zapret-for-mac`'s daemon is a
macOS-only artifact.** On Linux and Windows this product does not use it at all; it drives the raw
tier binaries directly (`nfqws` with an nftables capture rule; `winws.exe` with WinDivert), and those
are already children of whatever `RuntimeManager` is running. Only macOS made the engine independent
of its owner.

## Decision 1 — placement is explicit and defaults to embedded

The ownership rule is one sentence:

> **The raw tier is owned by the process that owns the runtime.** Embedded ⇒ the TUI. Service ⇒
> `nekotuid`.

It is expressed as `ZapretPlacement::{Embed, Service}` in `neko-runtime`, threaded
`RuntimeManager::spawn` → `HostEngine::new` → `ZapretdEngine`, and it is chosen by the caller rather
than by a global:

| Caller | Placement | Why |
|---|---|---|
| the TUI's embedded runtime (`nekotui` TUI mode) | `Embed` | the process that owns the runtime is the process the user closes |
| `nekotui zapret …` CLI | `Embed`, except `--no-wait` | a one-shot command owns its engine for exactly as long as it runs |
| `nekotui zapret … --no-wait` | `Service` | `--no-wait` means "leave the engine running after this command exits", and only an installed service survives the command |
| `nekotuid` | `Service` | the daemon *is* the process that owns the runtime, and it is expected to outlive a TUI |

On Linux and Windows the value is **accepted and ignored**, because the engine is already a child of
the runtime there. This is deliberate: the enum describes a question that only macOS asks, and the
alternative — a `#[cfg(target_os)]`-shaped API — would make the other two platforms carry a branch
they do not have.

## Decision 2 — embedded mode is the macOS TUN sidecar's shape, not a new elevation mechanism

macOS already runs one privileged, runtime-owned child: the TUN sidecar, spawned through
`elevation.rs::tun_command` as `sudo -n -- …` with `process_privileged: true`, authorized once by
`authorize_macos_sudo`. The raw tier's embedded mode reuses exactly that shape
(`elevation::zapretd_foreground_command`):

* `zapretd --foreground`, so upstream runs as an ordinary child (upstream requires root for real
  interception — `main.go` `exitNotRoot` — and `--foreground` is its supported way to be a child);
* **app-owned** locations: `--data` under `AppPaths::zapret_embed_dir()`, the control socket under
  `AppPaths::zapret_embed_socket()`, and the pf anchor `nekotui-zapret-embed` — never
  `/Library/...` or `/var/run/...`;
* the `Child` is owned by the engine, and `stop` sends the socket `stop` and then reaps it through
  `recovery::privileged_kill_command`;
* no launchd job is written, so there is nothing to autostart and nothing to uninstall.

The alternative — a new elevated long-lived helper with its own IPC — was rejected because the TUN
sidecar already demonstrates that an elevated, runtime-owned, reaped-on-exit child works here, and a
second mechanism would be two things to keep correct. This also means **no new elevation primitive**
was needed, which is the property that made this change landable at all.

## Decision 3 — service mode stays the root LaunchDaemon, and that is forced rather than preferred

The tempting simplification — "embed everywhere, no daemon at all, `nekotuid` owns it" — is wrong on
macOS, and it is worth recording *why* so it is not re-proposed:

* `zapretd` requires root (pf anchor + divert socket + BPF).
* `nekotuid` is a **user** agent. It cannot request an interactive authorization, and it cannot
  become root.
* Therefore a headless daemon-owned `zapretd` is impossible: there is no way to have the raw tier up
  while no TUI runs other than a root-owned launchd job.

So the two placements are not two flavours of the same thing on macOS; they are the two real
answers to "who is alive, and can that process be root?" Linux and Windows have no such constraint,
which is why they need no daemon at all.

## Decision 4 — "stop" means stop everywhere it can mean something, and uninstall means uninstall

Three changes, all of them the same decision — *a stop that leaves the interceptor one restart away
is not a stop*:

* `Command::ZapretStop` no longer treats "this process has no in-memory slot" as "there is nothing to
  stop". It builds the ephemeral path and sends `stop` on the control socket
  (`stop_orphan_daemon`), so `nekotui zapret stop` works from a fresh process. The in-memory slot is
  a cache, not the source of truth about whether the daemon is steering.
* A new `Command::ZapretTeardown` → `RuntimeHandle::zapret_teardown` → `ZapretService::teardown`
  additionally runs `zapret_daemon::uninstall_steps` — booting both jobs out and removing both
  plists. This is the first production caller that function has ever had.
* `nekotui zapret stop` uses the teardown.

The split matters: `stop` is "the datapath is down", `teardown` is "and the thing that could bring it
back is gone". A stop that also uninstalls would be wrong for a user who wants the service to stay
installed between sessions.

## Decision 5 — "Install service" installs `nekotuid` and, on macOS, the zapretd jobs — and the job is bootstrapped lazily

The user asked for the two to be installed together, and the write/load split that ADR-0031 decision
3 established is exactly what makes that honest. `zapretd`'s `Daemon.Run` loads its active strategy
**before** it binds the control socket and exits on a load error, so a job bootstrapped at
service-install time — when no strategy document exists — cannot come up, and launchd restarts it in
a throttle loop with no socket to talk to.

So "install both" is: install `nekotuid`, and render/write the zapretd plists now, and bootstrap the
job on the first daemon-mode enable (which is when a strategy first exists). The installer cannot
duplicate this plan without also inventing a strategy document.

This is implemented as `AppService::service_action(Install)` → `RuntimeHandle::zapret_install_jobs`
→ `ZapretdEngine::install_jobs`, whose plan is a separate function (`job_install_steps`) so that
"what would this authorize?" is answerable **without authorizing**: an engine whose plists are
already current, and an embed engine, both return an empty plan and spend nothing. A failure is
folded into `ServiceSnapshot.message` rather than raised, because the service *is* installed and
refusing the whole operation over an optional engine (ADR-0031 decision 1 makes it optional) would
hide the half that worked.

## Consequences

* **ADR-0029 is amended, not deleted.** Its premise (root is required, launchd is how a root
  interceptor outlives a session) stands; what changes is that it is no longer the *default*, and it
  is now entered by an explicit user action rather than by the first `Enable`.
* **The failure in the first root-cause list disappears by construction.** In embed mode, quitting
  the TUI ends the process that owns the child, so there is no daemon left steering and nothing to
  uninstall. In service mode, the explicit teardown is the only exit path that leaves nothing behind
  — and `status` is where the user can see which mode they are in.
* **The guard job belongs to service mode only.** With no job installed, the five-second `guard`
  process has nothing to guard; it stays a service-mode safety net
  (`docs/zapret-dev-runbook.md`, upstream `docs/known-issues.md` §2.5).
* **A `SIGKILL`ed embed owner can orphan the child.** macOS has no `PR_SET_PDEATHSIG`, and a
  process killed with `SIGKILL` runs no drop handler, so an embedded `zapretd` can survive with its
  pf rules loaded. Linux is covered by `PR_SET_PDEATHSIG` and Windows by job objects. The answer
  taken is **a one-shot `zapretd guard` at embed start** — upstream's own dead-man's switch, run on
  the sudo lease the spawn was already buying, and best effort because it can only ever improve on
  the state we found. Embed mode cannot have the periodic guard *job*: a launchd job is precisely
  what embed refuses by construction, so the service keeps the periodic job and embed keeps the
  one-shot. What remains uncovered is the **live** orphan — an instance still holding the lock, which
  upstream's `guard` deliberately does not disturb. That case is reported rather than masked: the
  child's stderr is drained for its whole life and folded into the bring-up error, so the failure
  says "another instance is running (pid N)" instead of timing out on a socket.
* The **wedge watchdog** that D4 pairs with embed teardown (stop the engine when the datapath has
  stayed `!running` for a bounded number of consecutive polls on the coordinator's 500 ms tick) is
  **not delivered by this ADR** and is not yet built; it is recorded as D4 in
  `docs/architecture/zapret-embed-tui-work-notes.md` so it cannot be forgotten.
* **The macOS spawn/reap path is code-complete but unexecuted.** It needs one privileged run on a
  real machine. Everything off macOS is a no-op: `ZapretPlacement` changes no Linux or Windows
  behaviour by construction, which is the property the cross-platform table exists to state.
* The remaining wiring — "Install service" covering both agents, `status` reporting embed vs
  service, the orphan guard — **is built**: `service_action(Install)` writes the job definitions
  through `ZapretdEngine::install_jobs`, `status` reports a `placement` line (service / embedded /
  none), and embed start flushes an orphaned anchor. What is still *open* is the wedge watchdog
  above, the virtual `Zapret` group (ADR-0035), and **one privileged run on a real machine** — the
  macOS spawn/reap/install path is code-complete and unexecuted here.

## References

* `docs/architecture/zapret-embed-tui-work-notes.md` — root causes RC-1…RC-4, §2.5 (the
  cross-platform lifecycle table), D1, D4, slice S1/S3.
* `docs/architecture/zapret-open-work.md` — the measured findings on the raw tier.
* `docs/zapret-dev-runbook.md` — the developer procedure; `--no-wait` is documented there.
* ADR-0029 (the macOS daemon — amended here), ADR-0030 (the TUN exclusion), ADR-0031 (engine
  delivery, the header control, and why the installer does not bootstrap the job).
