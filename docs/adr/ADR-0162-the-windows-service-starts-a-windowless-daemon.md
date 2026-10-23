# ADR-0162 — the Windows service starts a windowless daemon, and Windows recovery terminates a verified PID

Status: Accepted
Date: 2026-10-23

## Context

`ADR-0161` made `Install service` work without elevation by registering the daemon from a
user-scoped XML logon task. The registered action was `nekotuid.exe run`. After it shipped, the
reported behaviour was:

```
just run-package
Error: live journalled PID 23376 requires the Windows authenticated helper/process-identity
recovery path; refusing an unsafe kill
```

and, before that, the maintainer could **close the daemon's terminal window** — after which neither
the backend nor the main application would start again. Live evidence (recorded in the iteration-61
working document §10.2) confirmed one failure with two independent halves:

1. **Lifecycle.** `nekotuid.exe` is a console-subsystem executable, and Task Scheduler starts the
   task's action in the logged-on user's interactive session. The interactive session gives a
   console-subsystem program a **console window**. Closing that window delivers `CTRL_CLOSE_EVENT`
   to the process group: the daemon exited with `0xC000013A` (`STATUS_CONTROL_C_EXIT`) while the
   engines it had started — `sing-box.exe` on port `2080` and an `xray.exe` sidecar — kept running,
   holding their listening sockets. Task Scheduler's `<Hidden>` setting hides the *task*, not a
   program's console window, so there was no configuration that removed it.
2. **Recovery.** The next start read the runtime journal, matched `PID 23376` against the recorded
   process-start identity `start:1792748721` — correct, safe, and exactly what the Unix recovery
   arm does — and then reached the Windows arm of `stop_exact_process`, which had **no termination
   path at all**:

   ```rust
   Err(PublicError::new(ErrorCode::RuntimeForeign, format!(
       "live journalled PID {pid} requires the Windows authenticated helper/process-identity
        recovery path; refusing an unsafe kill")))
   ```

   The refusal was the right *safety* decision written as a dead end: one orphaned engine made
   every later start fail closed, forever, with no path that did not require hand-editing the
   runtime directory.

The alternatives for removing the window were measured against the product's constraints before
this decision (the working document §10.5):

| Option | Verdict |
|---|---|
| `<Hidden>true</Hidden>` | hides the task in the UI, not the window |
| S4U principal ("run whether logged on or not") | no longer an `InteractiveToken`; changes the per-user contract |
| `FreeConsole` inside the daemon | needs `unsafe`, which the workspace forbids outright |
| `conhost --headless` wrapper | version-dependent, undocumented |
| VBScript / `powershell -WindowStyle Hidden` launcher | new runtime dependency; the task then tracks a launcher that exits |
| Job object `KILL_ON_JOB_CLOSE` | needs Win32 handles; removes neither the window nor the dead-end recovery |

## Decision

### 1. One daemon body, two entry points

The daemon's body moves from `bins/nekotuid/src/main.rs` into a library target
(`bins/nekotuid/src/lib.rs`) as `run_daemon(addr, announce)`. Two binaries link it:

- **`nekotuid.exe`** — the console binary, unchanged in surface: the CLI (`run`, `service …`), what
  `just dev --daemon` runs, and the interactive path a developer reads a panic from. It announces
  the bound address on stdout.
- **`nekotuid-background.exe`** — `#![cfg_attr(windows, windows_subsystem = "windows")]`. A
  GUI-subsystem executable is never given a console, so the window that killed the daemon cannot
  exist. It announces through the file log only, because a windowless process has no stdout to
  print to. It accepts the same argument list (`run`, `--addr`), so both entry points stay
  interchangeable in a task definition.

The console binary is **not** retired: the macOS `LaunchAgent`, the Linux systemd unit, and every
development flow run a program whose stdout is meaningful, and none of them has a console window.

### 2. The registration points at the windowless binary

`perform(Install)` resolves a **service program**, not merely the daemon: on Windows it is
`nekotuid-background.exe` beside the resolved `nekotuid.exe`, and the install refuses with
`NotFound` — naming the expected path — when the bundle does not carry it. A service registered
without the windowless binary would be a console window again, which is the defect this ADR
removes, so an incomplete bundle fails the install rather than half-working.

