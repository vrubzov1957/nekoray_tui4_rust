# Iteration 61 — Windows Install service works without elevation, and autostart reads back honestly

**Status:** `SUCCESS` (code, unit tests, a full workspace test run, and a live install/uninstall pass
as a non-elevated Windows user).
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
