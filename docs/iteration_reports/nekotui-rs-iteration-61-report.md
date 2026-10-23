# Iteration 61 — Windows Install service works without elevation, and autostart reads back honestly

**Status:** `SUCCESS` (code, unit tests, a full workspace test run, and a live install/uninstall pass
as a non-elevated Windows user).
**Reopened follow-up (2026-10-23):** §8 — the registered daemon was a closable console window and
Windows recovery was a dead end. Code, tests and docs are done there; the **live Windows
acceptance steps are open** and listed in §8.6.
**Follow-up from live acceptance (2026-10-23, afternoon):** §9 — flashing consoles in daemon mode,
a disabled task that refused the second background switch, and a `taskkill.exe` dialog at PC
shutdown. Code and docs done (`ADR-0163`); steps §9.5 join the live acceptance.
**Base:** `7539b80` (merge of iteration 60 into `main`; the tree was clean).
**Branch:** `fix/windows-service-install-20261023`.
**Working document:** `docs/working/nekotui-rs-iteration-61-working.md`
**Records:** `ADR-0161` (a per-user Windows daemon is registered from a user-scoped XML logon task).
`ADR-0007` and the implementation handbook §12.6 are the contract this restores.
**Artifact:** `scripts\package.ps1` staged a fresh `dist\windows-amd64` (including the fixed
`nekotuid.exe`) and the live acceptance used that staged binary. `dist` is gitignored.

---

## 1. The assignment, and where it ended

The maintainer reported, after `just run-package`:

```
C:\Windows\System32\schtasks.exe command failed with exit code: 1
ERROR: Access is denied.
```

| # | Task | State |
| --- | --- | --- |
| 1 | Find which `schtasks` call is refused and why | **done** — `/Create /SC ONLOGON`, not the folder and not the limited principal |
| 2 | Make Install service work as the unprivileged user | **done** — user-scoped task XML handed to `schtasks /Create /XML` |
| 3 | Keep the per-user, limited, logon-only contract | **done** — `<LogonTrigger><UserId>` + `InteractiveToken` + `LeastPrivilege` |
| 4 | Make the install's follow-up enable succeed | **done** — `/Change /TN … /ENABLE`, not the nonexistent `/Enable` |
| 5 | Make the autostart state read back correctly | **done** — an absent `<Enabled>` is the schema's `true` |
| 6 | Leave evidence and documentation | **done** — `ADR-0161`, working document, CHANGELOG, packaging note, handbook, this report |

There is no unimplemented assignment item. The limits are in §6.

---

## 2. Root cause: three defects, each hidden by the previous one

### 2.1 `/SC ONLOGON` is an administrator operation

`install` ran:

```
schtasks /Create /F /SC ONLOGON /RL LIMITED /TN NekoTUI\nekotuid
         /TR "\"<absolute nekotuid.exe>\" run"
```

The machine was a normal, **non-elevated** Windows 11 session (`whoami` =
`desktop-id36kcf\user`; `net session` denied). Temporary task names were created and deleted for
each probe:

| Invocation | Result |
| --- | --- |
| `schtasks /Create /SC ONCE /ST 23:59 /TN <root> /TR cmd` | **exit 0** |
| `schtasks /Create /SC DAILY /ST 23:59 /TN <root> /TR cmd` | **exit 0** |
| `schtasks /Create /SC ONLOGON /TN <root> /TR cmd` | **exit 1, Access is denied** |
| `schtasks /Create /SC ONLOGON /RU <user> /TN <root> /TR cmd` | **exit 1, Access is denied** |
| `schtasks /Create /SC ONLOGON /IT /TN <root> /TR cmd` | **exit 1, Access is denied** |
| `schtasks /Create /XML <user-scoped logon XML> /TN <folder>\nekotuid` | **exit 0** |

`/SC ONLOGON` builds an **unscoped** logon trigger; Task Scheduler gates that form behind an
administrator. `/RU`, `/IT` and `/RL LIMITED` do not narrow it. The product's contract is the
opposite of an elevated service: `ADR-0007` and the handbook §12.6 require a trigger for the
**current user** with a limited interactive token. The Task Scheduler service accepts exactly that
when it is expressed in XML. The `NekoTUI` folder is created by the XML registration when absent;
the folder was never the problem.

