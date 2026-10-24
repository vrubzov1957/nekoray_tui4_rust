# ADR-0168 — a staged bundle carries the two files a person runs

**Status:** Accepted (iteration 64).
**Date:** 2026-10-24
**Related:** `ADR-0018` (the engine resolver's order), `ADR-0025` (platform-addressed bundles),
`ADR-0026` (packaged runs use the platform's application directories), `ADR-0063` (the distribution
block has one base port), `ADR-0166` (a start restores what the daemon last saw), `ADR-0162` (the
windowless Windows daemon), `docs/release.md` §"Local release preflight".

---

## Context

**What a bundle is.** `just package` stages `dist/<platform>/` — `nekotui`, `nekotuid`,
`nekotui-helper`, the three engines in `bin/`, `README.md` and `THIRD_PARTY_NOTICES` — and the release
workflow archives exactly that directory. It is the unit a person downloads, unpacks and is then
alone with: the README explains the product, not how to start it from the directory they are standing
in.

**The two things they actually want.** Run it. And run it in the mode that keeps working after the
machine restarts — which since `ADR-0166` is a policy the daemon reads, not a flag on the binary.

**What existed.** `scripts/run-package.sh` is the *repository's* launcher: it computes the platform,
checks the bundle's members, exports the three engine paths and `exec`s the binary. That is the right
shape for a checkout and the wrong shape for a bundle: it needs the repository around it, it names
paths a user did not ask about, and it is not in the archive at all.

## Decision

**1. `start_nekotui` finds the binary beside itself and runs it — and does nothing else.**

```sh
here="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
unset NEKOTUI_HOME NEKOTUI_DAEMON_EXE
exec "$here/nekotui" "$@"
```

Two variables are cleared, and they are the two a **development** shell leaves behind:
`NEKOTUI_HOME` would point the bundle at `target/dev-home`, and `NEKOTUI_DAEMON_EXE` at a daemon from
a build tree. Neither is a preference; both are accidents of having run `just dev` in the same shell.

**No engine path is exported, and that is the point.** The product resolves `<exe dir>/bin/sing-box`,
`bin/xray` and `bin/usque` beside itself and prefers them over the environment — `NEKOTUI_SING_BOX`
and its siblings are only the fallback for a build with no bundle around it (`ADR-0018`) — so a
launcher that exported paths could only disagree with the directory it was shipped in. The
repository's `run-package` exports them because it *is* a dev path; a bundle is not.

The launcher also selects no backend and moves no port: a compatible running daemon wins, otherwise
the runtime is owned embedded, and both are the product's decision (`ADR-0063`). Arguments are passed
through untouched, so `start_nekotui.sh doctor`, `start_nekotui.sh paths` and `start_nekotui.sh --safe` all work.

**2. `start_nekotui_sticky` is `start_nekotui` plus one exported variable, and it delegates.**

```sh
NEKOTUI_RESTORE=full
export NEKOTUI_RESTORE
exec sh "$here/start_nekotui.sh" "$@"
```

The whole difference is `NEKOTUI_RESTORE` (`ADR-0166`). Everything else — finding the binary, clearing
the two dev variables, passing arguments — stays in `start_nekotui`, so the pair cannot drift apart: a fix to
the launcher is a fix to both. `exec sh "$here/start_nekotui.sh"` rather than `exec "$here/start_nekotui.sh"` because
a bundle can arrive as a zip whose entries carry no execute bit, and a launcher that refuses to run
over a permission bit is not a launcher.

**The name promises more than a launch can, so the file says so.** A packaged run owns its runtime
embedded and an embedded runtime dies with the process; the restore is the daemon's. `start_nekotui_sticky`
records nothing by itself — it starts a session in which pressing `d` records the policy, and the
daemon the login item starts (or the one `b` starts immediately) is what restores.

**3. The pair lives in `packaging/launch/` and `xtask package` copies it — one staging point.**

`packaging/` already holds the assets that ship (`zapret-pack`, `zapret-ctr`), and a launch script is
one of those: a file that ends up in the archive. The copy is a step of `xtask package` rather than of
`scripts/package.sh`, because that is the one function every path goes through — `just package`,
`package-macos`/`-linux`/`-windows`, `just package-target`, and both jobs of the release workflow —
so a per-path copy would be four places to forget. The files are copied **verbatim**; the only
platform difference is which pair, and both pairs are committed.

The mode is set again after the copy (`0o755`, Unix hosts, non-Windows targets). `std::fs::copy`
already carries the source's permission bits, but a checkout that lost the executable bit — a zip of
the repository, a Windows `core.fileMode` — would otherwise ship a launcher nobody can run.

**4. Windows gets `.cmd`, not `.ps1` and not `sh`.**

* `sh` needs Git Bash or MSYS, which a stock Windows host does not have.
* `.ps1` needs an execution policy that a double-click does not grant; every PowerShell script this
  repository owns is invoked as `powershell -NoProfile -ExecutionPolicy Bypass -File …`, which is fine
  for a build step and wrong for a file a user runs.
* `.cmd` runs in `cmd.exe` as it is, from Explorer or from a prompt, with no policy and no shell
  dependency. The one wrinkle is that `START` is a cmd builtin, so the file is invoked as `start_nekotui.cmd`
  (or `.\start_nekotui.cmd`) — the header says so.

`start_nekotui_sticky.cmd` uses `call "%~dp0start_nekotui.cmd" %*` for the same reason the POSIX pair uses `exec`:
one launcher, one place where the bundle is found.

**5. The two checkers require the pair, and the installer is untouched.**

`scripts/archive-release.py` and `scripts/verify-release-bundle.py` fail closed on a bundle missing
its launch pair — per platform, because `.sh` must not satisfy a Windows bundle. A bundle without them
is a directory of binaries that documents how to start it, which is the thing they exist to remove.

`install.sh`/`install.ps1` are deliberately unchanged: an installed release has its **own** launchers
in `bin/`, generated to point at `versions/<version>/` and follow `current` across upgrades. Adding the
bundle pair to that layout would be a second launcher with a second set of rules for the same act.

## Consequences

* A staged or unpacked bundle is started by one file, on all five platforms, without a shell that may
  not exist and without a variable that points at a build tree.
* `start_nekotui_sticky` is the answer to "how do I get it to come back after a reboot", and the honest answer
  it gives — press `d`, the daemon restores — is the same one the docs and the footer flash give.
* The bundle grows by two files (~1.5 KB each); the archive, the installer contract and the checksum
  metadata are unaffected.
* `scripts/test-release-packaging.sh` stages stubs for them, so the fabricated bundles stay the same
  shape as a real staging directory — the smoke fails if the requirement and the staging disagree.
* `just run-package` is unchanged: it is the repository's launcher, with the dev engine paths and the
  bundle-member checks, and it is not what a user has.
* A user who unpacks an archive and double-clicks `start_nekotui.cmd` on Windows, or runs `./start_nekotui.sh` on
  macOS/Linux, gets the product's own home, its own engines and its own backend choice — nothing the
  launcher decided.
