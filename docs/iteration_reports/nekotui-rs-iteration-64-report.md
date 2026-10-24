# Iteration 64 — a staged bundle carries the two files a person runs

**Status:** `SUCCESS` (the pair exists on both platforms, every packaging path stages it, and both
packaging checkers refuse a bundle without it; the Windows `.cmd` pair is written and reviewed but was
not executed — §5 says exactly what was and was not measured).
**Base:** `d543c48` (iteration 63's commit, pushed).
**Branch:** none — the changes are in the working tree, uncommitted.
**Working document:** `docs/working/nekotui-rs-iteration-64-working.md`
**Records:** `ADR-0168` (a staged bundle carries the two files a person runs).
**Artifact:** a real `dist/darwin-arm64/` was re-staged and both launchers were executed against it.

---

## 1. The assignment, and where it ended

| # | Task | State |
| --- | --- | --- |
| 1.1 | `start_nekotui` and `start_nekotui_sticky` scripts, in a repository service directory | **done** — `packaging/launch/`, four files |
| 1.2 | `.sh` for macOS/Linux, the best of `sh`/`ps1`/`cmd` for Windows | **done** — `.sh` and **`.cmd`**, with the reason recorded (§3.2) |
| 1.3 | `start_nekotui` = the essence of `run-package`, adapted and simplified | **done** — the three repository-only steps dropped, the two that matter kept |
| 1.4 | `start_nekotui_sticky` = the same with the `NEKOTUI_RESTORE` value from iteration 63 | **done** — and it **delegates to `start_nekotui`** rather than copying it (the maintainer's refinement) |
| 1.5 | Copied next to `nekotui` in `dist/<platform>/` by the packaging step | **done** — in `xtask package`, so every path and both release-workflow jobs carry it |
| 1.6 | The same where GitHub Actions assembles | **done** — `release.yml` calls `cargo run -p xtask -- package --target …`, and the assembly job verifies the archive |
| 1.7 | A bundle without them is refused rather than shipped | **done** — `archive-release.py` + `verify-release-bundle.py`, per platform |

---

## 2. What the scripts are, and what they deliberately are not

`scripts/run-package.sh` is the repository's launcher, and three of its five steps are facts a bundle
does not have: platform resolution, member validation, and **exporting the three engine paths**. The
last one would be actively wrong in a bundle — the resolver prefers `<exe dir>/bin/sing-box`,
`bin/xray` and `bin/usque` over the environment (`ADR-0018`), so an exported path could only disagree
with the directory the bundle was shipped in.

What survives into `start_nekotui` is what a bundle genuinely needs:

```sh
here="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
unset NEKOTUI_HOME
unset NEKOTUI_DAEMON_EXE
exec "$ui" "$@"
```

plus a check that `nekotui` is actually there (a directory error that names itself beats `exec: not
found`). `NEKOTUI_HOME` and `NEKOTUI_DAEMON_EXE` are the two variables a **development** shell leaves
behind; both would silently point the bundle at a build tree.

`start_nekotui_sticky` is the whole launcher plus one exported variable:

```sh
NEKOTUI_RESTORE=full
export NEKOTUI_RESTORE
exec sh "$here/start_nekotui.sh" "$@"
```

`sh <script>` rather than `<script>`: a bundle can arrive as a zip whose entries carry no execute bit,
and a launcher that refuses to run over a permission bit is not a launcher.

**Neither script restores anything.** The name `start_nekotui_sticky` promises a *policy*, and the policy is
the daemon's (`ADR-0166`): the run sets the value, `d` records it, and the daemon the login item
starts — or the one `b` starts immediately — brings the exits, the resolver and the tunnels back. The
header of both sticky files says so, because a name that promises more than the file does is how a
user concludes the feature is broken.

---

## 3. Decisions worth defending

### 3.1 One staging point

The copy is a step of `xtask package`, not of `scripts/package.sh`. Every packaging path in this
repository funnels through that function — `just package`, `package-macos`/`-linux`/`-windows`,
`just package-target`, and both jobs of `release.yml` (`cargo run -p xtask --locked -- package
--target …`) — so a per-path copy would be four places to forget, and the fifth path would be added
later by somebody who did not know they existed.

The files are copied verbatim. The mode is set again afterwards (`0o755`, Unix hosts, non-Windows
targets) even though `std::fs::copy` carries the source's permission bits: a checkout can lose the
executable bit (a zip of the repository, a Windows `core.fileMode`), and the failure would be a
launcher nobody can run — the one thing these files exist to prevent.

### 3.2 Windows gets `.cmd`

| Candidate | Verdict |
| --- | --- |
| `sh` | needs Git Bash or MSYS — a stock Windows host has neither |
| `.ps1` | needs an execution policy that a double-click does not grant; every `.ps1` here is invoked with `-ExecutionPolicy Bypass`, which is right for a build step and wrong for a file a user runs |
| **`.cmd`** | runs in `cmd.exe` as it is, from Explorer or a prompt, with no policy and no shell dependency |

The one wrinkle is real and documented in the file: `START` is a cmd builtin, so the script is invoked
as `start_nekotui.cmd` or `.\start_nekotui.cmd`. `start_nekotui_sticky.cmd` uses `call "%~dp0start_nekotui.cmd" %*` — the same
delegation the POSIX pair gets from `exec`.

### 3.3 The pair is required, per platform

`scripts/archive-release.py` gained `LAUNCH_MEMBERS` / `LAUNCH_MEMBERS_WINDOWS` and
`scripts/verify-release-bundle.py` a platform-shaped list, because `.sh` must not satisfy a Windows
bundle. `scripts/test-release-packaging.sh` stages stubs for them, so the fabricated bundles keep the
shape of a real staging directory and the smoke fails if the requirement and the staging ever disagree.

### 3.4 The installer is untouched

`install.sh`/`install.ps1` generate their own launchers in `bin/`, which point at
`versions/<version>/` and follow `current` across upgrades. A second launcher in that layout would be
a second set of rules for the same act, so the archive pair is documented as what a **staged or
unpacked** bundle is started with (`ADR-0168` decision 5).

---

## 4. What was measured

| Probe | Result |
| --- | --- |
| `sh -n` on both `.sh` scripts | clean |
| stub bundle: `start_nekotui.sh` with `NEKOTUI_HOME`, `NEKOTUI_DAEMON_EXE` and `NEKOTUI_SING_BOX` set | the two dev variables arrive **empty**; `NEKOTUI_RESTORE` unset; `--safe 'two words'` arrives intact |
| stub bundle: `start_nekotui_sticky.sh`, with `NEKOTUI_RESTORE=containers` inherited | the child sees **`full`** — the file means what it says |
| real bundle: `dist/darwin-arm64/start_nekotui.sh paths` with `NEKOTUI_HOME=target/dev-home` | resolves `~/Library/Application Support/NekoTUI`; the dev home was cleared |
| real bundle: `start_nekotui.sh --help`, `start_nekotui_sticky.sh --help` | both reach the binary and exit 0 |
| `verify_staging` on a unix fixture | complete bundle accepted; **missing `start_nekotui_sticky.sh` refused** |
| `verify_staging` on a windows fixture | complete `.cmd` pair accepted; **`.sh` in place of `.cmd` refused**, naming `start_nekotui_sticky.cmd` |
| `sh scripts/test-release-packaging.sh` | PASS — 5 archives, 7 metadata assets, installer end-to-end |
| `cargo run -p xtask --locked -- package` | `dist/darwin-arm64/` gains both scripts at `0755` |

The four probes on the checkers are the negative controls: a requirement that never fires is a
comment, and these four fire on exactly the mutation they are supposed to catch.

---

## 5. What was not measured, stated plainly

* **The Windows pair was not executed.** There is no Windows host in this session. What is verified is
  that the files are plain ASCII with no `goto`/labels (the two batch constructs that break on LF line
  endings), that they use `%~dp0` rather than a working-directory assumption, and that the packaging
  carries them. The honest acceptance step is §7.3.
* **The installer's `bin/` launchers are unchanged**, so an installed release still has no
  `start_nekotui_sticky`. That is a decision (`ADR-0168` 5), not an omission.
* **No reboot, no service install** was performed in this iteration; iteration 63's acceptance steps
  still stand.

---

## 6. Checks

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | clean |
| `cargo check --workspace --all-targets --locked` | clean |
| `cargo check --workspace --all-targets --all-features --locked` | clean |
| `cargo test --workspace --locked --no-fail-fast` | **1592 passed / 10 failed / 6 ignored** — identical to iteration 63, and the ten are the same sandbox refusals (`ps failed: Operation not permitted` ×6, `Can't assign requested address` ×4) |
| `python3 scripts/verify-static.py` | **238 passed / 0 failed / 1 warn** (+1 over iteration 63: the launch-pair invariant; the warn is the same hygiene notice) |
| clippy, by attribution | tree-wide findings unchanged at 449, **0** on a line this iteration added |
| `sh scripts/test-release-packaging.sh` | PASS |

### 6.1 Files

| File | Change |
| --- | --- |
| `packaging/launch/start_nekotui.sh`, `start_nekotui_sticky.sh` | **new** — the POSIX launcher and its policy wrapper |
| `packaging/launch/start_nekotui.cmd`, `start_nekotui_sticky.cmd` | **new** — the Windows pair, no PowerShell, no Git Bash |
| `tools/xtask/src/main.rs` | `package()` copies the platform's pair and sets its mode |
| `scripts/archive-release.py` | `LAUNCH_MEMBERS` / `LAUNCH_MEMBERS_WINDOWS`, required in `verify_staging` |
| `scripts/verify-release-bundle.py` | the pair required per platform in an archive |
| `scripts/test-release-packaging.sh` | stages stubs for the pair |
| `scripts/verify-static.py` | one invariant: the pair ships, `start_nekotui_sticky` delegates, `start_nekotui` never sets the policy |
| `docs/release.md` | the bundle layout, and a "Launching a staged bundle" section |
| `docs/adr/ADR-0168`, `CHANGELOG.md`, the working document | records |

---

## 7. Live acceptance, for the maintainer

1. `just package`, then `dist/<platform>/start_nekotui.sh` (or `start_nekotui.cmd`): the product starts, and
   `start_nekotui.sh paths` shows the platform's own application directories even if the shell exports
   `NEKOTUI_HOME`.
2. `dist/<platform>/start_nekotui_sticky.sh`, then `d`: the footer flash ends with `· connections will be
   restored after a restart`, and after a reboot the exits, the resolver and the tunnels come back.
3. **Windows:** `start_nekotui.cmd` from Explorer and from `cmd` in the bundle directory; then
   `start_nekotui_sticky.cmd` + `d` + a reboot. This is the one path with no execution behind it.
4. `unzip`/`tar -x` a release archive and run `./start_nekotui.sh` from the unpacked directory — the mode and
   the shebang are what that exercises.

---

## 8. What matters for the next iteration

1. **One staging point is the rule.** A new file that belongs in the bundle goes into `xtask package`,
   not into a shell wrapper — and into both checkers, or the archive silently ships a shorter bundle.
2. **A launcher exports no engine path.** The resolver's order (`<exe dir>/bin/*` first) is the
   contract; a launcher that disagrees with it is the bug.
3. **`start_nekotui_sticky` is a wrapper, not a copy.** The two files differ by one variable; the moment they
   diverge, one of them is wrong.
4. **A name that promises a policy must say where the policy is recorded.** `sticky` means "the
   daemon will restore", not "this process will".
5. Next free ADR number: **0169**.
