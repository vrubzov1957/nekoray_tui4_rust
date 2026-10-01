# ADR-0009: Windows TUN privilege boundary
Status: accepted
Date: 2026-09-03

## Decision
The only elevated Rust component is a per-session narrow TUN supervisor. It may launch only the bundled sing-box with an owned config under the runtime root and must not become a general privileged command channel.

## Implementation notes (2026-10-02): deviations from handbook §12.6

The handbook §12.6 sketches a ten-step design. The implementation follows its
**structure** — per-session supervisor, named pipe, token handshake, config-path
validation, fixed `sing-box run -c <path>` argv, pid/start-identity/readiness
reported over length-prefixed JSON — but deviates in five places. Each deviation
is recorded here with the reason, because a handbook line that the tree does not
follow is worse than no line at all.

1. **The elevator is `elevated-command`, not `runas`.** §12.6 names
   `ShellExecuteExW` with the `runas` verb, whose obvious wrapper is the `runas`
   crate. `runas` **cannot build on this platform**: it depends on
   `which ^4.3` → `rustix ^0.38`, and `rustix 0.38`'s build script spawns `rustc`
   with a piped stdin, a spawn that fails with `ERROR_PIPE_BUSY`
   (`Os { code: 231 }`). This was confirmed in a minimal reproducer containing no
   other dependency, so it is the dependency chain and not this tree.
   `elevated-command 1.1.3` wraps the older `ShellExecuteW` safely (MIT; Windows
   deps `winapi 0.3.9` + `windows 0.52`) and builds cleanly. Its "user said no"
   signal is `SE_ERR_ACCESSDENIED` (5) rather than `ERROR_CANCELLED` (1223); both
   map to `TunAuthorizationRequired`. The workspace forbids `unsafe` outright, so
   an in-tree wrapper is not an option. See `crates/neko-platform/Cargo.toml` and
   the `tun_helper_ipc` module docs.

   *Correction (2026-10-02, later the same day):* an earlier revision of this note
   claimed `rustix 1.1.4` (also in the tree) was unaffected. That is **wrong** —
   it fails here too, the same way and for the same reason. Any crate whose build
   script spawns a piped `rustc` fails on this machine, which is why
   cross-checking the macOS/Linux targets from here is limited: it is an
   environment property, not a property of `rustix 0.38` specifically. The choice
   of `elevated-command` stands, because it is what builds and does the job.

2. **The token travels by file, not argv.** §12.6 step 3 passes the pipe name and
   config path on the helper's command line and keeps the token to the handshake.
   The token is read from `<config>.token` beside the config instead, and the
   reason is that a Windows process's command line is readable by any process on
   the machine (`wmic process get commandline`, `Get-CimInstance Win32_Process`).
   The pipe name is not secret, so a token on argv would be a token in the clear;
   the token file sits under the validated runtime root and inherits the caller's
   ownership guarantee.

3. **The helper connects; the daemon listens.** §12.6 step 4 has the helper
   connect, which is what is implemented — called out only because it is the
   *reason* the helper cannot be a general command channel: it never creates a
   pipe, so no other process can speak to it. The daemon creates the pipe with
   `first_pipe_instance(true)`, so a squatter cannot have created it first.

4. **sing-box output goes to a file the supervisor tails.** §12.6 is silent on
   child output. It is redirected to `<config>.helper.log` and tailed by the
   supervisor, not streamed over the pipe: the pipe's default security descriptor
   may be readable by another session on the machine, and sing-box's diagnostics
   can be verbose. The tail is incremental (a growing offset) and applies the
   same redaction as the other platforms' stdout/stderr capture.

5. **The ownership check is `%LOCALAPPDATA%` + no-`unsafe`, not an ACL read.**
   §12.6 step 4 asks the helper to validate "the file owner is expected user".
   On Unix the equivalent is `mode & 0o077 == 0` (see `nekotui-helper`). On
   Windows, reading a security descriptor with `GetNamedSecurityInfo` is
   `unsafe`, which the workspace forbids; hand-rolling a safe wrapper would put a
   security-critical parser inside an elevated binary, which is the opposite of
   this ADR's "narrowest possible privileged component". The implemented check is
   instead: the runtime root is the one `AppPaths` resolves (under
   `%LOCALAPPDATA%\NekoTUI\runtime`, whose ACL inherits from the profile), the
   config is canonicalized strictly inside it, and the root is refused if it
   falls under `%SystemRoot%`. This is genuinely weaker than an ACL read.

### The plane-switch hang, and the two design errors behind it (2026-10-02)

The first working end-to-end run reached the UAC prompt, was authorized, and then
**hung the TUN plane switch permanently** — the header never lit, no traffic was
captured, and the TUI said "a plane switch is already in progress…" forever. Two
independent mistakes caused it, and both are recorded because each is a trap the
same code could fall into again.

1. **A successful launch is not an exit.** `ShellExecuteW(runas)` — which
   `elevated-command::Command::output` calls — returns **as soon as the elevated
   process has been created**. It does not wait for it and it does not report its
   exit. The handshake raced the launch against `pipe.connect()` and treated
   *either* resolution as decisive, so the launch (which resolves the instant the
   prompt is answered) almost always won against the helper's own start-up, and
   the session was aborted as "the TUN helper exited before connecting to its
   pipe" while it was in fact starting correctly. The fix: only a launch
   **failure** (`TunAuthorizationRequired`, `ExternalProcessFailed`) is
   decisive; a success merely shortens the connect window to `READY_TIMEOUT`,
   because the prompt is then known to be answered. The classification lives in
   `tun_helper::classify_launch` so it is unit-tested rather than inferred.

