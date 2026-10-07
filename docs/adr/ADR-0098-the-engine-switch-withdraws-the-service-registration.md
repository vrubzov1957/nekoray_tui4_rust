# ADR-0098 — the engine switch withdraws the service registration

**Status:** Accepted
**Date:** 2026-10-07
**Introduced by:** iteration 34 follow-up. The user reported: «мы раньше движок сервиса включали, но потом
отключали, и до перезагрузки был отключен. после перезагрузки видимо сервис сам запустился ошибочно, и когда
мы зашли в nekotui он увидел сервис-демон и переключился на него», and asked for it to be fixed so that
disabling the service engine also disables its autostart and nothing is created or started after a reboot while
the last state chosen in the program was embed/temporary.
**Rules invoked:** §25 (no optimistic reporting), §22 п.26 (an unconfirmed thing is marked explicitly),
ADR-0018 (a stable daemon entrypoint; CLI and TUI installation cannot diverge), ADR-0057 (a child of the TUI
never inherits the terminal), ADR-0097 (the daemon can now serve exits, which is what made the daemon worth
finding).

---

## Context

The engine switch has two directions and the product only wrote one of them.

* **To Background** — `service::start()`, which bootstraps and kickstarts the launchd job.
* **To Temporary** — `service::stop()`, which is `launchctl bootout`.

`bootout` removes the job from the current GUI domain and **leaves the plist installed**. That is deliberate and
documented in the code: "stopped now, still eligible at the next login". The gap is that a `LaunchAgent` is
bootstrapped by launchd at **every login because the file is there** — not because anything asked for it then.
So "eligible at the next login" was not a property of the stop; it was an unqualified autostart that the stop
did not touch.

And the one operation that should have withdrawn it did nothing:

```rust
#[cfg(target_os = "macos")]
{
    let _ = enabled;
    return Ok(()); /* LaunchAgent RunAtLoad is the user-login autostart contract. */
}
```

`set_autostart` was a no-op on macOS in **both** directions. So `ServiceAction::DisableAutostart` reported
success while changing nothing, `snapshot().autostart` kept reading `installed && autostart_enabled()` where
`autostart_enabled()` is "the plist exists" — and therefore kept saying `true`.

The consequence is the reported one: the engine was switched to Temporary, the daemon stopped, and the next
reboot started it again. `--auto` prefers a compatible running daemon and falls back to embedded, so the engine
the user had chosen switched itself back to Background.

### What was measured

Against a throwaway `HOME`, so the machine's own registration was never touched:

```
before: app.nekotui.nekotuid.plist
$ HOME=$FAKE nekotuid service autostart off
autostart disabled
after:  []                              ← the registration is gone

$ HOME=$FAKE nekotuid service autostart on
autostart enabled
after:  [app.nekotui.nekotuid.plist]    ← and comes back, correctly spelled
```

The plist written by `on` names `app.nekotui.nekotuid`, carries the daemon's absolute path and `run`, and sets
`RunAtLoad` true. The probe wrote a plist with a unique label first, so even a label-based `bootout` could not
have reached the real job.

## Decision

1. **On macOS, disabling removes the registration.** `set_autostart(false)` boots the job out and then deletes
   `~/Library/LaunchAgents/app.nekotui.nekotuid.plist`. `bootout` comes first so the running process goes with
   the registration rather than being orphaned by it.

2. **Enabling re-installs it.** `set_autostart(true)` writes the plist from `default_daemon_exe()` when it is
   missing and does nothing when it is present. The plist *is* the registration on this platform, so enabling
   is installing — and a machine without a daemon gets a refusal with a reason rather than a plist pointing at
   nothing. This keeps `ADR-0018`'s rule that the CLI and the TUI cannot diverge, because both go through
   `perform`.

3. **The engine switch writes both facts.** Switching to Embedded is `stop()` **and** `set_autostart(false)`: 
   stopped now, and not registered to start later. Stopping alone was a claim about the present that said
   nothing about the next login, which is where the daemon actually came back.

