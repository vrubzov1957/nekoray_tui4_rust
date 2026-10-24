# Iteration 64 — working document

**Assignment.** Launch scripts for a staged bundle: `start_nekotui` and `start_nekotui_sticky` (`.sh` on macOS/Linux,
the best of `sh`/`ps1`/`cmd` on Windows), living in a repository service directory, copied into
`dist/<platform>/` beside `nekotui` by the packaging step — including where GitHub Actions assembles —
so a bundle can be started without reading anything. `start_nekotui` = the essence of `run-package` (adapted,
simplified); `start_nekotui_sticky` = the same with the `NEKOTUI_RESTORE` value that arms iteration 63's
restore (`ADR-0166`).

**The maintainer's refinement, mid-iteration:** if it does not duplicate anything, put the whole launch
in `start_nekotui` and have `start_nekotui_sticky` **call `start_nekotui`** with the variable set. That is what was built.

## 1. What existed, and why `run-package` is not the answer

`scripts/run-package.sh` is the repository's launcher: it resolves the platform through
`scripts/platform.sh`, validates the bundle's members, **exports** the three engine paths, clears
`NEKOTUI_HOME`/`NEKOTUI_DAEMON_EXE`, and `exec`s `dist/<platform>/nekotui`. Three of those are
repository facts a bundle does not have:

| Step | Needed by a bundle? |
| --- | --- |
| platform resolution (`scripts/platform.sh`) | no — the bundle *is* one platform |
| member validation | no — `archive-release.py` and `verify-release-bundle.py` already refuse an incomplete bundle |
| exporting `NEKOTUI_SING_BOX`/`_XRAY`/`_USQUE` | **no, and it would be wrong** — the resolver prefers `<exe dir>/bin/*` over the environment (`ADR-0018`) |
| clearing `NEKOTUI_HOME`/`NEKOTUI_DAEMON_EXE` | **yes** — a dev shell's leftovers point the bundle at a build tree |
| passing arguments through | yes |

So the scripts keep the last two and drop the first three.

## 2. Decisions

1. **`start_nekotui` is the only launcher.** Find `nekotui` beside `$0`, clear the two dev variables, `exec`
   with `"$@"`. No engine paths, no backend choice, no port.
2. **`start_nekotui_sticky` delegates** — `NEKOTUI_RESTORE=full`, `export`, `exec sh "$here/start_nekotui.sh" "$@"`.
   `sh <script>` rather than `<script>` so a zip-extracted bundle without execute bits still runs.
3. **Windows gets `.cmd`.** `sh` needs Git Bash/MSYS; `.ps1` needs an execution policy a double-click
   does not grant (every `.ps1` in this repo is invoked with `-ExecutionPolicy Bypass`, which is right
   for a build step and wrong for a user-facing file); `.cmd` runs as it is. `START` is a cmd builtin,
   so the file is `start_nekotui.cmd` / `.\start_nekotui.cmd`, and `start_nekotui_sticky.cmd` uses `call "%~dp0start_nekotui.cmd" %*`.
4. **The pair lives in `packaging/launch/`** — `packaging/` is where the assets that ship live.
5. **The copy is a step of `xtask package`**, not of `scripts/package.sh`: it is the one function every
   path goes through (`just package`, `package-macos`/`-linux`/`-windows`, `just package-target`, both
   release-workflow jobs), so a per-path copy would be four places to forget. Copied verbatim; the mode
   is set to `0o755` afterwards (Unix hosts, non-Windows targets) because `fs::copy` carries the
   source's bits and a checkout can lose them.
6. **Both checkers require the pair, per platform.** `.sh` must not satisfy a Windows bundle.
7. **The installer is untouched.** `install.sh`/`install.ps1` generate their own launchers in `bin/`
   that point at `versions/<v>/` and follow `current`; the archive pair is for a staged/unpacked bundle.

## 3. What was measured

| Probe | Result |
| --- | --- |
| `sh -n` on both `.sh` scripts | clean |
| stub bundle, `start_nekotui.sh` with `NEKOTUI_HOME`/`NEKOTUI_DAEMON_EXE`/`NEKOTUI_SING_BOX` set | the two dev variables arrive **empty**, `NEKOTUI_RESTORE` unset, args (`--safe 'two words'`) intact |
| stub bundle, `start_nekotui_sticky.sh` | `NEKOTUI_RESTORE=full` in the child, even when `containers` was inherited (the file means what it says) |
| real staged bundle: `dist/darwin-arm64/start_nekotui.sh paths` with `NEKOTUI_HOME=target/dev-home` | resolves `~/Library/Application Support/NekoTUI` — the dev home was cleared |
| real staged bundle: `start_nekotui.sh --help`, `start_nekotui_sticky.sh --help` | both reach the binary, exit 0 |
| `archive-release.py::verify_staging`, unix fixture | complete bundle accepted; **missing `start_nekotui_sticky.sh` refused** |
| `archive-release.py::verify_staging`, windows fixture | complete `.cmd` pair accepted; **`.sh` in place of `.cmd` refused** (names `start_nekotui_sticky.cmd`) |
| `sh scripts/test-release-packaging.sh` | PASS — 5 archives, 7 metadata assets, installer end-to-end |
| `cargo run -p xtask --locked -- package` | `dist/darwin-arm64/` gains `start_nekotui.sh` and `start_nekotui_sticky.sh`, both `0755` |

## 4. Check log

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | clean |
| `cargo check --workspace --all-targets --locked` | clean |
| `cargo check --workspace --all-targets --all-features --locked` | clean |
| `cargo test --workspace --locked --no-fail-fast` | see the report — the ten sandbox refusals are the same as iteration 63 |
| `python3 scripts/verify-static.py` | **238 passed / 0 failed / 1 warn** (iteration 63 had 237; the +1 is the new launch-pair invariant) |
| clippy, by attribution | see the report |
| `sh scripts/test-release-packaging.sh` | PASS |

## 5. Open

* The Windows `.cmd` pair was **written and reviewed, not executed** — no Windows host here. The
  PowerShell-free choice is what makes it plausible; the smoke exercises the archive, not the file.
* `install.sh` does not put the pair in `bin/` (it has its own launchers). If a user of an *installed*
  release ever asks for `start_nekotui_sticky`, the answer is the `d` key plus the policy, not a second
  launcher — see `ADR-0168` decision 5.
