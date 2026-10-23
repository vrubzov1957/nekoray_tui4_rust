# Iteration 61 - a per-user Windows daemon is installed without elevation

Living document for iteration 61. Started from `HEAD` `7539b80` ("Merge pull request #5 from
vrubzov1957/feat/interface-lan-stabilize-20261023") on branch
`fix/windows-service-install-20261023`. The working tree was clean.

> **REOPENED 2026-10-23 (follow-up after `05c8b0f`).** The XML registration fixed the elevation
> failure, but the accepted install path still starts `nekotuid.exe run` as an **interactive console
> process**. Task Scheduler therefore gives the daemon a visible terminal window. Closing that window
> kills the daemon with `STATUS_CONTROL_C_EXIT`, leaves its `sing-box`/`xray` children orphaned, and
> the stale runtime journal then makes `just run-package` refuse to start with
> `live journalled PID 23376 requires the Windows authenticated helper/process-identity recovery
> path`. **Section 10 is the authoritative continuation log**; sections 1-9 describe the earlier,
> now-incomplete state. Do not treat R3/live acceptance as final until section 10 is closed.

> **Numbering.** Completed reports end at **60**, so this work is **61**. The next free ADR number is
> **0161**; it is written in this iteration.

## 1. The assignment

The maintainer reported, verbatim in substance:

> After `just run-package`, installing the service fails with
> `C:\Windows\System32\schtasks.exe command failed with exit code: 1` and
> `ERROR: Access is denied.` Fix Windows service installation.

This is the TUI's **Install service** action (and the equivalent `nekotuid service install`), not a
failure of the packaged launcher. `just run-package` clears `NEKOTUI_HOME` / `NEKOTUI_DAEMON_EXE`
and starts `dist\windows-amd64\nekotui.exe`; the daemon it resolves is the sibling
`dist\windows-amd64\nekotuid.exe`, which exists. The refusal arrives from Task Scheduler.

## 2. What the code did

`crates/neko-platform/src/service.rs` registered the daemon with:

```
schtasks /Create /F /SC ONLOGON /RL LIMITED /TN NekoTUI\nekotuid
         /TR "\"<absolute nekotuid.exe>\" run"
```

`perform(Install)` then called `set_autostart(true)` (`schtasks /Enable`). On any error it called
`uninstall()`, so the reported error could have come from either `/Create` or `/Enable`. The task name
in every arm is `NekoTUI\nekotuid`.

## 3. Reproduction and root cause

The machine used for the reproduction is a normal, **non-elevated** Windows 11 session
(`whoami` = `desktop-id36kcf\user`, `net session` denied). The commands were run with temporary task
names and every created task was deleted afterwards.

| Invocation | Result |
|---|---|
| `schtasks /Create /SC ONCE /ST 23:59 /TN <root> /TR cmd` | **exit 0** |
| `schtasks /Create /SC DAILY /ST 23:59 /TN <root> /TR cmd` | **exit 0** |
| `schtasks /Create /SC ONLOGON /TN <root> /TR cmd` | **exit 1, Access is denied** |
| `schtasks /Create /SC ONLOGON /RU <user> /TN <root> /TR cmd` | **exit 1, Access is denied** |
| `schtasks /Create /SC ONLOGON /IT /TN <root> /TR cmd` | **exit 1, Access is denied** |
| `schtasks /Create /SC ONLOGON /RL LIMITED /RU <domain\user> /TN <folder>\nekotuid /TR cmd` | **exit 1, Access is denied** |
| `Register-ScheduledTask` with `New-ScheduledTaskTrigger -AtLogOn -User <user>` | **succeeds** |
| `schtasks /Create /XML <user-scoped logon XML> /TN <folder>\nekotuid` | **succeeds** |
| `schtasks /Change /TN <task> /DISABLE`, then `/ENABLE` | **succeeds** |
| `schtasks /Enable /TN <task>` | **exit 1, Invalid argument/option** |
| `schtasks /Run`, `/End`, `/Query /XML`, `/Delete` on that task | **succeeds** |

The failing part is the **`ONLOGON` trigger form**, not the folder and not the `/RL LIMITED`
principal. `schtasks /SC ONLOGON` builds an *unscoped* logon trigger, and Task Scheduler requires
administrator rights for it on this machine. Adding `/RU` or `/IT` does not narrow the trigger;
`/SC ONCE` and `/SC DAILY` prove that ordinary task creation in the root folder is allowed.

The product's contract is the opposite of an elevated service: `ADR-0007` and the implementation
handbook §12.6 require a **LogonTrigger for the current user** with a **limited interactive token**.
The installation path therefore has to use the user-scoped spelling. The Task Scheduler API accepts
that spelling without elevation when it is expressed in the task XML; `schtasks`'s `ONLOGON` keyword
does not.

The folder is not the problem. `schtasks /Create /XML ... /TN NekoTUI\nekotuid` creates the
`NekoTUI` folder automatically when it is absent, and every later operation on the task works from
the same non-elevated session.

A second, latent bug surfaced as soon as `/Create` started succeeding. `set_autostart` called
`schtasks /Enable` / `schtasks /Disable`; those are **not top-level verbs**. Task Scheduler answers
`Invalid argument/option - '/Enable'`, `perform(Install)` treats that as a failed enable and calls
`uninstall()`, and the task that had just been created is removed again. The correct spelling is
`schtasks /Change /TN <name> /ENABLE|/DISABLE`, which succeeds on the user-owned task.

A third bug was in the read-back, not the write. `autostart_enabled()` looked for the literal
`<Enabled>true</Enabled>` in `schtasks /Query /XML`. `<Enabled>` is optional in the Task Scheduler
schema and defaults to true; an enabled task is written **without** the element, while a disabled
task is written with `<Enabled>false</Enabled>`. The predicate now treats an absent element as
enabled and only `<Enabled>false</Enabled>` as disarmed.

## 4. Decision

Register the Windows daemon from a UTF-16 task-XML definition instead of `/SC ONLOGON`:

```
schtasks /Create /F /TN NekoTUI\nekotuid /XML <temporary task.xml>
```

The XML carries:

- a `<LogonTrigger>` whose `<UserId>` is `%USERDOMAIN%\%USERNAME%`;
- a `<Principal>` with the same `<UserId>`, `<LogonType>InteractiveToken</LogonType>` and
  `<RunLevel>LeastPrivilege</RunLevel>`;
- the absolute `nekotuid.exe` in `<Command>` and `run` in `<Arguments>`;
- daemon settings: ignore a second instance, do not stop on battery, no execution time limit.

The task name, and therefore `status` / `start` / `stop` / `uninstall` / `set_autostart`, stay
unchanged. Autostart is toggled with the valid `schtasks /Change /TN NekoTUI\nekotuid
/ENABLE|/DISABLE` form, not the nonexistent top-level `/Enable` / `/Disable` verbs, and the read-back
treats an absent `<Enabled>` as the schema's `true` default. The XML is written by Rust and removed
after `schtasks` returns; PowerShell remains a non-dependency.

The full decision is `ADR-0161`.

## 5. Code map

| File | Responsibility |
|---|---|
| `crates/neko-platform/src/service.rs` | Windows install path, task XML builder, task-name constant, tests |
| `docs/adr/ADR-0161-a-windows-logon-task-is-registered-from-xml.md` | decision and evidence |
| `packaging/windows/README.md` | operator-facing note on the daemon's registration |
| `docs/architecture/implementation-foundation-handbook-v1.md` | §12.6 wording aligned with the XML registration |
| `CHANGELOG.md` | iteration entry |
| `docs/iteration_reports/nekotui-rs-iteration-61-report.md` | report and acceptance evidence |

## 6. Roadmap

1. **R1 — code.** Add `WINDOWS_TASK`, `windows_task_xml`, `current_user`, UTF-16 writer and temp-file
   lifecycle; route `install` through `schtasks /Create /XML`; switch autostart to
   `/Change /ENABLE|/DISABLE` and make the enabled read-back follow the schema default.
2. **R2 — unit coverage.** Pin the user-scoped trigger, the limited interactive principal, the exact
   command/arguments, XML escaping and the UTF-16 BOM; pin the `/Change` argv and the enabled
   read-back. Run the tests on Windows.
3. **R3 — live acceptance.** Build `nekotuid`, run `service install` as the non-elevated user, inspect
   the registered XML, exercise `autostart off/on`, then `service uninstall`; leave no task behind.
4. **R4 — gates.** `cargo fmt`, workspace check/tests, targeted clippy and
   `python scripts/verify-static.py`.
5. **R5 — documentation.** ADR, CHANGELOG, report, packaging note.

## 7. Progress

| Step | Status |
|---|---|
| Reconnaissance and live reproduction | done |
| ADR-0161 | done |
| R1 code | done |
| R2 unit coverage | done |
| R3 live acceptance | done |
| R4 gates | done |
| R5 documentation | done |

## 8. Verification log

- `cargo test -p neko-platform` — **109 passed, 0 failed, 2 ignored**; the seven service tests include
  the task XML, the escaped path/user, the UTF-16 BOM, the `/Change` argv and the enabled read-back.
- `cargo test --workspace` — **all workspace tests passed** (the only non-running tests are the
  documented live/ignored gates).
- `cargo check --workspace` — passed.
- `cargo fmt --all -- --check` — passed.
- `cargo clippy -p neko-platform --all-targets --no-deps -- -A clippy::needless_pass_by_value
  -A clippy::doc_markdown -A clippy::useless_vec -D warnings` — passed. The repository's pre-existing
  clippy debt outside this change is untouched; a bare `-D warnings` run is still red on it.
- `python scripts/verify-static.py` — `234 passed, 0 failed, 1 warned` (the warning is the known
  repository-cache warning).
- `powershell -NoProfile -ExecutionPolicy Bypass -File scripts\package.ps1` — staged
  `dist\windows-amd64` with the fixed `nekotuid.exe`.
- **Live acceptance with the packaged daemon** (`dist\windows-amd64\nekotuid.exe`, non-elevated
  `DESKTOP-ID36KCF\User`): `service install` returned success; the registered XML showed a
  `LogonTrigger` scoped to `DESKTOP-ID36KCF\User`, an `InteractiveToken` / `LeastPrivilege` principal
  and the packaged daemon path. `autostart off` wrote `<Enabled>false</Enabled>`; `autostart on`
  removed it (`on_enabled_readback=True`); `service status` read `InstalledStopped`; `service
  uninstall` removed the task and `schtasks /Query` then reported it absent. No `NekoTUI\nekotuid`
  task was left behind.

## 9. Open questions / non-goals

- **The TUN helper and the DNS guard are untouched.** They are separate privilege classes; the
  elevated helper may still register its own task. This iteration only fixes the normal daemon.
- **A pre-existing task owned by another account.** `/F` replaces a task when the current user is
  allowed to write it. A task installed by a *different* Windows account may still require that
  account or an administrator to replace; that is a migration edge, not the reported standard-user
  path.
- **`status()` still reports `InstalledStopped` for a registered Windows task.** It does not ask Task
  Scheduler for the running instance. That predates this iteration and is unchanged.

## 10. Reopened: the "service" is a closable console window and its orphans block startup

### 10.1 The report

After the iteration 61 install path was accepted, the maintainer used the TUI's **Install service**
action. The registered task started, and a **separate terminal window** appeared. Closing that
window was enough to lose the backend. The daemon did not restart, and afterwards the main
application would not open at all. The exact launcher failure is:

```
sh scripts/run-package.sh
Error: live journalled PID 23376 requires the Windows authenticated helper/process-identity recovery path; refusing an unsafe kill
error: recipe `run-package` failed on line 718 with exit code 1
```

Verbatim maintainer summary:

> то есть основная проблема что мы смогли легко завершить "сервис" какой оказался отдельным
> терминал окном, и оно не восстанавливает, а что-то зависшее висит и даже программу не запустить.

This is one failure with two independent halves:

1. **Lifecycle:** the daemon is a console process in the interactive session, so its console window
   is a kill switch, and its child engines are not reaped when it dies.
2. **Recovery:** the next app start finds the still-live engine PID in the journal, correctly refuses
   to kill it without proving identity, and has **no Windows implementation** for proving identity
   and stopping it - so startup fails closed forever.

### 10.2 Live evidence captured before cleanup (2026-10-23, local time = UTC+03:00)

| Item | Value |
|---|---|
| Task name | `NekoTUI\nekotuid` (still registered, state **Ready**) |
| Task action | `D:\Xeon\dev\nekoray_tui4_rust\dist\windows-amd64\nekotuid.exe` + `run` |
| Task principal | `<LogonType>InteractiveToken</LogonType>`, `<RunLevel>LeastPrivilege</RunLevel>` |
| Task settings | no `<Hidden>`, no `<RestartOnFailure>`, `<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>`, `<ExecutionTimeLimit>PT0S</ExecutionTimeLimit>` |
| Task last run | `23.10.2026 12:43:40` |
| Task last result | `-1073741510` = `0xC000013A` = **`STATUS_CONTROL_C_EXIT`** (console closed / Ctrl+C family) |
| Daemon process | **gone**. The recorded daemon PID was `2732` |
| `daemon.json` | stale: `pid=2732`, `process_start_id=start:1792748620` (12:43:40), `addr=127.0.0.1:47310`, `instance_id=01a16825-0e9a-7010-89bb-2ce23eb22f03` |
| Orphan 1 | `sing-box.exe` **PID 23376**, parent `2732`, `D:\...\dist\windows-amd64\bin\sing-box.exe run -c C:\Users\User\AppData\Local\NekoTUI\runtime\primary\primary-2.json`, created `12:45:21`, epoch `1792748721`, listening on `0.0.0.0:2080` |
| Orphan 2 | `xray.exe` **PID 8944**, parent `2732`, `D:\...\dist\windows-amd64\bin\xray.exe run -c C:\Users\User\AppData\Local\NekoTUI\runtime\warp\sidecars\01a165a5-bec3-7c33-a67b-fcc64518ab35\config.json`, created `12:43:56`, epoch `1792748636` |
| Journal row | `slot=primary`, `generation=2`, `plan_hash=f4dc4637...`, `owner_instance_id=01a16825-0e9a-7010-89bb-2ce23eb22f03`, `pid=23376`, `process_start_id=start:1792748721`, `config_path=...\runtime\primary\primary-2.json`, `privileged=0`, `status=running`, `updated_at=1792748722350` = `12:45:22.350` |
| Stale runtime owner files | `runtime-owner.stale.1790893852568`, `runtime-owner.stale.1790902775017` (both from October 2; not blocking, but they show cleanup never removes stale owner snapshots) |
| Runtime desired state | generation 2, profile `01a0f8a3-...`, one primary connection to server `01a165a5-...`, socks port `2080`, `share_lan=true`, `tun_enabled=false` |

The epoch arithmetic is exact: `23376` was created at `1792748721` and the journal says
`start:1792748721`, so this is **the process the journal recorded**, not a recycled PID. `8944` is a
sibling child of the same dead daemon, but only `primary` was journalled.

Processes deliberately **not** touched during cleanup because they are unrelated:

- `winws.exe` PID `25812`, parent `services.exe` (`1368`) - some separate service, not NekoTUI.
- `proxy-app.exe` PID `16840` (`D:\Xeon\dev\win-socks5-tray`).
- Docker `com.docker.backend.exe` PID `17780`, WSL `wslrelay.exe` PID `2644`.

### 10.3 Root cause A - why a terminal appears

`nekotuid` is a console-subsystem executable. The task's principal is
`InteractiveToken`/`LeastPrivilege`, so Task Scheduler starts it in the user's interactive session,
where a console application is given a console window. There is no `<Hidden>` element in the task
XML, and even if there were, Task Scheduler's `Hidden` setting hides the **task** in the UI, not the
console window of the launched program.

Closing that console delivers `CTRL_CLOSE_EVENT` to the process group. The daemon exits with
`0xC000013A` (`STATUS_CONTROL_C_EXIT`). Windows does **not** cascade termination to child processes:
`sing-box` and `xray` keep running, keep their listening sockets, and keep the runtime files.

This also means the current "service" is not a service in any useful sense: it dies with a window
that the user is invited to close, and it does not come back. `service stop`/Task Scheduler `/End`
has the same child-orphaning property because it terminates the task process, not the process tree.

### 10.4 Root cause B - why the app then cannot start

`just run-package` launches the packaged app, which runs crash recovery before creating its runtime.
The recovery contract is sound: a journal row alone is never enough to kill a PID; the recorded
process-start identity must match. On Windows, `ProcessIdentity::inspect` reads the creation time
through `sysinfo` and produces `start:<seconds>`, and that **does** match PID 23376.

The missing piece is in `crates/neko-runtime/src/recovery.rs`:

```rust
#[cfg(windows)]
async fn stop_exact_process(
    pid: u32,
    _expected_start: &str,
    _privileged: bool,
) -> Result<(), PublicError> {
    Err(PublicError::new(
        ErrorCode::RuntimeForeign,
        format!(
            "live journalled PID {pid} requires the Windows authenticated helper/process-identity recovery path; refusing an unsafe kill"
        ),
    ))
}
```

The Unix arm verifies the process identity again, signals it, waits for the grace period, and
escalates. The Windows arm has **no termination path at all**, so every crash that leaves a live
engine becomes an unrecoverable startup failure. The error message is the correct safety decision
expressed as a dead end, not a recovery.

Consequences observed:

- `daemon.json` still advertises the dead daemon, so app-side daemon discovery is stale.
- The journal still says `primary` is `running` with PID 23376.
- `run-package` aborts before it can present the TUI, hence "ни бекенд ни главное приложение не
  открыть".

### 10.5 Theories and options for the console-free lifecycle

These are recorded before implementation so that a context loss does not re-litigate them.

| Option | Idea | Assessment / what must be tested |
|---|---|---|
| A. Task `<Hidden>true</Hidden>` | Add the Task Scheduler hidden flag to the XML | **Almost certainly insufficient.** It hides the task in the UI, not a console window. Test only to close the question; do not ship as the fix. |
| B. S4U / "run whether user is logged on or not" | Change the principal to `S4U` so the daemon runs in a non-interactive session with no console | Avoids the console by construction, but it is **not** an `InteractiveToken`, may require credentials/elevation, and may be disallowed for standard users. It also changes the product's per-user contract. Test creation/permissions before considering; likely reject. |
| C. `nekotuid run --background` + `FreeConsole`/`ShowWindow` | Re-exec or detach the console inside the daemon | Needs Win32 calls (`FreeConsole`, `GetConsoleWindow`, `ShowWindow`, `CREATE_NO_WINDOW`). Workspace `unsafe_code = "forbid"` blocks raw calls unless a safe wrapper is added. Adds a flag and a second start phase; the task must track the right process. |
| D. GUI-subsystem `nekotuid-background.exe` | A second binary target with `#![windows_subsystem = "windows"]` that runs the daemon directly (shared library code) | **Most robust.** No console ever exists, so there is nothing to close. Task Scheduler tracks a long-lived process. Cost: refactor daemon `run` into shared code, stage the new binary in packaging, make `service install` resolve it, update docs/tests. |
| E. `conhost.exe --headless` | Wrap the command in a headless console host | Version-dependent; must be verified on Windows 10 22H2 (the supported floor) and on this Windows 11 machine. If unsupported, no. |
| F. VBScript / PowerShell hidden launcher | `wscript`/`powershell -WindowStyle Hidden` starts the daemon hidden | Adds a runtime/deprecation dependency, and the launcher's lifecycle must be made to track the daemon; `wscript` exiting early makes the task look stopped. Weak fit for a shipped product. |
| G. Job Object with `KILL_ON_JOB_CLOSE` | Put daemon + engines in a job so closing the daemon kills children | Fixes orphan prevention but not the console window; needs Win32 handle work (same `unsafe` problem or a safe crate). Could complement D. |
| H. `<RestartOnFailure>` | Ask Task Scheduler to restart the task if the daemon exits non-zero | Helps availability but does not remove the window, does not reap children, and a `STATUS_CONTROL_C_EXIT` may or may not match the configured failure count. Complementary, not a fix. |

Decision direction: **D** is the only option that removes the console by construction while keeping
the task a normal user-scoped `InteractiveToken` task. The exact binary shape, service-path
resolution, and packaging change are to be settled in section 10.7. If a safe, already-vendored
console API makes **C** trivial, it may be preferred for a smaller diff; do not add `unsafe` to the
workspace.

### 10.6 Immediate cleanup performed / still required

Order matters: stop the producers before editing durable state.

1. **Remove or disable the task first** so it cannot launch another console daemon during cleanup.
   `nekotuid service uninstall` (or `schtasks /Delete /F /TN NekoTUI\nekotuid`) must be preferred
   over merely disabling it; the accepted install created it, and the follow-up will reinstall the
   corrected form.
2. **Verify each candidate PID's command line, executable path, parent, and creation time** before
   killing it. Only terminate processes whose executable is under this repository's
   `dist\windows-amd64\bin` and whose config path is under `%LOCALAPPDATA%\NekoTUI\runtime`.
   Expected: `23376` (`sing-box`) and `8944` (`xray`). Do not touch `winws.exe`, Docker, WSL, or
   `proxy-app.exe`.
3. **Clear the stale runtime state only after the processes are gone:** delete the `primary` journal
   row (or let the fixed recovery do it), delete stale `daemon.json`/`daemon.token` only if the
   daemon is not running, and leave user configuration/catalog data alone. Stale
   `runtime-owner.stale.*` files are diagnostic and non-blocking; they can be cleaned separately.
4. **Re-run `just run-package`** and confirm the app opens, the daemon/embedded runtime starts, and
   the port/socket state is coherent.
5. **Reinstall only the fixed, console-free task** and prove that closing every terminal leaves the
   daemon alive. Then prove `service stop` actually stops the daemon and its engines.

### 10.7 Implementation plan for the fix

**Recovery (must land first, so cleanup cannot brick startup again):**

- Implement the Windows `stop_exact_process` with the same safety contract as Unix: re-inspect the
  PID, require `start_id == expected_start`, refuse if the identity changed or the process is gone
  in an unexpected way, then terminate it. Prefer a safe API already in the dependency graph
  (`sysinfo::Process::kill` exists in 0.39.x; confirm its exact semantics/feature gates) so the
  workspace stays `unsafe_code = "forbid"`.
- Decide whether `privileged` changes anything on Windows. If an engine is elevated and cannot be
  terminated from the normal user, return the existing permission error with an actionable message;
  do not silently skip.
- After termination, poll the identity until it is gone (bounded), then clear the journal row and
  config file exactly as the Unix arm does. Add unit/integration coverage for: matching identity
  killed; mismatched identity refused; already-gone row cleared; privileged refusal path.
- Add a regression test that a live child with the recorded creation time is recovered and the
  journal returns to a startable state.

**Lifecycle (console-free daemon):**

- Choose D (GUI-subsystem daemon/launcher) unless a safe `FreeConsole` wrapper is already available.
  Refactor the daemon `run` body into reusable code, add a `#![windows_subsystem = "windows"]`
  target, and make the task XML point at it. Keep the console `nekotuid` for CLI/service commands
  and interactive debugging.
- Make `service install` resolve and validate the background binary next to the CLI binary; fail
  with a clear message if the package is incomplete. Update packaging/staging, the service tests,
  ADR-0161 (or a new ADR-0162), the Windows README, CHANGELOG, report and this worklog.
- Ensure `service stop` is a real stop. If the task action is a wrapper, either make it the daemon
  itself (option D) or document/test that `/End` terminates the tracked process; child engines must
  still be recoverable by the new journal path.
- Consider adding `<RestartOnFailure>` only after proving the stop path; a restart loop around a
  console daemon would have made the original symptom worse.

**Acceptance gates:**

- Unit tests for recovery and service XML.
- `cargo fmt --all -- --check`, `cargo check --workspace`, targeted clippy, workspace tests,
  `python scripts/verify-static.py`.
- Live: install non-elevated, confirm **no visible window**, close a terminal, confirm daemon still
  answers `service status`; kill the daemon deliberately, confirm the next `just run-package`
  recovers its engines and opens; `service stop` then `service uninstall` leaves no task, no daemon,
  no engine, and a startable runtime.

### 10.8 Do-not-forget checklist after context compression (section 10, superseded by 11)

- The failure is **two bugs**: console kill switch + missing Windows recovery arm. Fixing only one
  still leaves either a fragile daemon or an unstartable app.
- The journal PID is **sing-box PID 23376**, not the daemon. The daemon PID 2732 is dead. Do not
  "fix" this by deleting the journal without terminating 23376: the port stays occupied and the next
  start can conflict.
- The identity match is `start:1792748721`; a different PID with the same number is not ours.
- `daemon.json` is separate from the journal; clear/refresh both.
- The task is still registered and enabled until cleanup. Remove it before re-testing.
- `winws.exe` is not ours. `proxy-app.exe`, Docker, and WSL are not ours.
- `run-package` line 718 is the symptom, not the bug.
- The current branch is `fix/windows-service-install-20261023`, HEAD `e03679b` (pushed). The
  follow-up fix belongs on this branch unless a new branch is explicitly chosen.

## 11. Continuation (2026-10-23): the daemon must be windowless, and recovery must exist

Sections 1-9 are the closed install-path work. Section 10 is the diagnosis of the reopened
iteration. **This section is the implementation that closes it.** Where section 10 and this section
disagree, this one is later and was written against the tree.

### 11.1 The assignment as the maintainer restated it

> сервис ставится изнутри tui — есть кнопка установки сервиса-демона что включает автозапуск и есть
> кнопка выбора движка — чтобы потом переключиться на этот движок фоновый демона

So the two controls are:

| Control | Code path |
|---|---|
| **Install service** | `ServiceAction::Install` → `service::perform` → `install()` + `set_autostart(true)`, deliberately **not** started |
| **Engine switch → Background** | `RunOutcome::BackendTransition{target: Daemon}` → `service::start()` → `wait_remote(5s)` |
| **Engine switch → Temporary** | `service::stop()` + `service::set_autostart(false)` → embedded |

Both controls are in `bins/nekotui/src/main.rs` (the loop at 215-256); the TUI only emits the
`RunOutcome`. A defect in either arm is therefore a defect in *this* file's contract, not in the
TUI's rendering.

The maintainer also settled the build question: the release path is `just package-windows`
(`scripts/package.sh windows` → `cargo build --workspace --release` + `xtask package`), or the
native `scripts/package.ps1` where `just`/`sh` are absent. **Neither can be produced from macOS**,
so this section separates what is proven here from what only a Windows host can prove (§11.7).

### 11.2 Requirements and their acceptance criteria

| # | Requirement | Acceptance criterion |
|---|---|---|
| 1 | The registered service starts a daemon with **no console window**, so no window can be closed to kill it | The task action names a GUI-subsystem executable; the source of that binary carries `windows_subsystem = "windows"`; a live install shows no window and survives closing every terminal |
| 2 | **Install service** registers that windowless program, not the console CLI | `windows_task_xml` receives the background path; the registered `<Command>` equals `<bundle>\nekotuid-background.exe` |
| 3 | The install still works unprivileged and keeps the per-user contract | `InteractiveToken` + `LeastPrivilege` + `<LogonTrigger><UserId>` unchanged (`ADR-0007`, `ADR-0161`) |
| 4 | A daemon that dies abruptly must not brick the next start | Windows `stop_exact_process` verifies `start_id` and terminates the journalled engine; unit tests for match / mismatch / already-gone / privileged |
| 5 | The **currently stuck machine** recovers without manual surgery | The next `just run-package` kills the journalled orphan and opens; no journal editing |
| 6 | The daemon comes back after an unexpected exit | `<RestartOnFailure>` bounded (3 attempts / 1 min), and a hard `/End` is not a failure |
| 7 | The engine switch works on Windows in both directions | `stop()` is idempotent when nothing runs; `start()` waits for a daemon that has no window |
| 8 | Every staging path carries the new binary | `just package-windows`, `package.ps1`, `run-package.*`, `install.ps1`, `archive-release.py`, `verify-release-bundle.py` all name it; the static verifier asserts they agree |
| 9 | Docs match the code | `ADR-0162`, handbook §12.6, `packaging/windows/README.md`, `CHANGELOG.md`, this document, the report |

### 11.3 Code map

| File | Responsibility | Change |
|---|---|---|
| `bins/nekotuid/src/lib.rs` | the daemon body, shared by both binaries | **new** — `run_daemon`, discovery, token, `Announce` |
| `bins/nekotuid/src/main.rs` | the console CLI (`run`, `service …`) | keeps the CLI surface, delegates `run` |
| `bins/nekotuid/src/bin/nekotuid-background.rs` | the windowless daemon | **new** — `windows_subsystem`, same `run_daemon` |
| `crates/neko-platform/src/service.rs` | registration, autostart, snapshot | resolves the windowless program; reads `<Command>` back; `/End` idempotent; restart-on-failure |
| `crates/neko-runtime/src/recovery.rs` | crash recovery | Windows arm: identity re-check + `taskkill` + bounded wait |
| `tools/xtask/src/main.rs` | staging | copies `nekotuid-background.exe` for Windows |
| `scripts/{package.ps1,run-package.ps1,run-package.sh,install.ps1}` | bundle completeness | name the new binary |
| `scripts/{archive-release.py,verify-release-bundle.py,test-release-packaging.sh}` | release contract | require it on Windows |

### 11.4 Decisions

1. **A second binary, not a hidden window.** Section 10.5 option D. `#![windows_subsystem =
   "windows"]` removes the console *by construction*: the loader never allocates one, so there is
   nothing to close. Options A (`<Hidden>`) hides the task, not the window; B (S4U) breaks the
   `InteractiveToken` contract; C (`FreeConsole`) needs `unsafe`, which the workspace forbids; E
   (`conhost --headless`) is version-dependent; F (a script launcher) adds a runtime dependency and
   a lifecycle that does not track the daemon; G (a job object) needs Win32 handles and does not
   remove the window. Recorded as `ADR-0162`.
2. **One daemon body, two entry points.** The body moves to `bins/nekotuid/src/lib.rs`; the console
   binary keeps the CLI and prints the bound address, the windowless one logs it. Nothing is
   duplicated, so the two cannot drift.
3. **The console binary stays.** `nekotuid run` is what `just dev --daemon` and the macOS/Linux
   service definitions use, and a windowed `run` is what a developer needs to read a panic.
4. **Recovery is the second half, and it lands first.** A windowless daemon removes the *cause* of
   the death, but any crash still orphans the engines; without the Windows arm, one orphan makes
   startup fail closed forever — which is exactly the reported "ни бэкенд ни главное приложение не
   открыть".
5. **`taskkill /PID <pid> /F`, resolved through `%SystemRoot%`.** It mirrors the Unix arm's
   `/bin/kill`, needs no `unsafe`, and `/PID` alone (no `/T`) terminates exactly the verified
   process rather than a tree. A bare `taskkill.exe` would be resolved from `PATH`, which is a
   hijack surface for a program started with the user's rights.
6. **`privileged` does not change the mechanism on Windows.** There is no `sudo -n` equivalent; an
   elevated engine cannot be terminated by a standard user, so the arm returns
   `PermissionDenied` with an actionable message instead of pretending to try. Documented in
   `ADR-0162`.
7. **Restart-on-failure is bounded.** `<RestartOnFailure><Interval>PT1M</Interval><Count>3</Count>`
   is the Task Scheduler mechanism for "it does not come back", and three attempts around a daemon
   that no longer owns a window cannot reproduce the original symptom. A `/End` (the `service stop`
   path) is not a failure and does not restart.

### 11.5 Progress

| Step | Status |
|---|---|
| Reconnaissance: TUI controls, `service.rs`, `recovery.rs`, packaging surface | done |
| Working document (this section) | done |
| R1 shared daemon body + windowless binary | done |
| R2 `service.rs`: windowless program, command read-back, idempotent `/End`, restart-on-failure | done |
| R3 `recovery.rs`: Windows termination arm | done |
| R4 packaging and static verifier | done |
| R5 gates on macOS + Windows cross-check | done |
| R6 ADR / CHANGELOG / handbook / README / report | done |
| R7 live Windows acceptance (§11.8) | **open — needs a Windows host** |

### 11.6 Verification log

| Gate | Result |
|---|---|
| `cargo fmt --all -- --check` | **pass** |
| `cargo check --workspace --all-targets --locked` | **pass** |
| `cargo check --workspace --all-features --locked` | **pass** |
| `cargo test -p neko-platform --locked` | 115 passed, 4 failed — the four are the environmental `ps failed: Operation not permitted` (sandbox), pre-existing |
| `cargo test --workspace --locked --no-fail-fast` | **1570 passed / 10 failed / 6 ignored** |
| Failure attribution (the 10) | `git stash` + rerun on the clean tree: all 10 fail identically without the change — 4× `identity`/`owner_lock` (`ps` refused by the sandbox), 2× `warp::engine`, 4× `zapret::lan_relay` (sysinfo/socket blocked by the sandbox). **0 introduced by this change.** |
| `python scripts/verify-static.py` | **235 passed, 0 failed, 1 warned** (the known `dist`/`target` hygiene notice); includes the new invariant "the windows service starts a windowless daemon and every staging path carries it" |
| `cargo clippy -p neko-platform -p neko-runtime -p nekotuid --all-targets --no-deps -- -D warnings …` | findings exist **only** in files this change did not touch (`zapret/*`, `coordinator.rs`, `tester.rs`, `warp/*`, `system_proxy.rs`, `dns_probe.rs`); none in `service.rs`, `recovery.rs`, `nekotuid/*` — the pre-existing clippy debt recorded at `HEAD` |
| `cargo check -p neko-platform -p neko-runtime --all-targets --target x86_64-pc-windows-msvc` | **pass** — the Windows arms type-check for real (run with the rustup 1.98.1 toolchain in a scratch `CARGO_TARGET_DIR`; the default toolchain here is Homebrew rust, which has no Windows std) |
| `cargo check -p nekotuid --target x86_64-pc-windows-msvc` | **not run** — `libsqlite3-sys` (bundled) needs a Windows C toolchain, which macOS does not have; the binary's only Windows-specific surface is the `cfg_attr` attribute and the already-cross-checked library |

The cross-check caught one real defect before it shipped: the query helper was first named
`windows_task_xml`, colliding with the *builder* of the same name — legal on macOS (where the
builder is `cfg`-gated out) and a duplicate definition on Windows. It is now
`query_windows_task_xml`.

### 11.7 What macOS cannot prove

The whole Windows arm is `#[cfg(windows)]`, so a macOS build does not even type-check it. The
mitigations used here, in order of strength:

1. `cargo check --target x86_64-pc-windows-msvc` on `neko-platform` and `neko-runtime` — this
   compiles the Windows arms for real, including every test module.
2. The pure builders (`windows_task_xml`, `windows_task_command`, `windows_task_xml_enabled`,
   `windows_autostart_args`, `utf16_with_bom`, `same_program`) are compiled and tested on
   **every** platform by gating them on `any(windows, test)`.

### 11.8 Windows acceptance (the steps the next developer runs)

```bat
:: 1. build and stage
just package-windows                 :: or: powershell -NoProfile -ExecutionPolicy Bypass -File scripts\package.ps1
:: the bundle must now contain dist\windows-amd64\nekotuid-background.exe

:: 2. install the service (this is also the migration from the old task)
dist\windows-amd64\nekotuid.exe service install
schtasks /Query /TN NekoTUI\nekotuid /XML    :: <Command> = ...\nekotuid-background.exe,
                                             :: <RestartOnFailure> PT1M / 3, InteractiveToken, LeastPrivilege

:: 3. no window may appear
schtasks /Run /TN NekoTUI\nekotuid   :: observe the desktop: no console window, no window flash
dist\windows-amd64\nekotuid.exe service status   :: the daemon answers; type "start background\daemon" in the TUI also works

:: 4. closing every terminal must not kill it
:: open any terminal window, close it; repeat. Then:
dist\windows-amd64\nekotuid.exe service status   :: still alive

:: 5. a killed daemon comes back by itself
taskkill /IM nekotuid-background.exe /F          :: wait up to ~1 minute
schtasks /Query /TN NekoTUI\nekotuid /V /FO LIST :: Last Result shows a failure; the daemon restarts (3 attempts max)

:: 6. the stuck machine heals itself (the reported PID 23376 case)
:: leave one engine running, kill the daemon, then:
just run-package                                  :: the app starts; recovery terminates the journalled
                                                  :: engine by identity; no journal editing needed

:: 7. stop / uninstall leave nothing behind
dist\windows-amd64\nekotuid.exe service stop      :: idempotent; runs clean twice in a row
dist\windows-amd64\nekotuid.exe service uninstall
schtasks /Query /TN NekoTUI\nekotuid              :: the task does not exist (exit 1)
```

### 11.9 Follow-up defects from the live acceptance (2026-10-23, afternoon)

The §8 build was accepted on the Windows host and three follow-up defects were reported:

1. **Flashing consoles in daemon mode only.** Two console windows open and close every ~3-5 s
   while the engine runs on the background service; embedded mode is clean. The windowless daemon
   has no console, so every console child it starts is *given* one (`CREATE_NO_WINDOW` absent).
   The periodic spawner is the TUI's **five-second router probe** → the daemon's carrier read
   (`daemon_answers`) → `wsl.exe` / `docker.exe` in `neko-runtime/src/zapret/carrier.rs` — all
   four `Command::new` sites there lacked the flag. Two windows per tick = the discovery pair
   (`wsl -l --running -q` + one `wsl -d … docker info`). The service layer had the same class of
   bug one level down: `run_quiet_with_env` (every `schtasks` the product makes) and Xray config
   validation spawned console children without the flag.
2. **The second engine switch to the background fails.** Background → temporary → background:
   `Error: C:\Windows\System32\schtasks.exe command failed with exit code: 1`. The temporary
   switch disabled the task (`set_autostart(false)` → `/Change /DISABLE`), and `schtasks /Run`
   **refuses a disabled task** — so `service::start()` failed on exactly the state the previous
   switch had produced. Same shape can surface at `just run-package` when the last transition
   left the task disabled.
3. **A `taskkill.exe` error dialog at every PC shutdown** (`0xC0000142`). The windowless daemon's
   only possible console events are `CTRL_LOGOFF`/`CTRL_SHUTDOWN` (it has no console, so `ctrl_c`
   cannot be a person pressing Ctrl+C). The graceful teardown then ran and spawned console
   children — the WARP sidecar's `terminate()` spawned a **bare `taskkill` from `PATH`** with no
   creation flags — into a session that is already being torn down; the child fails to initialize
   and Windows shows the loader's error dialog. The teardown is also moot: logoff terminates every
   process in the session, engines included, and the aftermath is exactly what the journal
   recovery at the next start exists for.

#### Fixes (commit follows §8's)

| File | Change |
| --- | --- |
| `crates/neko-platform/src/process.rs` | `run_quiet_with_env` applies `no_console_window` — the choke point for every platform-helper spawn (`schtasks` included) |
| `crates/neko-platform/src/service.rs` | `start()` on Windows runs `/Change /ENABLE` (best effort) before `/Run` — the Windows spelling of the macOS `bootstrap`+`kickstart` re-arm |
| `crates/neko-runtime/src/warp/engine.rs` | `terminate()` uses `%SystemRoot%\System32\taskkill.exe`, never `PATH`, with `CREATE_NO_WINDOW` |
| `crates/neko-runtime/src/zapret/carrier.rs` | `run_program`, `detect_wsl`, `wsl_docker_answers` set the flag (the other site already did) |
| `crates/neko-runtime/src/xray/mod.rs` | config validation sets the flag |
| `bins/nekotuid/src/lib.rs` | the windowless binary skips the graceful stop on the shutdown signal and exits; the console binary keeps it (`Announce::Stdout` is the only arm whose `ctrl_c` can be a person) |

`ADR-0163` records the two decisions (exit-at-session-end; start re-arms a disabled task).

#### Verification (2026-10-23)

- `cargo fmt --all -- --check` · `cargo check --workspace --all-targets --locked` ·
  `--all-features` — clean.
- `cargo test --workspace --locked --no-fail-fast` — 1570 passed / 10 failed / 6 ignored; the 10
  are the same pre-existing environmental set §8.4 reproduced on the clean tree (4
  identity/owner-lock `ps failed: Operation not permitted`, 2 `warp::engine`, 4
  `zapret::lan_relay`). Nothing new.
- `scripts/verify-static.py` — 235 / 0 / 1 (known hygiene notice).
- Clippy attribution — 429 pre-existing findings at `HEAD`; **0** on lines added here.
- MSVC cross-check (rustup 1.98.1 toolchain, scratch `target/win-check`, deleted after):
  `cargo check -p neko-platform -p neko-runtime --all-targets --locked --target
  x86_64-pc-windows-msvc` — clean.

#### Additional acceptance steps (append to §11.8)

```bat
:: 8. no flashing consoles while the engine is on the background service
schtasks /Run /TN NekoTUI\nekotuid
just run-package          :: switch the engine to background (b); watch the desktop ~2 min
                          :: no console window may appear or flash

:: 9. background -> temporary -> background must work repeatedly
:: press (b) to temporary, then (b) to background again; both must succeed
                          :: (the second switch used to fail with schtasks exit 1)

:: 10. no taskkill dialog at shutdown
:: with the engine on the background service, shut the PC down normally
                          :: no "taskkill.exe - Ошибка приложения (0xC0000142)" dialog
```