4. **`stop()` is idempotent.** Its postcondition is *the job is not loaded*, and `bootout` reports failure both
   when it could not remove a live job and when there was no job to remove. `mac_job_loaded()` tells the two
   apart, and the `bootout`'s own refusal is returned only when the job survived — so the diagnosis still
   reaches the user, and stopping an already-stopped service is not a failure. That matches `systemctl --user
   stop`, which is what the other platform already did.

5. **`Action::Engine` installs on demand rather than refusing.** The old arm returned
   `install the background service before switching engine` whenever `!installed`. After this ADR the Embedded
   switch *deliberately* leaves the service uninstalled, so that refusal would block the way back for a state
   the product itself had just created. Switching **to** Background now installs a missing registration first;
   switching away needs nothing, because a stop that finds nothing to stop is a stop.

6. **`MAC_LABEL` is one constant.** The label is what `status`, `start`, `stop`, `set_autostart` and the plist
   all address, and a drift would leave a job that is written, listed as not running, and impossible to stop.
   `mac_job_target(uid)` is the one place the `gui/<uid>/<label>` spelling is built.

7. **`RunAtLoad` stays true and the file's existence is the definition of autostart.** See below.

### Rejected alternatives

* **Write `RunAtLoad` false instead of removing the file.** A `LaunchAgent` is *loaded* at every login whether
  or not it is started, and `status()` treats a `launchctl print` that succeeds as running — so the TUI would
  have reported a running background service with nothing behind it, and `--auto` would have tried to reach it
  before falling back. That is the same class of false claim the user was reporting, arriving by a different
  route. There is no key that means "registered but never started".
* **Leave the plist and let the user press the install key again.** The product would be re-arming a
  registration the user asked it to drop, one reboot later, silently.
* **Keep the `!installed` refusal in `Action::Engine`.** It was written when an uninstalled service meant the
  user had never installed one. After decision 3 it also means "the user chose Temporary", so the refusal would
  have turned a working switch into a dead end requiring an unrelated keystroke in between.
* **Make `stop()` remove the plist.** `stop` and `disable` are different operations on every platform this
  product installs onto (`systemctl stop` vs `systemctl disable`, `schtasks /End` vs `/Disable`), and the TUI
  exposes both. Collapsing them would make `ServiceAction::Stop` mean something its name does not say.
* **Disarm only when the switch was made through the TUI.** The engine can also be changed by `nekotuid
  service`, and `ADR-0018` decision 5 exists precisely so the two paths cannot diverge.

## Consequences

* **The engine choice now survives a reboot.** A user who sets Temporary gets Temporary, because there is
  nothing left for launchd to start at login.
* **The service is genuinely uninstalled after a switch to Temporary.** `ServiceSnapshot::installed` and
  `autostart` both read false, which is honest: there is no registered service. Switching back installs one.
* **`DisableAutostart` now means what it says on macOS**, in both directions. `Action::Autostart`'s flash and
  the snapshot it re-reads can no longer disagree with the machine.
* **A user upgrading into this build keeps whatever their plist says.** The fix changes what the product
  *writes*; it does not sweep an existing registration. A machine that already has
  `app.nekotui.nekotuid.plist` keeps starting the daemon at login until the engine is switched to Temporary
  once, or the key is pressed.
* **`com.nekotui.daemon.plist` is not ours.** A stale `LaunchAgent` from an unrelated checkout
  (`~/Dev/nekoray_tui2`) was found in the same directory during the investigation. It is `RunAtLoad` false and
  names a daemon that no longer exists, so it starts nothing, but it is not written or removed by this product
  and no code change here can account for it.
* **The `zapretd` job definitions are unaffected.** They are written without being loaded and are loaded by the
  first daemon-mode enable; this ADR moves only the `nekotuid` registration.