2. **A write to an unconnected pipe server does not fail, it waits.** The
   failed-start path wrote `Stop` to the pipe to avoid orphaning a helper. On
   Windows a `NamedPipeServer` created by tokio with no client attached accepts
   that write into a wait (`ERROR_PIPE_LISTENING` surfaces as `Poll::Pending`),
   so the write never returned and the *error* path became the hang: the TUI's
   `PendingWork::plane_in_flight()` stayed true forever, which is precisely the
   permanent notice. The fix: `HelperSession` records `connected`, the cleanup
   only writes when a client is attached, and even then under `STOP_TIMEOUT`.

A third latent instance of the same class was closed while it was being looked
for: the post-connect `Hello`/`Accepted` exchange had **no** deadline, so a
connector that attached and then went silent would also have held the switch
open. It is now bounded by `READY_TIMEOUT`, matching the readiness wait.

Two lessons the design takes from this, both now enforced in code rather than
noted: **every** await on the helper is bounded by some timeout, and **nothing**
in the success path is inferred from the launcher, whose only trustworthy output
is "the process now exists".

### The helper that refused its own runtime root (2026-10-02)

With the hang closed, the symptom changed rather than cleared: the UAC prompt was
shown and answered, the UI said "plane scheduled", and nothing further happened —
no TUN header, no capture, and no error line anywhere in the log. The supervisor
had stopped hanging, so it was now *failing*, but silently.

A UAC-free probe (`tools/helper-probe`, a throwaway harness that drives the same
pipe protocol with an ordinary `std::process::Command` instead of
`ShellExecuteW`) reproduced it in one step and printed the helper's own stderr:

```
Error: the runtime directory \\?\C:\Users\…\runtime is not this installation's own C:\Users\…\runtime
```

The cause is the **`\\?\` verbatim prefix**. `std::fs::canonicalize` on Windows
returns a *verbatim* path, while `AppPaths::resolve` builds its runtime root from
`%LOCALAPPDATA%` and carries no prefix. `owned_private_dir` canonicalized its
argument but compared it against the raw `AppPaths` path, so the two spellings of
the **same directory** were never `==`, the ownership check rejected the helper's
own root, and the elevated helper exited before it ever connected — leaving the
supervisor to fail on the connect with nothing to report.

Three fixes, all on the helper side:

1. **Normalize both sides of the comparison.** The check now canonicalizes the
   `AppPaths` path as well, so raw and verbatim spellings agree. It is factored
   into `same_location`, a pure function, precisely so the bug has a unit test
   that does not need a UAC prompt or an environment variable to reproduce.
2. **Canonicalize `dir` in `inside` too.** `starts_with` against a
   non-canonical directory fails *silently*, turning a valid config into a
   confusing "outside the runtime directory"; canonicalizing both sides closes
   the same trap at the second call site.
3. **Report failures instead of dying.** `main` now wraps `spawn_sing_box` and
   sends the protocol's `Error { phase, message }` before returning on failure.
   Before this, any post-handshake error killed the process and the supervisor saw
   only EOF, which it can report only as "the helper closed the pipe…". With the
   fix the supervisor's own error is the helper's sentence — verified by pointing
   the probe at a helper with no sibling `bin/sing-box.exe` and receiving
   `the TUN helper failed during spawn: the bundled sing-box.exe is missing at …`.

The probe then completed the **entire** protocol unelevated — connect → `Hello` →
`Accepted` → `Ready` → `Stop` → `Stopped` — which is the first confirmation that
the IPC works end to end. The only thing it cannot exercise is the wintun adapter
itself, which is denied without elevation by design (`configure tun interface:
Access is denied`), so the elevated toggle remains the user's to confirm.

### Residual risks

- **Install-directory swap.** Anyone who can write the directory holding
  `nekotui-win-helper.exe` can replace it, and the kernel elevates the
  replacement after the user answers the prompt. This is identical to the
  Unix setuid helper's residual risk (ADR-0056) and has the same remedy: install
  to a protected location. A per-session prompt cannot fix it.
- **The profile-directory ACL is assumed, not verified.** Deviation 5 above. A
  caller who had somehow made their own profile directory writable by other
  interactive accounts would be read by the helper from there.
- **`Stop` is not authenticated.** After the handshake the pipe carries the
  session's messages, and a `Stop` is obeyed. This matches §12.6 (the pipe is
  created with a current-user DACL), but it means the security of the channel
  rests on the pipe's DACL rather than on the token continuing to be checked.

### What remains unchanged on macOS and Linux

Every new item is behind `#[cfg(windows)]`, on both the helper side
(`crates/neko-runtime/src/tun_helper.rs`, `bins/nekotui-win-helper/`) and the
platform side (`elevation::windows_tun_helper_command`, `tun_helper_ipc`'s Win32
half). `elevation::tun_command`'s Unix branches are untouched; its Windows branch
now returns an `Internal` error pointing at `windows_tun_helper_command`, because
a per-session launch needs the pipe name that `tun_command`'s signature does not
carry — and changing that signature was rejected precisely to keep the Unix
callers byte-identical. The `neko-platform::tun_helper_ipc` module splits
correctly: the wire protocol (tags, `Message`, `decode`, token helpers) is
platform-neutral and compiles everywhere; only the Win32 frame I/O and the
`runas` call are gated. `neko-runtime::tun_helper` is gated wholesale.

