# ADR-0056: One authorization, spent on a setuid helper

Status: Accepted
Date: 2026-09-29

Extends: **ADR-0055**. That ADR decides that the container router's traffic leaves by the physical
interface on macOS, which needs the host's packet filter, which needs root. This one decides how root is
obtained — once, instead of on every launch.

Relates to: **ADR-0014** (the private capability-granted copy on Linux). That mechanism and this one are
the same idea reached two ways: authorize once, then let the kernel rather than a password cache grant
the privilege. Linux has file capabilities and gets the narrow version; macOS has none and gets this.

## Context

Three things this product does need root on macOS: create the TUN interface, load a rule into the packet
filter (ADR-0055), and — on the container track — nothing, because the engine is a Linux container the
runtime starts. The first two went through `elevation::authorize_macos_sudo`: an `osascript` askpass
prompt, then `sudo -n` for the work, with a background thread refreshing `sudo -v` every 60 seconds so
the second and later operations in the same run are free.

That is **one password per application run**, and the reason it cannot be fewer is structural: `sudo`'s
timestamp is the only lease it offers, it is stored per-tty and per-user, and refreshing it is itself a
privileged act. Every launch starts from an expired timestamp and pays the prompt again.

The reference implementation for this product's class of tool (`Throne`) does not pay it again. It
spends the one authorization on `chown root` plus `chmod u+s` of its privileged binary, after which the
kernel grants the privilege and the prompt never returns. The user asked for the same behaviour here,
naming `chown`/`chmod` explicitly.

## Decision 1 — a separate helper binary, not `nekotui` itself

The reference implementation sets the setuid bit on its *core* binary — the whole program that speaks
the protocols, parses configuration and holds a database. That is the thing being avoided here.

`nekotui-helper` is a new binary with **two dependencies** (`anyhow`, `clap`) and no `neko-platform`.
Every crate linked into a setuid binary is code that runs as root on someone else's machine, and the
validation it would have contributed is thirty lines that are written out in the helper instead. The
application keeps its database, its configuration parser and its TUI at the user's privilege.

It is installed as a **sibling of the application** and resolved that way, not through `PATH`. For a
root-owned setuid binary, the one thing an attacker would most like to choose is which copy runs.

## Decision 2 — the verb set is closed, and no executable path comes from the caller

Three operations: `tun` (run the TUN sidecar), `pf-load` and `pf-flush` (the packet filter). There is no
`--exec`, no shell, and no way to reach a program the helper does not itself name.

The rule that carries the most weight is that **the `sing-box` binary is resolved by the helper from its
own directory** — `<helper dir>/bin/sing-box`, the layout the product already ships and `SingBoxResolver`
already looks for — rather than taken as an argument. A setuid helper that runs a program named by its
caller is `sudo` with extra steps: the caller passes `/bin/sh` and is root. The test that pins this calls
`sidecar_binary` in a build with no sidecar and asserts the answer is the "missing" error, which is the
proof that the path comes from the helper and not from an argument.

## Decision 3 — every path the caller names is inside a directory the caller owns and nobody else can write

`owned_private_dir` accepts a directory only if it is absolute, exists, is a directory, has **no group
or other permission bits** (`& 0o077 == 0`), and is **not owned by root**. The checks are repeated on the
canonicalized path, because a symlink is exactly how a validated path becomes an unvalidated one, and
`inside` compares whole path components so `/a/bc` is not taken for `/a/b`.

Those three properties are what make the files the helper reads trustworthy: a `0700` directory owned by
a non-root user is one only that user could have written into, so a configuration found there is that
user's own work and cannot have been placed or edited by anyone else. The anchor name is checked against
an **allowlist** (`A-Za-z0-9`, `/`, `_`, `.`, `-`) rather than a list of forbidden characters, plus a
leading-dash rule — because `-F` is a bare word by any character test and is still a flag to `pfctl`.
That last one was found by a test written for the purpose, not by inspection.

## Decision 4 — the sidecar is `exec`ed, not spawned

`run_sidecar` replaces the helper process with `sing-box` rather than starting it as a child. Two
consequences, and the second is the one that would have been a bug:

* The slot's exit status becomes the **sidecar's**, which is what `poll_exit` reads to decide the plane
  died. Through a wrapper it would be the wrapper's status, and a sidecar that failed to bind would look
  like a helper that exited cleanly.
* The supervisor can still stop it **without privilege**. A setuid process keeps the *real* uid of the
  user who ran it, and a signal is allowed when the sender's uid matches the target's real uid — so the
  ordinary `/bin/kill` reaches a process whose effective uid is root. That is why the TUN command built
  on the helper is `process_privileged: false` while the `sudo` one is `true`: the `sudo` child really is
  owned by another user, and this one is not.

