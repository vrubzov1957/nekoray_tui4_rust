# ADR-0163: The windowless daemon exits at session end, and start re-arms the task

Date: 2026-10-23 · Status: accepted · Relates to: ADR-0161, ADR-0162

## Context

Live acceptance of `ADR-0162` on a Windows host surfaced three defects:

1. **Flashing consoles.** While the engine ran on the background service, two console windows
   flashed open/closed every ~3-5 s. The windowless daemon has no console, so every console child
   it starts is *given* one unless `CREATE_NO_WINDOW` is set. The periodic spawner was the TUI's
   five-second router probe reaching the daemon's carrier read, which spawns `wsl.exe`/`docker.exe`;
   the service layer's own `schtasks` spawns (via `run_quiet_with_env`) and Xray config validation
   had the same gap. Embedded mode was unaffected because the TUI owns a console its children
   inherit.
2. **The second engine switch to the background failed** with `schtasks.exe … exit code: 1`. The
   temporary-engine switch had disabled the task (`/Change /DISABLE`), and `schtasks /Run`
   refuses a disabled task.
3. **A `taskkill.exe` loader-error dialog (`0xC0000142`) at every PC shutdown.** The windowless
   daemon can only ever receive `CTRL_LOGOFF_EVENT`/`CTRL_SHUTDOWN_EVENT` — with no console,
   `ctrl_c()` can never be a person. The graceful teardown it then ran spawns console children
   (the WARP sidecar's `terminate()` reached for a bare `taskkill` from `PATH`) into a session
   that is already being torn down; each child fails DLL initialization and Windows announces it
   with a dialog.

## Decision

1. **Windowless children never get a console, and the windowless daemon does not tear down at
   session end.** Every spawn reachable from the daemon carries `CREATE_NO_WINDOW`
   (`run_quiet_with_env` is the choke point; the carrier, WARP-terminate and Xray-validation sites
   set it explicitly; the WARP `taskkill` is also resolved through `%SystemRoot%\System32`, never
   `PATH`). On the shutdown signal the windowless binary exits without `stop_runtime`: logoff and
   shutdown terminate every process in the session anyway, and the aftermath is exactly what the
   identity-checked journal recovery at the next start (`ADR-0162`) exists for. The console binary
   keeps the graceful stop — its `ctrl_c` is a person in a terminal.
2. **`service start` re-arms the task.** On Windows, `start()` runs `schtasks /Change /ENABLE`
   (best effort) before `/Run`. This is the Windows spelling of what the macOS arm already does
   (`bootstrap` re-registers the job `bootout` removed): "start the background daemon" and
   "re-enable its registration" are the same sentence on both platforms.

## Alternatives considered

| Alternative | Why not |
| --- | --- |
| Suppress the `0xC0000142` dialog per child (`SetErrorMode`) | Requires Win32 FFI; the workspace forbids `unsafe` outright. Removing the spawn is the honest fix — the dialog is a symptom. |
| Distinguish `CTRL_LOGOFF` from `CTRL_C` with a raw handler | Same `unsafe` wall; tokio's `ctrl_c` folds them. The `Announce::Stdout`/`LogOnly` split already separates the two processes' realities. |
| Let the TUI re-enable the task instead of `start()` | Splits one decision across two layers; every future caller of `start()` would inherit the trap. |
| Skip `CREATE_NO_WINDOW` where output is piped | The flag is not about output (that is already piped); it is about the loader allocating a console — which happens regardless of stdio. |

## Consequences

- A shutdown with the engine on the background service is silent: no dialog, no window.
- The daemon's journal survives a logoff; the next start recovers the (already dead) engines and
  stale files by identity — a path that has existed since `ADR-0162` and is now the *ordinary*
  session-end path for the windowless binary.
- Switching background → temporary → background works repeatedly: the temporary switch's
  `/DISABLE` no longer poisons the next `/Run`.
- The five-second router probe still spawns `wsl.exe`/`docker.exe` on the read path; the cadence
  is unchanged by design, only its visibility is gone.
