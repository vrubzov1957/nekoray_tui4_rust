# ADR-0183 — a cold boot finds the carrier it was set up with

**Status:** Accepted (iteration 68).
**Date:** 2026-11-10
**Related:** `ADR-0165` (the product starts the carrier, reads do not), `ADR-0180` (the carrier that
forwards outranks the one that answers), `ADR-0166` (a start restores what the daemon last saw),
`docs/working/nekotui-rs-iteration-68-working.md` §5.5.

---

## Context

**The observation that started this.** After a reboot with `start_nekotui_sticky.cmd`, the interface
opened, showed nothing connected, and a restore began a few seconds later and finished correctly. The
question was whether the restore was the daemon's own or a side effect of opening the interface. It is
the daemon's own, and the logs say so to the second:

| Moment (local) | Event |
|---|---|
| 18:57:55 | the machine boots |
| 18:58:13 | `nekotuid-background.exe` starts — the ONLOGON task, no environment |
| 19:00:05 | `layer.restore_started auto=true` — the daemon's startup restore |
| 19:00:06 | `nekotui.exe` starts — the interface |

So `NEKOTUI_RESTORE=full` does exactly what it promises without anyone opening a TUI. What the same
logs then showed is a **second** defect: at 19:02:11 the restore finished `zapret=1`, but the exit had
been created on **Docker Desktop**, and YouTube through it answered `000`. The restore was complete
and the desync was dead, with only a `WARN` to say so.

**Three separate reasons, all on the Windows path.**

1. `ensure_wsl_daemon` built its candidate list from `NEKOTUI_CTR_WSL_DISTRO` and from the
   **running** WSL distributions. On a cold boot nothing is running, and a Task Scheduler action
   carries no environment (`ADR-0166` made the same observation about the restore policy), so the
   list was empty and no native daemon was even attempted — Docker Desktop answered, and that is the
   carrier `ADR-0180` exists to avoid.
2. The bootstrap script was passed as an **argument** to `wsl.exe`, which re-parses the Windows
   command line on the Linux side. Measured: the arriving script had lost `i=0`
   (`sh: 7: [: Illegal number:`), so the wait loop could not run.
3. Even when the script did run, it backgrounded `dockerd` and exited immediately. WSL tears the
   distribution's session down when its last client leaves, and a `dockerd` that has not finished
   initialising dies with it: empty log, no socket, no process, every time — from the windowless
   daemon. The same script run from an interactive console worked, which is why the ecosystem script
   never saw this.
4. The startup carrier wait was `[0, 5, 15, 30, 45]` seconds of sleep — about 95 s. On a reboot the
   first `wsl` call of the boot can spend most of a minute in WSL service start-up, so the early
   passes answer "nothing yet" for reasons that say nothing about the machine.

## Decision

**A cold boot asks the machine one narrow question — which distribution is the default — and the
bootstrap keeps its session up until the daemon answers.**

* `ensure_wsl_daemon` keeps its order (environment first, then the running distributions) and adds
  **one** last candidate: the distribution `wsl -l -v` marks with `*`. It is tried only after the
  known candidates failed, is never Docker Desktop's own, and is a single start — not an enumeration
  of every installed distribution, which would boot Rancher, podman-machine and whatever else the
  user has (the reason `scripts/zapret-ctr.ps1` asks only about running ones).
* The bootstrap is delivered on **standard input** (`sh -s`), because a multi-line script has nothing
  to lose there, and it **polls the socket for up to twenty seconds before exiting**. The wait is
  what keeps the session — and therefore the initialising daemon — alive; the caller's own poll still
  decides whether the daemon came up.
* The startup carrier schedule gains `60` and `90` seconds, so a login-time restore waits about
  245 s of sleeps for a cold machine before it gives up.

## Consequences

* After a reboot, with no environment and nothing running, the restore starts the native `dockerd`
  in the default distribution and lands the exit on the carrier that forwards. Measured twice on the
  reference machine: with Ubuntu running (only the daemon was started) and with every distribution
  stopped (both discovery and bootstrap ran), YouTube 200 / `i.ytimg` 404 both times.
* The fallback remains: a machine that genuinely cannot start a native daemon still gets its exits
  on Docker Desktop, with the warning that the desync cannot reach the wire. That is now the last
  resort it was meant to be, not the ordinary path after a restart.
* **A distribution that is not the default** is still found only when something runs there or when
  `NEKOTUI_CTR_WSL_DISTRO` names it. Persisting the ecosystem's choice (configuration, as the
  restore policy is persisted) is the obvious next step if a machine ever needs it; it was not done
  here because the default distribution is what every measured machine uses and a configuration
  field is a wider change than this iteration's remit.
