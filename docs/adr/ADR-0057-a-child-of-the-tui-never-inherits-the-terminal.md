# ADR-0057: A child of the TUI never inherits the terminal

Status: Accepted
Date: 2026-09-30

Relates to: **ADR-0037** (the raw-tier UI must not claim a state it is not in). That ADR is about the
product not *saying* something untrue. This one is about the product not *being shown* something it did
not draw — the same commitment to the frame meaning what it looks like it means.

## Context

A user reported that pressing `d` — install or change the service — wrecked the interface: rows shifted
and duplicated, the string `Could not find service "app.nekotui.nekotuid" in domain for user gui: 501`
appeared in the middle of the frame, the header and hotkey bar disappeared, and the server list ended up
where the header had been. The service itself installed and stopped correctly. Only the picture broke,
and only a restart of the TUI repaired it.

The cause is one line of Rust that is correct in every other program: `std::process::Command::status()`
(and `tokio::process::Command::status()`) **inherit the parent's stdin, stdout and stderr**. That is the
right default for a command-line tool — the child's output belongs on the terminal the user is looking
at. It is the wrong default here, and not marginally: the TUI renders on the **alternate screen** with
**raw mode** on, so the terminal is not a stream of text that a child may append to. It is a canvas that
`ratatui` owns and repaints by computing a **diff** against the buffer it believes is on screen.

A child that writes one byte into that canvas invalidates the premise of the diff. The frame scrolls,
the terminal's cursor moves to a place the buffer does not describe, and every subsequent repaint draws
the correct frame into the wrong place. That is exactly the reported symptom: the shift, the duplication,
and the displaced regions are one misplaced repaint, not several bugs.

The reported string is `launchctl`'s own diagnosis, and it is produced by **polling**, not by the `d`
keystroke alone:

* `service::status()` runs `launchctl print gui/<uid>/app.nekotui.nekotuid` and reads the exit status.
  When the job is not loaded — the normal state of a machine that never installed the service — the
  command fails and prints that sentence to **stderr**. `status()` is reached from the service-status
  poll, which the TUI runs periodically and on `Action::Service`, `Action::Engine` and `Action::Autostart`.
* `service::command()`, which `install`/`start`/`stop`/`uninstall`/`set_autostart` all go through, is the
  site the `d` keystroke actually reaches: `launchctl bootout`/`bootstrap`/`kickstart` are talkative on
  both streams.
* The same shape exists on the other platforms (`systemctl --user is-active`, `--user is-enabled`) and in
  a dozen more places: the `sudo -n -v` probes, the `pkexec setcap`, `gsettings set`, the Windows
  `cmd /C exit 0`, and the `/bin/kill` calls in the runtime.

The sweep found **fifteen** such call sites across seven files. They are one defect with fifteen authors,
which is why the fix is one helper rather than fifteen edits.

## Decision 1 — one function is the only way this product runs a child

`neko_platform::process::run_quiet` runs a program to completion with `stdin(null)`,
`stdout(piped)` and `stderr(piped)`, and returns the captured `Output`. `run_quiet_with_env` adds an
environment; `run_quiet_at` is the same for a program named as a string literal. Every one of the fifteen
sites is routed through one of them.

The name says the rule. "Quiet" is not an aesthetic preference — it is the property that makes the frame
trustworthy: **no child of this application may write to the terminal the application is drawing on.**

`stdin` is `/dev/null` for a second reason that is not about rendering at all: a child that inherits
stdin can consume the user's keystrokes, and a keystroke the child eats is a keystroke the TUI never
sees. Null stdin makes that impossible rather than unlikely.

## Decision 2 — the text is not discarded, it is moved

Capturing stderr would be a regression if it meant losing the diagnosis. It does not:
`process::stderr_text(output)` returns the child's trimmed stderr, and the callers that used to let it
land in the frame now put it in the **`detail` of the error they return**. `launchctl`, `systemctl` and
`pfctl` all put their explanation on stderr and nothing on stdout, so a failure that reported only the
exit status would throw away the one sentence that says what went wrong.

This is the difference between the old behaviour and the new one stated as a rule: the child's words
used to appear *wherever the cursor happened to be*; they now appear *in the error the user is shown*,
which is where a diagnostic belongs. A poll that is *supposed* to fail — probing whether a job is loaded
is supposed to fail when it is not — is still not an error: a non-zero exit status is returned to the
caller, which decides what it means.

## Decision 3 — the interactive prompt is captured too

The one site where capturing output looks wrong is `sudo -A -v`, the askpass authorization. It is not
wrong: the password dialog is `osascript`, which is what `SUDO_ASKPASS` exists for, and the password
never travels on the standard streams. Capturing them therefore costs the prompt nothing, and it buys
that a *denied* authorization cannot scribble `sudo:` diagnostics into the frame — which is the same
defect in the one place a user would be least able to see past it.

## Decision 4 — the rule covers background threads, not only keystrokes

The worst instance is not on a keystroke path at all. The `sudo` lease keepalive runs `sudo -n -v`
**every sixty seconds, forever**, and on an expired lease that prints `sudo: a password is required` to
stderr. A background thread the user never asked for anything was writing into the frame on a timer,
which is the "it happens on its own" half of the report and is diagnosed separately in ADR-0058.

A rule that said "the TUI must not let a child write to the screen" and stopped at the keystroke paths
would have missed this. The rule is stated over the *terminal*, so a thread is covered by the same
sentence as a keystroke.

## Consequences

**Positive.** The frame means what it looks like it means: nothing the product did not draw can appear in
it. The failure is fixed at its cause rather than papered over with a `terminal.clear()` after each
system action, which would have hidden the symptom and left the class of defect in place — a
`clear()`-and-repaint is also a visible flicker on every service poll.

**Positive.** Diagnostics that used to flash past in the frame, or be lost in it, are now attached to the
error object and survive into the message the user reads.

**Negative.** A child whose output a *user* would want to watch live — there is none today, because every
child here is a control-plane tool the product calls on the user's behalf and not a command the user
asked to run — would now have to be given a pty explicitly. That is the correct cost: an interactive
child in a TUI is a designed thing (a suspended TUI, a restored terminal, a documented key), never a
side effect of forgetting to set a `Stdio`.

**Neutral.** `spawn_exact` already piped both streams and is unchanged; the sites that need a live child
(the runtime's own supervised processes) go through `supervisor`, not through this helper, and they are
given null stdio for the same reason.

## References

* `crates/neko-platform/src/process.rs` — `run_quiet`, `run_quiet_with_env`, `run_quiet_at`,
  `stderr_text`, and the module-level explanation of the alternate screen and the diff repaint.
* `crates/neko-platform/src/service.rs` — `status`, `autostart_enabled`, `command`, and the
  `launchctl`/`systemctl`/`schtasks` callers; `command` now returns the child's stderr as the error's
  `detail`.
* `crates/neko-platform/src/elevation.rs` — the `sudo -n -v` probes, the askpass, and the keepalive.
* `crates/neko-platform/src/system_proxy.rs`, `identity.rs`; `crates/neko-runtime/src/xray/mod.rs`,
  `supervisor.rs`, `recovery.rs` — the remaining sites.
* ADR-0058 (the background reconcile, the other half of the same report).