## Decision 5 — the setuid bit is the record of the authorization, and it is self-correcting

`helper_is_privileged()` is "the file exists beside the application, it is owned by `root`, and its
setuid bit is set". All three are needed: a root-owned helper without the bit looks installed and would
run as the calling user, failing somewhere deep with an `EPERM`.

The bit is also what makes the answer correct across updates. Writing a new helper over the old one
clears it — the kernel clears setuid on write — so a replaced binary answers `false` and the caller
offers the one-time authorization again, rather than failing obscurely on a helper that was updated out
from under it.

The install is `chown` **then** `chmod 4755`, and the order is load-bearing: `chown` clears the setuid
bit, so a plan that set the bit first would produce a root-owned, non-setuid helper and the user would be
asked for a password on every run — the exact failure the mechanism exists to remove. The mode is
absolute rather than `u+s` so it cannot inherit a permission the binary should not have; `chmod u+s` on a
`0777` file yields a world-writable setuid binary. Both facts are pinned by tests.

## Decision 6 — what this does not protect, stated where the code is

**A setuid binary is only as trustworthy as the directory holding it.** To replace a root-owned file you
need write permission on the *directory*, not on the file. In a user-writable install — a home directory,
`~/Downloads` — the user can delete the helper and put their own in its place, and the kernel will run
*that* one setuid. Nothing in the helper can detect the swap, because by then the helper's code is not
running.

This is the same property the reference implementation has, and it is the honest boundary of the
mechanism: **it makes re-prompting unnecessary, it does not make a user-owned installation a privilege
boundary.** What the helper's own rules buy is that the *inside* is not exploitable — a closed verb set,
a self-resolved sidecar, validated paths, an allowlisted anchor — so the residual risk is exactly the
integrity of the install directory and nothing more.

A distribution that wants a real boundary installs the product to a root-owned location. A product that
wants one without that constraint would use the **`launchd` daemon** route: a root-owned, root-installed
job that the unprivileged application talks to over a socket, which is privilege separation the way
macOS intends it. The machinery for installing such a job already exists (`nekotui enable`,
`elevation::zapret_daemon_commands`), and the reason this ADR does not take that route is that it is an
IPC protocol, an authorization model for the socket, and a daemon lifecycle — a substantially larger
change than the one that was asked for. It is recorded here as the upgrade path rather than left as an
implicit gap.

## Consequences

**Positive.** The password is asked for **once**, and the authorization survives quitting the
application, rebooting, and updating the application — because the record of it is a file mode rather
than a process-scoped cache. The privileged surface is a two-dependency binary whose entire vocabulary is
three operations, and the application keeps its database and its configuration parser at the user's
privilege.

**Negative.** The residual risk of Decision 6: in a user-writable install the helper is a standing
privilege grant to any local process running as that user. That is a real cost, it is accepted
deliberately, and it is written at the top of the helper's own module documentation rather than only
here, because the person who changes that file needs to read it.

**Neutral.** The `sudo` path is not removed. Every caller falls back to it when the helper is absent or
unprivileged, so a development build, an unpacked tree and a platform where the helper has no work all
behave exactly as before. The helper is an optimisation of the *prompting*, never a requirement for the
operation — which is also what makes it safe to ship a helper that a user may never authorize.

**Neutral.** Linux is unaffected. Its mechanism is ADR-0014's private capability-granted copy, which
already has the "authorize once" shape with a narrower grant (`cap_net_admin`, `cap_net_raw` rather than
full root), and `helper_install_commands` answers "nothing to authorize" there rather than inventing a
second mechanism for the same problem.

## References

* `bins/nekotui-helper/src/main.rs` — the verbs, the four rules and the fifth limit in the module
  documentation, `owned_private_dir`, `inside`, `sidecar_binary`, `anchor_name`, `run_sidecar`,
  `effective_uid`, and the tests.
* `crates/neko-platform/src/elevation.rs` — `HELPER_EXE`, `helper_path`, `helper_is_privileged`,
  `helper_install_commands`, `helper_install_commands_for`, and the two consumers
  (`tun_command`, `tun_bypass_commands`).
* `bins/nekotui/src/main.rs` — `helper_command`, the `nekotui helper status|install` entry point.
* `tools/xtask/src/main.rs` — the helper is staged into every bundle so the install has one shape.
* `justfile` — `helper-install`, `helper-status`.
* ADR-0055 (the macOS mechanism that needs the privilege), ADR-0014 (the Linux capability copy, the same
  idea reached narrowly), ADR-0044 (the retired `zapretd` daemon, whose job machinery is the launchd
  upgrade path this ADR names).
