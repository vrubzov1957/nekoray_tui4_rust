Windows packaging installs the normal daemon as a per-user Task Scheduler LogonTrigger with a limited token. The daemon's registration is written as a **user-scoped XML task definition** and handed to `schtasks /Create /XML` (ADR-0161); it deliberately does not use the `/SC ONLOGON` keyword, which Task Scheduler gates behind an administrator. `nekotui-win-helper.exe` is reserved for per-session elevated TUN supervision and rejects non-TUN invocation shapes. The bootstrap does not auto-install an elevated service.

The task's action is **`nekotuid-background.exe run`** (ADR-0162): the windowless build of the same daemon. Task Scheduler starts its action in the interactive session, and a console-subsystem program started there gets a console window — closing that window killed the daemon and left its engines running, which is what the windowless binary removes by construction. `nekotuid.exe` remains the console CLI and the interactive `run`. The task also carries `<RestartOnFailure>` `PT1M`/`3`: a crashed daemon comes back a bounded number of times, and `schtasks /End` (the `service stop` path) is not a failure and does not restart. At logoff or shutdown the windowless daemon exits without a graceful teardown (ADR-0163): the session ends for every process in it, and the next start's journal recovery handles the aftermath — no `taskkill.exe` error dialog on the way out. `service start` re-enables a task the temporary-engine switch had disabled before running `/Run`, which is what makes background → temporary → background switching work repeatedly.

A bundle must carry `nekotuid-background.exe`; `package.ps1`, `run-package.ps1`, `install.ps1`, `archive-release.py` and `verify-release-bundle.py` all refuse an incomplete one. A task installed by a build older than ADR-0162 still points at `nekotuid.exe run` and keeps the console window until the service is **installed again** (the TUI's Install service action, or `nekotuid service install`) — the service panel's registered-program read-back shows which command the task starts.

The task's autostart is toggled with `schtasks /Change /TN NekoTUI\nekotuid /ENABLE|/DISABLE`, not with the nonexistent top-level `/Enable` / `/Disable` verbs.

## The DNS resolver's boot guard

The resolver needs a second, **one-shot** logon entry beside the daemon's. The command below is a
separate entry and keeps the `/SC ONLOGON` keyword; that keyword is an elevated operation, so the
guard is installed with the same privilege as the writes it may need to roll back. The normal
daemon does not go through this form (ADR-0161).

    schtasks /Create /F /SC ONLOGON /RL LIMITED /TN NekoTUI\nekotui-dns-guard ^
        /TR "\"%LOCALAPPDATA%\NekoTUI\current\nekotui.exe\" dns guard --once"

Two things about it are deliberate.

**One-shot, not a service.** The pass puts a machine whose resolver points at a container that is
gone back the way it was found, and it exits; `ONLOGON` with no `/RI` and no restart-on-failure is
the whole schedule. A task that retried would repeat a pass that is idempotent, and a rollback that
failed — no privilege, a backend that refused — would not succeed by repetition. The last run's
result is readable with `schtasks /Query /TN NekoTUI\nekotui-dns-guard /V /FO LIST`, and the exit
status is non-zero only for `RollbackFailed`, the one outcome that leaves the machine pointed at a
resolver that cannot serve.

**`LIMITED`, not `HIGHEST`.** The guard shares the daemon's scope, and the privilege its writes need
comes from the setuid helper (ADR-0056) rather than from the task's own token — the same rule the
TUN side follows. A task that asked for elevation would raise a UAC prompt at every logon, which is
a prompt for something the user already agreed to when they turned the resolver on.

**Ordering.** The guard must run **before** the daemon's task, and the two are not interchangeable:
reversed, the daemon could re-arm the resolver and the guard could then roll back a resolver that is
working. `schtasks` cannot express that ordering, so it is the daemon's own boot pass that tolerates
either order — it re-arms only what the user asked for and what the engine can serve — and the guard
is the belt to that brace. See `dns-subsystem-decision-v1.md` §D8.
