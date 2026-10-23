# Iteration 61 — a per-user Windows daemon is installed without elevation

Living document for iteration 61. Started from `HEAD` `7539b80` ("Merge pull request #5 from
vrubzov1957/feat/interface-lan-stabilize-20261023") on branch
`fix/windows-service-install-20261023`. The working tree was clean.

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