### 2.2 `/Enable` and `/Disable` are not top-level verbs

After `/Create` started succeeding, the next live install failed in `set_autostart(true)`. It ran
`schtasks /Enable /TN NekoTUI\nekotuid`. Task Scheduler answers:

```
ERROR: Invalid argument/option - '/Enable'.
```

`perform(Install)` treats an enable failure as a failed install and calls `uninstall()`, so the task
that had just been created was removed again. The valid command is:

```
schtasks /Change /TN NekoTUI\nekotuid /ENABLE
schtasks /Change /TN NekoTUI\nekotuid /DISABLE
```

### 2.3 An enabled task omits `<Enabled>`

`autostart_enabled()` looked for the literal `<Enabled>true</Enabled>` in
`schtasks /Query /XML`. `<Enabled>` is optional in the Task Scheduler schema and defaults to true;
an enabled task is written **without** the element, while a disabled task is written with
`<Enabled>false</Enabled>`. The old predicate therefore reported a successful install as disarmed.
The new predicate treats only `<Enabled>false</Enabled>` as off.

---

## 3. What changed

| File | Change |
| --- | --- |
| `crates/neko-platform/src/service.rs` | `WINDOWS_TASK` constant; `install_windows` writes UTF-16 XML and runs `schtasks /Create /XML`; `windows_task_xml` (user-scoped trigger, limited interactive principal, exact action, runtime settings); `current_user`; `windows_autostart_args` (`/Change`); `windows_task_xml_enabled`; seven service tests |
| `docs/adr/ADR-0161-a-windows-logon-task-is-registered-from-xml.md` | **new** — the decision, the three defects, and the consequences |
| `docs/working/nekotui-rs-iteration-61-working.md` | **new** — the living document with the live reproduction table and evidence |
| `docs/iteration_reports/nekotui-rs-iteration-61-report.md` | **new** — this report |
| `CHANGELOG.md` | **new** `Unreleased — iteration 61` block |
| `packaging/windows/README.md` | says the daemon uses the user-scoped XML form, not `/SC ONLOGON`; autostart uses `/Change`; notes the guard is a separate elevated entry |
| `docs/architecture/implementation-foundation-handbook-v1.md` | §12.6 now names the XML registration and the `/Change` toggle |

### 3.1 The XML definition

```xml
<Triggers>
  <LogonTrigger>
    <Enabled>true</Enabled>
    <UserId>DOMAIN\User</UserId>
  </LogonTrigger>
</Triggers>
<Principals>
  <Principal id="Author">
    <UserId>DOMAIN\User</UserId>
    <LogonType>InteractiveToken</LogonType>
    <RunLevel>LeastPrivilege</RunLevel>
  </Principal>
</Principals>
<Settings>
  <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
  <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
  <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
  <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
  <Enabled>true</Enabled>
</Settings>
<Actions Context="Author">
  <Exec>
    <Command>C:\...\nekotuid.exe</Command>
    <Arguments>run</Arguments>
  </Exec>
</Actions>
```

The document is written as UTF-16LE with a BOM in `%TEMP%`, passed as one independent `schtasks`
argument, and removed afterwards. `%USERDOMAIN%\%USERNAME%` is escaped as XML text; an account or
path containing `&` cannot produce an unparseable document. PowerShell is not involved.

---

## 4. Verification

| Gate | Result |
| --- | --- |
| `cargo fmt --all -- --check` | **pass** |
| `cargo check --workspace` | **pass** |
| `cargo test -p neko-platform` | **109 passed, 0 failed, 2 ignored** |
| `cargo test --workspace` | **all tests passed**; the only non-running tests are the documented live/ignored gates |
| `cargo clippy -p neko-platform --all-targets --no-deps -- -A clippy::needless_pass_by_value -A clippy::doc_markdown -A clippy::useless_vec -D warnings` | **pass** |
| `python scripts/verify-static.py` | **234 passed, 0 failed, 1 warned** (the known repository-cache warning) |
| `powershell -NoProfile -ExecutionPolicy Bypass -File scripts\package.ps1` | **pass** — `dist\windows-amd64` staged |

The bare `cargo clippy -p neko-platform --all-targets -- -D warnings` remains red on pre-existing
debt in `neko-domain` and unrelated modules (`doc_markdown`, `needless_pass_by_value`, etc.). That
debt is not introduced or worsened by this iteration; the targeted command above is the gate for the
changed crate. This matches the repository's existing clippy status recorded in earlier reports.