`NEKOTUI_DAEMON_EXE` still wins when it is set: it is the explicit "use exactly this program"
contract (`ADR-0018`), and a caller who points it at the console binary has made that decision on
purpose.

### 3. The task comes back a bounded number of times

`<RestartOnFailure><Interval>PT1M</Interval><Count>3</Count></RestartOnFailure>` is added to the
task XML, ahead of `<MultipleInstancesPolicy>` in the Task Scheduler schema's sequence (the
document builder pins the order, because an out-of-order document is rejected rather than
ignored). Three attempts a minute apart cannot loop, and `schtasks /End` — the `service stop` path
— is not a failure, so stopping never triggers a restart.

### 4. `service stop` is idempotent on Windows

`schtasks /End` reports failure both when it could not end a running task and when there was
nothing to end. The second is the state `stop` is asked to reach, and failing there broke the
TUI's engine switch on Windows: switching to the embedded runtime calls `stop()` first, and an
installed-but-not-running service answered with `ERROR: The task is not running`. `stop()` now
returns success when the daemon's own discovery record (`daemon.json`, the same fact the client
uses to choose between a remote daemon and an embedded runtime) says the daemon is not alive.

### 5. Windows recovery terminates a verified PID

`neko-runtime::recovery` implements the Windows arm with the same contract as the Unix arm:

- the recorded identity is re-checked **immediately before** the kill — Unix has a post-signal
  check (`wait_gone_or_same`) that catches a pid that changed owner in between; `taskkill /F` has
  no such second chance, so the question is asked on the kill side of the decision;
- `taskkill /PID <pid> /F` — `/PID` alone, never `/T`, because the journal authorises exactly one
  process and a tree kill would be a wider action than the journal row names;
- `taskkill` is resolved through `%SystemRoot%\System32`, never `PATH`, for the same reason the
  Unix arm names `/bin/kill` absolutely;
- the child is started with `CREATE_NO_WINDOW`, because the recovery may run from the windowless
  daemon, whose console-less process would otherwise give the child a fresh window;
- then the shared bounded wait (`wait_gone_or_same`), then `RuntimeBusy` if the process did not
  stop.

`privileged` does not change the mechanism: Windows has no non-interactive elevation equivalent of
`sudo -n`, so an engine started elevated by the TUN helper cannot be ended from a standard user's
session. That is reported as `PermissionDenied` with a reason — never as a silent success, and
never as `RuntimeForeign`.

## Consequences

- **The reported failure cannot recur.** There is no window to close; a daemon that still dies is
  recovered by identity on the next start; and a daemon that crashes comes back three times before
  giving up.
- **`service stop` on Windows leaves the engines to recovery.** Windows has no signal a daemon can
  handle from a terminated task, so `/End` is a hard stop: the engines are stopped by the *next*
  start's recovery instead of by the daemon's shutdown. On macOS and Linux the service manager
  delivers `SIGTERM` and the daemon stops its own runtime. The asymmetry is documented rather than
  hidden; the recovery arm is what makes it safe.
- **The install needs one more file in the bundle.** `just package-windows`, `package.ps1`,
  `run-package.*`, `install.ps1`, `archive-release.py` and `verify-release-bundle.py` all require
  `nekotuid-background.exe` on Windows, and `scripts/verify-static.py` asserts they agree. A
  bundle from an older staging path fails at package time, not on a user's machine.
- **An already-installed task keeps pointing at the console binary until it is reinstalled.** The
  snapshot reads the registered `<Command>` back out of the task XML, so a registration written by
  an older build is visible in `ServiceSnapshot.program`/`message` instead of silent. Reinstalling
  (the Install service action, or `nekotuid service install`) replaces it; `/F` is a replace.
- **The workspace stays `unsafe_code = "forbid"`.** No Win32 was introduced: the windowlessness
  comes from the PE subsystem, the termination from a system tool, and the identity from the
  `sysinfo` wrapper the tree already trusts.
- **What macOS cannot prove is bounded and written down.** The Windows arms compile for
  `x86_64-pc-windows-msvc` (`cargo check --target`), and the pure task-XML builders are compiled
  and tested on every platform by being gated on `any(windows, test)`. The live assertions — no
  visible window, survives closing every terminal, restart after a kill, recovery of a deliberately
  orphaned engine — are the Windows host's acceptance steps in the iteration report.
