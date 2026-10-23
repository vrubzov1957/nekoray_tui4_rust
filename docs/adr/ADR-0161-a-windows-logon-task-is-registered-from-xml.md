# ADR-0161 — a per-user Windows daemon is registered from a user-scoped XML logon task

Status: Accepted  
Date: 2026-10-23

## Context

`neko-platform` installs the Windows daemon as a per-user Task Scheduler entry, not as an SCM
service. `ADR-0007` and the implementation handbook §12.6 require a `LogonTrigger` for the current
user with a limited interactive token (`InteractiveToken`, `LeastPrivilege`). Installation must work
from the unprivileged TUI and from `nekotuid service install`.

The implementation used:

```
schtasks /Create /F /SC ONLOGON /RL LIMITED /TN NekoTUI\nekotuid
         /TR "\"<absolute nekotuid.exe>\" run"
```

On a normal non-elevated Windows 11 session this fails:

```
C:\Windows\System32\schtasks.exe command failed with exit code: 1
ERROR: Access is denied.
```

The failure was reproduced with temporary task names. `/SC ONCE` and `/SC DAILY` succeed in the same
session; `/SC ONLOGON` fails in the root folder and in the `NekoTUI` folder, with and without `/RU`
or `/IT`. `schtasks /SC ONLOGON` builds an *unscoped* logon trigger, and Task Scheduler requires
administrator rights for that form. The grant is not the folder and not `/RL LIMITED`.

The same Task Scheduler service accepts the user-scoped spelling from XML. A task created with

```
schtasks /Create /XML <task.xml> /TN <name>
```

whose `<LogonTrigger>` names the current user, and whose `<Principal>` uses `InteractiveToken` and
`LeastPrivilege`, registers without elevation. `/Change /ENABLE|/DISABLE`, `/Run`, `/End`, `/Query`
and `/Delete` also work on that task from the same session.

A second defect was hidden behind the first. Once `/Create` succeeded, `perform(Install)` failed at
`set_autostart(true)`, which called `schtasks /Enable` — a verb that does not exist. Task Scheduler
answered `Invalid argument/option - '/Enable'`; `perform(Install)` then uninstalled the task it had
just created. The valid operation is `schtasks /Change /TN <name> /ENABLE|/DISABLE`. The installation
fix is therefore two commands, not one: the user-scoped registration and the correct enable/disable
form.

A third defect was in the read-back. `autostart_enabled()` looked for the literal
`<Enabled>true</Enabled>` in `schtasks /Query /XML`, but `<Enabled>` is optional in the Task
Scheduler schema and defaults to true. An enabled task is written **without** the element, so the
predicate reported a successful install as disarmed. A disabled task is written with
`<Enabled>false</Enabled>`; that is the only value that means "off".

## Decision

1. **Register `NekoTUI\nekotuid` from a task-XML definition.** `install` writes a temporary UTF-16
   XML document and passes it to `schtasks /Create /F /TN NekoTUI\nekotuid /XML <path>`. The
   temporary file is removed after the command, whether it succeeded or failed.

2. **The XML scopes the trigger and the principal to the current user.** Both the `<LogonTrigger>`
   and the `<Principal>` carry `%USERDOMAIN%\%USERNAME%`. The principal is
   `<LogonType>InteractiveToken</LogonType>` with `<RunLevel>LeastPrivilege</RunLevel>`. This is the
   Task Scheduler representation of "my logon, my limited token" that the product already promises.

3. **The action is the exact daemon entrypoint.** `<Command>` is the absolute `nekotuid.exe` path and
   `<Arguments>` is `run`. XML escaping is applied to the path and the user name, so a path with
   `&` is still one command. This preserves `ADR-0018`'s absolute-existing-file contract and avoids
   the `/TR` quoting layer.

4. **The definition states the daemon's runtime policy.** `MultipleInstancesPolicy` is `IgnoreNew`,
   the execution time limit is `PT0S` (no limit), and the task is allowed to start and keep running
   on battery. A proxy daemon is not a maintenance job for a plugged-in desktop.

5. **The task name stays unchanged; autostart uses the valid `/Change` form.** `status`, `start`,
   `stop`, `uninstall` and `set_autostart` continue to address `NekoTUI\nekotuid`.
   `set_autostart` invokes `schtasks /Change /TN NekoTUI\nekotuid /ENABLE|/DISABLE`, because
   `schtasks /Enable` and `/Disable` are not top-level verbs. The `/XML` form creates the `NekoTUI`
   folder automatically when it is absent, so no separate folder-creation step is introduced.

6. **The enabled read-back follows the schema default.** `<Enabled>` is optional in Task Scheduler's
   XML and defaults to true; an enabled task omits it. `autostart_enabled()` therefore treats only
   `<Enabled>false</Enabled>` as disarmed, so a freshly installed task reads back as enabled.

7. **PowerShell is not a runtime dependency.** The XML is built and written by Rust. The only
   external process remains `schtasks.exe`.

## Consequences

- **Install service works without elevation.** The reported path (`just run-package` → Install
  service) now follows the same privilege model as the documentation: a per-user task with a limited
  interactive token. No UAC prompt is needed for the normal daemon.
- **The task is still a logon task.** It runs when the user logs on (or when `service start` is
  invoked); it is not a boot-time or machine-wide service. That is the intended product contract.
- **The trigger is narrower than before.** The old `ONLOGON` keyword described a trigger for any
  user, even though the task was meant for one. The XML names the user explicitly, which is both
  what makes it installable and what it always meant.
- **The autostart toggle is now a real command.** The old `/Enable` / `/Disable` spelling was
  rejected by Task Scheduler; because `perform(Install)` uninstalls on an enable failure, it was
  invisible until the registration itself started succeeding. A unit test now pins the `/Change`
  form.
- **The autostart indicator is honest.** Reading `<Enabled>true</Enabled>` was wrong for the
  schema's default-enabled representation. The new predicate is pinned by a test with both the
  omitted element and `<Enabled>false</Enabled>`.
- **A task installed by a different Windows account may need that account or an administrator to
  replace.** `/F` can overwrite a task only when the current user may write it. The reported failure
  is the standard-user path, which this ADR fixes; the cross-account migration is recorded as an
  edge rather than hidden.
- **The XML tests are deterministic.** The task-XML builder is a pure function, so the user scope,
  the limited principal, the absolute command and the escaping are pinned without touching Task
  Scheduler. A live install is the acceptance evidence in the iteration report.
- **The TUN helper and the DNS guard are not changed.** They are separate privilege classes and may
  legitimately require elevation; this ADR only covers the normal per-user daemon.