### 4.1 Live acceptance (non-elevated user, packaged binary)

The exact path the TUI uses is `neko_platform::service::perform(Install)`. The packaged daemon was
run directly as the same non-elevated user:

```
dist\windows-amd64\nekotuid.exe service install
```

Observed:

| Step | Result |
| --- | --- |
| `service status` before | `NotInstalled` |
| `service install` | exit 0 — `service definition installed with autostart enabled` |
| `schtasks /Query /XML` | `LogonTrigger` named `DESKTOP-ID36KCF\User`; principal `InteractiveToken`; command `D:\...\dist\windows-amd64\nekotuid.exe`; arguments `run`; `IgnoreNew`; `PT0S`; battery stops false |
| installed autostart read-back | `True` (the XML omits `<Enabled>`) |
| `service autostart off` | exit 0; XML now contains `<Enabled>false</Enabled>` |
| `service autostart on` | exit 0; XML no longer contains `<Enabled>false</Enabled>`; read-back `True` |
| `service status` while registered | `InstalledStopped` |
| `service uninstall` | exit 0 — `service definition removed` |
| `schtasks /Query` after uninstall | exit 1 — the task does not exist |

No `NekoTUI\nekotuid` task was left behind. The live test did **not** start the daemon; `Install`
deliberately registers without starting (`perform`'s single-runtime-owner contract).

---

## 5. Why the fix is the right layer

- **The caller does not change.** The TUI, `nekotuid service install`, `status`, `start`, `stop`,
  `uninstall` and `set_autostart` keep the same public API and the same `NekoTUI\nekotuid` task.
- **The privilege model is restored, not widened.** The task is still per-user, still logon-only,
  still `InteractiveToken` / `LeastPrivilege`. No UAC prompt is introduced for the normal daemon.
- **The TUN helper is untouched.** `nekotui-win-helper.exe` is a separate elevated component; this
  iteration does not change its registration or its `runas` path.
- **The DNS guard is untouched.** Its README command is a separate one-shot entry and still uses
  the elevated `/SC ONLOGON` form; the daemon no longer does. The README now says so explicitly.
- **No new dependency.** The XML is formatted and encoded in `neko-platform`; `schtasks.exe` remains
  the only external process, and PowerShell is still not a runtime dependency.

---

## 6. Limits and open items

- **Cross-account migration is not solved.** `/F` can replace a task only when the current user may
  write it. A task installed by a *different* Windows account may still need that account or an
  administrator. The reported standard-user path is fixed; the edge is recorded in `ADR-0161`.
- **`status()` still reports `InstalledStopped` for a registered Windows task.** It does not ask for
  the running instance. That predates this iteration and is not part of the report.
- **The live test ran on one Windows 11 machine.** The XML form is the documented Task Scheduler
  contract and the same form `Register-ScheduledTask -AtLogOn` produced in the repro, but a second
  machine/account is not claimed.
- **The full workspace clippy gate is not green.** Pre-existing debt remains; this iteration ran the
  targeted no-deps command with the known allowances and did not add a new warning.

---

## 7. Acceptance checklist

| Item | State |
| --- | --- |
| Reported `Access is denied` on Install service | **fixed** — user-scoped XML logon task |
| Folder `NekoTUI` creation | **automatic** with `/Create /XML`; verified live |
| Enable/disable after install | **fixed** — `/Change /ENABLE|/DISABLE`; verified live |
| Autostart read-back | **fixed** — absent `<Enabled>` means enabled; unit test and live XML |
| Per-user limited token preserved | **yes** — `InteractiveToken`, `LeastPrivilege`, no `Highest` |
| No PowerShell runtime dependency | **yes** |
| Existing task name and CLI/TUI surface | **unchanged** |
| Live install/uninstall leaves no task | **yes** |
| Documentation and ADR | **yes** — `ADR-0161`, working doc, CHANGELOG, handbook, packaging note, this report |

---

## 8. Reopened: the "service" was a closable console window, and recovery was a dead end

**Status:** `SUCCESS` for every assigned item (architecture, code, unit tests, Windows
cross-compile check, documentation). **The live Windows acceptance is not run** — this report was
written on macOS, which cannot build or start a Windows bundle; the exact steps for the Windows
host are §8.6. `ADR-0162` is the decision record; the working document §11 is the continuation log.

### 8.1 The report

> несного не верно установка фонового решима на виндоус - открываеься теминала окно какоке если
> закрыть то все падаат и после этого ни бекенд ни рабоатет ни завного приложение не открыть

`just run-package` then refused with:

```
Error: live journalled PID 23376 requires the Windows authenticated helper/process-identity
recovery path; refusing an unsafe kill
```

One failure, two independent halves (diagnosis in the working document §10):

| # | Task | State |
| --- | --- | --- |
| 1 | The registered daemon must have **no console window**, so nothing can be closed to kill it | **done** — `nekotuid-background.exe`, a GUI-subsystem build of the same daemon (`ADR-0162` D1/D2) |
| 2 | **Install service** must register that program and keep the per-user limited contract | **done** — `perform(Install)` resolves the windowless binary; `InteractiveToken`/`LeastPrivilege` unchanged |
| 3 | A daemon that dies abruptly must not orphan engines that brick the next start | **done** — the Windows arm of `stop_exact_process` verifies identity and terminates (`ADR-0162` D5) |
| 4 | The currently stuck machine must heal itself without manual surgery | **done** (in code) — the next start kills the journalled engine by identity and clears the journal; the manual steps from §10.6 are no longer needed |
| 5 | The daemon must come back after an unexpected exit | **done** — `<RestartOnFailure>` `PT1M`/`3`; a `/End` is not a failure |
| 6 | The engine switch must work on Windows in both directions | **done** — `stop()` is idempotent when nothing runs |
| 7 | Every staging path carries the new binary and they cannot drift | **done** — seven packaging surfaces + a `verify-static.py` invariant |
| 8 | Live Windows acceptance | **open** — §8.6, needs a Windows host |

### 8.2 Files

| Path | Change |
| --- | --- |
| `bins/nekotuid/src/lib.rs` | **new** — the daemon body as `run_daemon(addr, announce)`, discovery, token, `Announce` |
| `bins/nekotuid/src/bin/nekotuid-background.rs` | **new** — `#![cfg_attr(windows, windows_subsystem = "windows")]`, same body, logs instead of printing |
| `bins/nekotuid/src/main.rs` | console CLI only; `run` delegates to the library |
| `crates/neko-platform/src/service.rs` | `service_program()`/`default_service_program()` (windowless, `NEKOTUI_DAEMON_EXE` still wins); `<RestartOnFailure>` in the task XML; `query_windows_task_xml()` + `windows_task_command()` read the registered command back, and a stale registration sets `ServiceSnapshot.message`; `stop()` idempotent via the daemon's discovery record; the pure XML builders are now `any(windows, test)` and tested on every platform |
| `crates/neko-runtime/src/recovery.rs` | the Windows arm: identity re-check → `taskkill /PID <pid> /F` (no `/T`) from `%SystemRoot%\System32` with `CREATE_NO_WINDOW` → shared bounded wait; `privileged` maps to `PermissionDenied` |
| `tools/xtask/src/main.rs` | stages `nekotuid-background.exe` for Windows targets |
| `scripts/package.ps1`, `scripts/run-package.ps1`, `scripts/run-package.sh`, `scripts/install.ps1` | completeness lists name the new binary |
| `scripts/archive-release.py`, `scripts/verify-release-bundle.py`, `scripts/test-release-packaging.sh` | the release contract requires it on Windows and the smoke stages it |
| `scripts/verify-static.py` | new invariant: "the windows service starts a windowless daemon and every staging path carries it" |
| `docs/adr/ADR-0162-the-windows-service-starts-a-windowless-daemon.md` | **new** — decision and alternatives |
| `docs/working/nekotui-rs-iteration-61-working.md` | §11 continuation log, verification table, Windows acceptance steps |
| `CHANGELOG.md`, `packaging/windows/README.md`, handbook §12.6, this report | documentation |

### 8.3 Why a second binary and not a configuration change

`<Hidden>` hides the *task*, not a console window; an S4U principal abandons the
`InteractiveToken` contract; `FreeConsole` needs `unsafe`, which the workspace forbids outright;
`conhost --headless` is version-dependent; a script launcher adds a dependency and a lifecycle that
does not track the daemon. A GUI-subsystem executable is the one spelling of "no console, ever"
that the platform itself guarantees. The full table is `ADR-0162` and the working document §10.5.

### 8.4 Checks

| Gate | Result |
| --- | --- |
| `cargo fmt --all -- --check` | **pass** |
| `cargo check --workspace --all-targets --locked` | **pass** |
| `cargo check --workspace --all-features --locked` | **pass** |
| `cargo test --workspace --locked --no-fail-fast` | **1570 passed / 10 failed / 6 ignored** |
| Failure attribution | all 10 fail identically on the clean tree (`git stash` + rerun): 4× `identity`/`owner_lock`, 2× `warp::engine`, 4× `zapret::lan_relay` — the sandbox refuses `ps` and socket binding here. **0 introduced** |
| `cargo test -p neko-platform` service tests | **15 passed** — including the five that previously only compiled on Windows, plus restart-on-failure order, command read-back, case-insensitive comparison |
| `cargo check -p neko-platform -p neko-runtime --all-targets --target x86_64-pc-windows-msvc` | **pass** — the Windows arms type-check for real (rustup 1.98.1 toolchain, scratch `CARGO_TARGET_DIR`) |
| `cargo check -p nekotuid --target x86_64-pc-windows-msvc` | **not run** — `libsqlite3-sys` (bundled) needs a Windows C toolchain; the binary's only Windows surface is the `cfg_attr` attribute plus the already-checked library |
| `cargo clippy -p neko-platform -p neko-runtime -p nekotuid --all-targets --no-deps -- -D warnings …` | findings only in files this change did not touch; none in `service.rs`, `recovery.rs`, `nekotuid/*` (pre-existing debt, as at `HEAD`) |
| `python scripts/verify-static.py` | **235 passed, 0 failed, 1 warned** (the known hygiene notice) |

The cross-compile check earned its keep: it caught a duplicate definition of `windows_task_xml`
(the query helper vs the builder) that is invisible on macOS and a hard error on Windows. The
query helper is `query_windows_task_xml()`.

### 8.5 Limits

- **A task installed by the previous build keeps pointing at `nekotuid.exe run`** until the service
  is installed again. The snapshot now reads the registered `<Command>` back, so the stale
  registration is visible instead of silent; reinstalling (`Install service` in the TUI, or
  `nekotuid service install`) replaces it via `/F`.
- **`service stop` on Windows is a hard stop.** Windows has no signal a terminated task can
  handle, so the engines are stopped by the next start's recovery rather than by the daemon's
  shutdown. macOS/Linux still stop their own runtime on `SIGTERM`. `ADR-0162` documents this.
- **`status()` still reports `InstalledStopped` for a registered Windows task** — unchanged,
  pre-existing (§6 of the original report).
- **The restart policy is a schema-ordered XML element** that only a live `schtasks /Create` can
  accept or reject; the order is pinned by a unit test, and a rejection would fail the install
  loudly, not silently.

### 8.6 Live Windows acceptance (not run — needs a Windows host)

```bat
just package-windows
dist\windows-amd64\nekotuid.exe service install
schtasks /Query /TN NekoTUI\nekotuid /XML     :: command = ...\nekotuid-background.exe, RestartOnFailure PT1M/3
schtasks /Run /TN NekoTUI\nekotuid            :: no console window may appear
:: close every terminal; service status must keep answering
taskkill /IM nekotuid-background.exe /F       :: the daemon must come back (bounded: 3 attempts / 1 min)
just run-package                              :: after a killed daemon, the app must still open (recovery)
dist\windows-amd64\nekotuid.exe service stop && dist\windows-amd64\nekotuid.exe service stop
dist\windows-amd64\nekotuid.exe service uninstall
schtasks /Query /TN NekoTUI\nekotuid          :: exit 1 — the task is gone
```

The full procedure, including the migration note for the already-registered task, is the working
document §11.8.

---

## 9. Follow-up from live acceptance: flashing consoles, a task that would not start, and a `taskkill` dialog at shutdown

**Status:** `SUCCESS` (code, tests, MSVC cross-check, docs). The live Windows acceptance remains
open and now includes §9.6. `ADR-0163` is the decision record; the working document §11.9 is the
continuation log with the full verification table.

### 9.1 The report (2026-10-23, after the §8 build was accepted)

> переключение на бекенд сервиса — вроде работает, но каждые ~3-5 секунд появляются и быстро
> скрываются **два** отдельных окна терминала (только в режиме фонового движка; в embedded чисто).
> Переключились на фон → назад на временный → ещё раз на фон: `Error:
> C:\Windows\System32\schtasks.exe command failed with exit code: 1`. И при каждом выключении
> компьютера — `taskkill.exe — Ошибка приложения (0xC0000142)`.

Three independent defects:

| # | Observation | Root cause |
| --- | --- | --- |
| 1 | Two flashing consoles every ~3-5 s, daemon mode only | The windowless daemon gives every console child a visible window unless `CREATE_NO_WINDOW` is set. The periodic spawner is the TUI's five-second router probe → the daemon's carrier read → `wsl.exe`/`docker.exe` (`carrier.rs`, all four `Command::new` unflagged; two spawns per tick = the discovery pair). The same class of gap sat under the service layer: `run_quiet_with_env` (every `schtasks`) and Xray config validation. Embedded mode inherits the TUI's console, hence clean. |
| 2 | The second switch to background fails (`schtasks exit 1`) | The temporary-engine switch disabled the task (`/Change /DISABLE`); `schtasks /Run` **refuses a disabled task**, so `service::start()` failed on exactly the state the previous switch produced. |
| 3 | `taskkill.exe 0xC0000142` dialog at every shutdown | The windowless daemon's only possible console events are `CTRL_LOGOFF`/`CTRL_SHUTDOWN`; the graceful teardown then spawned console children — the WARP sidecar's `terminate()` used a bare `taskkill` from `PATH`, no flags — into a dying session, where each child fails DLL initialization and Windows shows the loader dialog. The teardown is moot: logoff kills every process in the session anyway. |

### 9.2 What changed

| File | Change |
| --- | --- |
| `crates/neko-platform/src/process.rs` | `run_quiet_with_env` applies `no_console_window` — the choke point for every platform-helper spawn (`schtasks` included) |
| `crates/neko-platform/src/service.rs` | `start()` runs `/Change /ENABLE` (best effort) before `/Run` — the Windows spelling of the macOS `bootstrap`+`kickstart` re-arm |
| `crates/neko-runtime/src/warp/engine.rs` | `terminate()` uses `%SystemRoot%\System32\taskkill.exe`, never `PATH`, with `CREATE_NO_WINDOW` |
| `crates/neko-runtime/src/zapret/carrier.rs` | `run_program`, `detect_wsl`, `wsl_docker_answers` set the flag |
| `crates/neko-runtime/src/xray/mod.rs` | config validation sets the flag |
| `bins/nekotuid/src/lib.rs` | the windowless binary skips the graceful stop on the shutdown signal and exits; the console binary keeps it |

### 9.3 Checks

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | clean (run last) |
| `cargo check --workspace --all-targets --locked` and `--all-features` | clean |
| `cargo test --workspace --locked --no-fail-fast` | 1570 / 10 / 6 — the 10 are §8.4's pre-existing environmental set, reproduced on the clean tree; 0 introduced |
| `scripts/verify-static.py` | 235 / 0 / 1 (known hygiene notice) |
| Clippy attribution | 429 pre-existing findings at `HEAD`; **0** on lines added in this change |
| MSVC cross-check (`neko-platform`, `neko-runtime`, all targets, rustup 1.98.1) | clean; scratch target dir deleted after |

### 9.4 Limits

- The five-second router probe still spawns the container CLI on the read path; only its
  visibility is gone, the cadence is deliberate.
- The console `nekotuid run` keeps the graceful stop on `CTRL_LOGOFF` (it is indistinguishable
  from a person's Ctrl+C there); that binary is a foreground dev mode.
- A `0xC0000142`-class loader dialog cannot be suppressed per child without `unsafe` FFI; the fix
  removes the spawn, not the dialog.

### 9.5 Live acceptance additions (joins §8.6 / working doc §11.9)

```bat
:: engine on the background service: no console window may flash for ~2 minutes
:: background (b) -> temporary (b) -> background (b): every switch must succeed
:: with the engine on the background service, shut the PC down: no taskkill dialog
```
