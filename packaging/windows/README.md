Windows packaging installs the normal daemon as a per-user Task Scheduler LogonTrigger with a limited token. The daemon's registration is written as a **user-scoped XML task definition** and handed to `schtasks /Create /XML` (ADR-0161); it deliberately does not use the `/SC ONLOGON` keyword, which Task Scheduler gates behind an administrator. `nekotui-win-helper.exe` is reserved for per-session elevated TUN supervision and rejects non-TUN invocation shapes. The bootstrap does not auto-install an elevated service.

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
