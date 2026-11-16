# ADR-0202 — the daemon's control files live in the data directory, not in the OS temp directory

**Status:** Accepted (iteration 73).
**Date:** 2026-11-16
**Related:** `ADR-0007` (per-user daemon model), `ADR-0018` (stable daemon entrypoint),
`ADR-0162` (the Windows service starts a windowless daemon), handbook §5.1 (startup order), §7.1
(file locations), §13.1 (discovery/auth), `paths.rs` (`runtime_dir` is derived state).

---

## Context

**The failure.** On 2026-11-16 a packaged run died with `Error: read daemon token`, `Caused by: No
such file or directory`. The machine's own state named the state exactly: a `nekotuid` started on
Nov 13 was still running and still owned the runtime (`runtime-owner.json`), its `daemon.json` was
still beside it, and **`daemon.token` was gone**. Nothing in the repository deletes that file; only
`nekotuid` creates it, once. `$TMPDIR/NekoTUI-<uid>` contains no file older than three days, while
the runtime directory itself dates from two days earlier, so the OS's own reclamation of the
per-user temp tree is what took the token while the process that had minted it kept running.

**Why the two files diverged.** `daemon.json` is rewritten at **every** daemon start; `daemon.token`
is written **once** and thereafter only read. Their ages therefore drift apart exactly when a daemon
stays up for days — the case the product is built for. The record survived the sweep, the credential
did not, and the pair described a daemon that could not be authenticated.

**Why `runtime_dir` was the wrong place for both.** `AppPaths::runtime_dir` is documented as derived
state — losing it costs nothing, because everything in it is re-rendered by the next start (macOS
`$TMPDIR/NekoTUI-<uid>`, Linux `XDG_RUNTIME_DIR/nekotui`). A bearer token is not derived state: it is
minted once and cannot be rebuilt without invalidating every client, which is precisely why the sweep
was able to break the installation. The record is closer to the line, but it names a **live process**
and so must survive for as long as that process does. The Windows layout was never affected only by
accident: `runtime_dir` there is `%LOCALAPPDATA%\NekoTUI\runtime`, a persistent directory.

**What the client did with the state.** It read the record, then read the token with a bare
`Context("read daemon token")` and aborted. Falling back to an embedded runtime would have been
wrong — the live daemon owns the runtime and the owner lock would refuse — but the message described
a file operation rather than a state a person can act on, and it did not name the daemon it belonged
to.

## Decision

**1. The pair moves to the persistent application data directory, on every platform.**
`daemon.json` and `daemon.token` are `data_dir`-rooted (`daemon_file()`, `token_file()`), beside
`config-v1.json` and the catalog, mode `0600` in a directory `AppPaths::ensure` already restricts to
the owner. `runtime_dir` keeps only per-process, re-derivable state: sockets, rendered engine configs,
pid files. One rule for macOS, Linux, Windows and `NEKOTUI_HOME`.

**2. Migration is a read path in both directions, not a converter.**
A daemon started by a build from before the move still advertises itself in `runtime_dir`; `nekotui`
reads the current record first and that one second, and pairs each record with **the token from its
own location** — a value minted by one daemon cannot authenticate another. The first daemon started
after the move adopts the token it finds at the old location (removing the copy, because a credential
has one home) and removes the stale old record once it has written its own. An upgrade in either
order therefore does not lock a running daemon out.

**3. A missing token is a classified state, not an I/O failure.**
The client checks the record's process identity first. Dead process ⇒ the record is stale ⇒ there is
no daemon, and `--auto` is free to take the embedded path, exactly as before. Live process ⇒ an
actionable error that names the address, the pid, the missing file and the way out (restart the
daemon so it mints a new token). It never starts a second runtime owner.

**4. A deleted credential is not silently rewritten.**
The daemon keeps its token in memory and does not re-create the file behind the user's back. A
deleted credential is a state somebody has to see, and with the persistent location it no longer
arises by itself. The message is the recovery; a rewrite would make "the token is the daemon's"
unverifiable.

**5. Both control files are installed atomically, and over an existing file.**
Writing through a temporary file in the same directory, then clearing the destination and renaming,
is one helper (`install_file`) for both: a reader never sees a half-written token, and a restart on
Windows can replace the stale `daemon.json` a killed daemon left — `fs::rename` refuses to do that
there.

## Alternatives

- **`touch` the token from a launch wrapper** (the only shell-side fix): it covers only the entry
  points a script wraps (not a launchd/systemd/Task Scheduler daemon, not `nekotui` started another
  way), it does nothing about the record's own age, and it leaves a credential in a directory the OS
  is entitled to empty. Rejected as a fix; it hides the defect.
- **A heartbeat that keeps the token and record fresh while the daemon runs**: it makes the failure
  rarer while the process is scheduled, and not at all while it is suspended or after a sweep that
  wins the race. It also writes a secret on a timer for a reason unrelated to the secret. Rejected.
- **Keep the record in `runtime_dir` and move only the token**: the two would then be reaped
  independently, which is the class of disagreement this ADR removes.
- **Re-create a deleted token from memory**: rejected in decision 4.
- **Keep the macOS layout and rely on `$TMPDIR` being per-user**: it is per-user, and still swept.

## Consequences

- **Easier:** a daemon that has been up for weeks keeps being reachable; the TUI's auto path is
  again "attach if there is a daemon, otherwise embed", which is the product's model; a missing
  credential produces a sentence that says what to do.
- **Harder or more costly:** the data directory now holds a credential. It is `0600` inside a `0700`
  tree, it is not in the metadata-only diagnostic bundle and not in a database backup or export, and
  it is not copied by anything that walks the catalog. A stale record now outlives a `SIGKILL`ed
  daemon persistently, which is why every reader keeps the process-identity check.
- **Must be maintained or verified later:** the two locations are one compatibility window. Once no
  release before the move is expected to be running, `legacy_daemon_file()`/`legacy_token_file()`,
  their read paths and the daemon's adoption branch can be deleted; the tests that pin the adoption
  are the record of what they did.
- **Not changed:** the file formats, the API, the token's entropy or rotation (a rotation command is
  still not implemented), the single-runtime-owner rule, and the Windows layout's persistence.
