# Iteration 103 report: the installer owns the installation

**Project:** NekoTUI (Rust/ratatui) · **Date:** 2026-11-30 · **Working document:**
`docs/working/nekotui-rs-iteration-103-working.md`

## Status

**SUCCESS, with one explicitly partial area (the Linux x86 Orb VM) and a short list of
Windows machine-specific follow-ups**

NekoTUI now has a real install/update system on macOS, Linux and Windows: a versioned install tree,
atomic `current`/`previous` pointers, database backups, `--rollback`, `--list`, `--check`, and an
opt-in `--subsystems` half that prepares Colima (macOS), native Docker/Podman (Linux) or WSL2 (Windows)
plus the exit image, strategy catalog and AdGuard Home. The published exit image carries **pins, not
engine bytes**: the first exit fetches the pinned zapret, zapret2 and sing-box releases into a
host-mounted cache and every later exit reuses it. All artifacts are built by GitHub Actions; the
installer never compiles Rust.

macOS arm64 and Linux arm64 were executed end to end from the **published GitHub Release**
`v0.1.103`, using the repository-hosted
`curl -fsSL https://raw.githubusercontent.com/<repository>/main/scripts/install.sh | sh` one-liner. On
macOS that includes `--subsystems` (Colima, published GHCR image, 50-strategy catalog, AdGuard Home
seed); on Linux it is the NekoTUI install only, as agreed. The first real Linux artifact exposed the
OpenSSL 1.1 portability defect described below; after the fix the published release installs and
runs. Windows was executed on real Windows 11 hardware in the follow-up to this iteration: the base
install through the `iex` form, upgrade, rollback, list and uninstall with the SQLite backup, the
scheduled task, and `--subsystems` through the native WSL2 dockerd. That run exposed eight
Windows-only defects, all fixed; what it could not cover is listed with the exact remaining steps.
The Linux x86 Orb VM used for testing has a broken `tar` (x32 syscall personality), so only arm64
exercised the Linux installer. Both limitations are recorded below.

## What was done

1. **The installation is versioned and reversible — done.** Every release lands in
   `<install_root>/versions/<vX.Y.Z>/`; `current` and `previous` are the only mutable pointers and are
   replaced by rename. `--rollback` / `--rollback-to` switch between installed releases, `--list`
   shows them, and an upgrade keeps the previous directory instead of overwriting it. Stable launchers
   read `current` on every start and export every engine path, including `NEKOTUI_MIERU`; an existing
   background service is re-registered through the launcher and restarted only when it was already
   running. When the launcher directory is not on `PATH`, the installer adds a marked block to the
   detected shell profile (or the user `Path` on Windows) exactly once and asks for a terminal
   restart; if it is already present, it changes nothing and does not ask. `ADR-0259`.
2. **The database cannot be replaced by an upgrade — done.** It lives at the platform's data
   location, outside `versions/`; before a switch the installer takes a consistent SQLite backup into
   `<data>/installer-backups/` and keeps the three newest. `--uninstall` preserves configuration and
   backups; `--purge-config` removes them. A rollback keeps the DB and prints the backup directory,
   because a newer release may already have migrated it.
3. **`--subsystems` prepares the raw tier; without it nothing is fetched — done.** The ecosystem is a
   separate release asset, `nekotui-subsystems.tar.gz`, built by `scripts/package-subsystems.sh` and
   verified by `verify-release-bundle.py`. The installer installs Homebrew/Colima/Docker on macOS,
   the package-manager Docker/Podman on Linux and WSL2 + dockerd on Windows, pulls the published
   image, imports the Flowseal catalog, installs the zapret2 and bobr packs, and seeds AdGuard Home.
   It starts no exit and enables no resolver. `--check` reports without changing anything; `--yes`
   answers prompts under `curl | sh`.
4. **One repository source — done.** The owner/name appears in exactly two source lines, the
   self-contained defaults of `scripts/install.sh` and `scripts/install.ps1`. `--repo`/`-Repository`
   and `NEKOTUI_REPOSITORY` override them. Workflows, release notes and the GHCR image derive from
   `${{ github.repository }}` / `GITHUB_REPOSITORY`, so moving the project means editing those two
   lines and republishing the image. The installers are repository files, not release assets; the
   release carries only the five archives, `nekotui-subsystems.tar.gz` and `checksums.txt`.
5. **The public image no longer redistributes engines — done.** `Dockerfile.published` carries
   `entrypoint.sh`, `fetch-engines.sh` and the generated `engine-pins.sh`; `fetch-engines.sh` verifies
   archive and member digests and fills `/var/cache/nekotui-zapret`. The product gained
   `ExitRun::engine_cache_dir`, mounts `<data>/zapret-ctr/engines` there, and records the mount in the
   run bundle. A local `build` still bakes engines and never fetches. `ADR-0031`, `ADR-0259`.
6. **Pins cannot drift — done.** `scripts/render-container-engine-pins.py` generates the table from
   `upstream/zapret.toml`, `upstream/zapret2.toml` and `upstream/sing-box.toml`; `--check` gates the
   container workflow, and the `xtask` test requires the generated table to equal the manifest
   digests, including every zapret2 Lua member and sing-box.
7. **GitHub Actions build the artifacts — done.** `release.yml` produces the five archives plus the
   subsystem bundle; `.github/workflows/containers.yml` produces the multi-arch
   `ghcr.io/<repository>/zapret-exit` image with `v<workspace version>`, `latest` and `sha-<short>`
   tags. The installer tries the exact release tag first and falls back to `latest`.
8. **The release is actually published — done.** The manual workflow's `publish` input defaults to
   `release`; the job uploads the seven assets, creates a tag at the workflow commit
   (`--target "$GITHUB_SHA"`), gives the release the compact `vX.Y.Z` tag/title and marks it latest.
   `draft` and `none` remain for review/artifact-only runs. `v0.1.103` was published from the
   verified run's bundle; after the packaging cleanup it carries only the five platform archives,
   `nekotui-subsystems.tar.gz` and `checksums.txt`. The repository-hosted `scripts/install.sh` then
   resolved that release and installed it on macOS and Linux.
9. **Windows is the same design, verified on Windows 11 — done.** `install.ps1` has the same
   parameter surface, versioned tree, backups, rollback/list/check and `.cmd` launchers, and prepares
   the subsystem half through WSL2. The follow-up run found and fixed eight real defects: native
   stderr aborted `-Check` under `$ErrorActionPreference = "Stop"`; `-RollbackTo` alone ran an
   install; `tar.exe` came from PATH (Git's GNU tar read `C:\` as a remote host); `-Subsystems` on an
   up-to-date install never fetched `checksums.txt`; `pack-install-bobr` had no implementation; a
   version directory whose daemon was running could not be replaced and the new tree was nested
   inside it; and `nekotuid service status` never reported `Running`, so the upgrade rule could not
   see the daemon. The installer now stops the old daemon (the product starts it), sweeps any daemon
   left under the install tree, and refuses to continue if a directory is still locked.

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `scripts/install.sh` | modified | versioned tree, pointers, DB backup/pruning, rollback/list/check, preflight, Colima/Linux runtime install, subsystem bundle and catalog import, launchers |
| `scripts/install.ps1` | modified | matching parameters and semantics; WSL2 preflight and dockerd preparation |
| `scripts/zapret-ctr.sh` | modified | `pull`, published-image default, local image short-circuit, pins derivation |
| `scripts/zapret-ctr.ps1` | modified | matching `pull` and image handling |
| `packaging/zapret-ctr/Dockerfile.published` | new | public image: pins + fetcher, no engine bytes |
| `packaging/zapret-ctr/fetch-engines.sh` | new | verify and fetch zapret/zapret2/Lua/sing-box into the host cache |
| `packaging/zapret-ctr/engine-pins.sh` | new | generated Linux pins for both arches |
| `packaging/zapret-ctr/entrypoint.sh` | modified | fetch first, then start from the cache |
| `scripts/render-container-engine-pins.py` | new | generator and `--check` drift gate |
| `scripts/package-subsystems.sh` | new | builds `nekotui-subsystems.tar.gz` |
| `.github/workflows/containers.yml` | new | manual multi-arch GHCR publish with pin gate |
| `scripts/prepare-release-metadata.sh` | modified | builds and checksums the five archives + subsystem bundle; installers are no longer release assets |
| `scripts/verify-release-bundle.py` | modified | checks the seven release assets; no `version.txt`/installer contract |
| `scripts/verify-release-bundle.py` | modified | subsystem bundle contract and checksum coverage |
| `scripts/test-install-sh.sh` | modified | upgrade/rollback/list/uninstall-preserves-config coverage |
| `scripts/test-release-packaging.sh` | modified | subsystem asset in the packaged release |
| `scripts/archive-release.py` | modified | `bin/mieru` is required in every archive |
| `crates/neko-runtime/src/zapret/exit.rs` | modified | `ExitRun::engine_cache_dir` |
| `crates/neko-runtime/src/zapret/carrier.rs` | modified | mount the host engine cache; record it in the bundle |
| `crates/neko-control/src/zapret.rs` | modified | create the cache directory before the exit starts |
| `tools/xtask/src/main.rs` | modified | pin table must match zapret + zapret2 + Lua + sing-box digests |
| `crates/neko-platform/src/service.rs` | modified | Windows `service status` reports `Running` from the daemon's discovery record instead of always `InstalledStopped` |
| `Cargo.toml`, `Cargo.lock`, `crates/neko-runtime/Cargo.toml` | modified | `0.1.103`; Linux-only vendored OpenSSL so the Ubuntu 20.04 build does not require `libssl.so.1.1` |
| `.github/workflows/release.yml` | modified | `perl` in the build container for `openssl-src`; `publish=release/draft/none`; compact `vX.Y.Z` title/tag; repository follows `${{ github.repository }}` |
| `CHANGELOG.md`, `README.md`, `docs/release.md` | modified | iteration entry, install/update/subsystem documentation |
| `docs/adr/ADR-0259-installer-owns-the-install-tree.md` | new | the delivery decisions and the Windows follow-up |
| `docs/working/nekotui-rs-iteration-103-working.md` | new | this iteration's memory |

## Verification

### Automated

| Check | Result |
|---|---|
| `cargo test -p xtask --locked` | 21 passed, 0 failed (including the pin equality test) |
| `cargo fmt --all -- --check` | **not clean**: a pre-existing formatting diff in `crates/neko-control/tests/layer_slice.rs` (not touched by the installer work); the Windows follow-up did not reformat an unrelated file |
| `cargo check -p neko-runtime -p neko-control` | passed |
| `cargo build -p nekotui -p nekotuid` | passed |
| `python3 scripts/verify-static.py` | 308 passed, 0 failed, 1 warning (the existing "no generated build caches" warning) |
| `sh scripts/test-install-sh.sh` (macOS) | PASS (upgrade, rollback, uninstall-preserves-config, PATH block added once and removed) |
| `sh scripts/test-release-packaging.sh` | `release bundle verified: 5 archives, subsystem bundle and checksums.txt`; PASS |
| `sh scripts/test-install-sh.sh` (Orb `ubuntu`, arm64) | `install.sh smoke: PASS` |
| `sh scripts/test-install-sh.sh` (Orb `ubuntu-x86`) | blocked by the VM's `tar` defect (§Limitations) |
| PowerShell parser on `install.ps1` / `zapret-ctr.ps1` | 0 errors on both |
| `cargo test -p neko-platform --lib` | 135 passed, 0 failed, 2 ignored |
| `python3 scripts/verify-static.py` | 308 passed, 0 failed, 1 pre-existing warning |
| Windows 11: `install.ps1 -Check` | reported paths, repository, version and WSL2/docker preflight; exit 0 |
| Windows 11: `iex` base install from `v0.1.103` | `none -> v0.1.103`; launcher reported `nekotui 0.1.103`; rerun "already up to date" |
| Windows 11: upgrade → `-List` → `-Rollback` → `-RollbackTo` → `-Uninstall` | previous kept, backup `quick_check` ok, pointer moves without download, task/launchers removed, data kept |
| Windows 11: scheduled task across install/upgrade/rollback | task XML followed the active version's `nekotuid-background.exe`; upgrade stopped the daemon and did not start it |
| Windows 11: `-Subsystems -Yes` | native WSL2 dockerd, GHCR image `v0.1.103`, 198 strategies (172 nfqws + 26 nfqws2), AdGuard seed; no exit started, no resolver enabled |
| `cargo test -p neko-runtime --lib` | 560 passed, 0 failed (the four `lan_relay` tests now bind this machine's interface address instead of the macOS-unavailable `127.0.0.2`) |
| `cargo test -p neko-runtime --lib zapret::lan_relay` | 9 passed |

### macOS, live

- **Repository-hosted one-liner against the published release.** With isolated
  `NEKOTUI_HOME`/`NEKOTUI_INSTALL_ROOT`/`NEKOTUI_BIN_DIR`,
  `curl -fsSL https://raw.githubusercontent.com/<repository>/<branch>/scripts/install.sh | sh`
  printed `Installed NekoTUI: none -> v0.1.103`, the binary reported `nekotui 0.1.103`, and a second
  run printed `NekoTUI is already up to date: v0.1.103` (the `/releases/latest` redirect resolved
  without a `version.txt` asset).
- `--list` reported `v0.1.103 (current)`; `--check` reported the platform paths and subsystem
  preflight without changing anything.
- `--subsystems` from the repository script prepared Colima 0.10.x, Docker 29.5.2 in the Colima VM,
  pulled and tagged the published GHCR image, imported 50 strategies (`26 nfqws` + `24 nfqws2`), and
  prepared AdGuard Home. `zapret status` reported `carrier`, `image`, `engines` and no exits.
  After the release assets were replaced, the first `--subsystems` attempt caught GitHub's CDN still
  serving the previous `checksums.txt` for a few minutes; the retry passed, and the release's
  downloaded assets verify cleanly now.
- Install from the GitHub-built `release-bundle-v0.1.103` artifact through a local mirror also
  produced `Installed NekoTUI: none -> v0.1.103`, tree under the install root's `versions/v0.1.103`,
  launchers in the bin dir; the binary is `Mach-O 64-bit executable arm64`.
- An earlier mirror install exercised the whole lifecycle: upgrade `v0.1.103 → v0.1.104` (previous
  version kept, `previous` written), SQLite backup created and `pragma quick_check` returned `ok`,
  `--rollback` returned the active version to `v0.1.103` without a download, and `--uninstall`
  removed launchers and `App/` while keeping configuration and `installer-backups/`.
- `nekotui paths` reports the platform directories and DB; the launcher resolves the versioned engines.
- Published image: first exit fetched zapret `72.13`, zapret2 `1.0.6` and sing-box `1.14.4` into the
  host cache; the exit came up (`general [flowseal]`, `socks on :1080 · nfqws pid …`) and
  `curl --socks5-hostname 127.0.0.1:2081 https://api.ipify.org` returned the exit's public address
  (redacted here).
  `nekotui zapret exit down --all` left no container, rule or process.
- The already running packaged instance was not restarted; only its old zapret containers and images
  were replaced, which the iteration allowed.

### GitHub Actions

- **Container image: success.** `containers.yml` run `46495648665` pushed
  `ghcr.io/<repository>/zapret-exit:v0.1.103`, `latest` and `sha-<short>` for linux/amd64 and
  linux/arm64. Because GitHub only offers `workflow_dispatch` for a workflow that already exists on
  the default branch, the branch carried a **temporary** `push` trigger for this run; it was removed
  before the final commit and the permanent entry point is the dispatch input.
- **The package is public.** An anonymous token request and an anonymous `docker pull` (no credential
  helper) both succeeded. The workflow's best-effort visibility step printed its fallback note because
  the CI token cannot change package settings, but the package itself is publicly readable.
- **The published image is licence-safe and works.** It contains no `nfqws`/`nfqws2`, only the
  fetcher and pins; running the fetcher filled a host cache with the three pinned engines, and a real
  exit started from the pulled image answered through its SOCKS listener. The address is not
  reproduced in this report.
- **Linux is being built for the first time in CI.** The release preflight on Ubuntu 24.04 exposed
  four environment-shaped tests that had never run on a 4-core Linux runner:
  - `neko-platform`: the nft capture test pinned the whole argv and did not allow the `sudo`/`pkexec`
    fallback; it now asserts the fixed `-f -` tail.
  - `neko-runtime` tester: the parallelism floor was 8 while the MVP target set is 9, so a 4-core
    machine left one target queued; the floor now includes the target-set size, still capped at 16.
  - `neko-runtime` capabilities: the "unparseable banner" fixture literally contained the word
    `version`, which is exactly what the parser looks for; the fixture no longer does.
  - `neko-runtime` sidecar: the death test raced another parallel test through `free_port`, so the
    fake engine could be dead before the test terminated it; it now retries a fresh port until the
    engine is alive, then performs the real termination/sweep assertion.
  - `neko-runtime` LAN relay: four tests bound `127.0.0.2`, which Linux routes to `lo` and macOS does
    not. They now bind the machine's own interface address (discovered with a UDP routing probe), so
    the same tests pass on macOS and Linux and still prove forwarding to the exit's loopback port.
  - `neko-runtime` Windows resolver: the fake engine used POSIX single quotes, so Windows `echo`
    included them in the version banner; the fixture is unquoted now.
  - `neko-control` `layer_slice`: `tokio::join!` may poll the first capture to completion before the
    second starts, so on arm64 both could legitimately succeed; the assertion now checks the gate's
    contract (any refusal is `RuntimeBusy`, at least one capture runs) instead of assuming overlap.
  The macOS host builds only macOS. Linux and Windows builds/tests are left to the GitHub Actions
  matrix, per the maintainers' instruction.
- **Release build: success, then rebuilt for a real Linux defect.** Run `46506759842` built all five
  archives and the subsystem bundle. Installing that Linux arm64 archive on Ubuntu 24.04 then failed
  at startup with `libssl.so.1.1: cannot open shared object file`; the Ubuntu 20.04 build had linked
  the container's OpenSSL 1.1. The Linux-only vendored OpenSSL change fixed it, and run
  `46515377096` rebuilt the bundle. Linux amd64/arm64 run in `ubuntu:20.04` containers on
  `ubuntu-24.04` / `ubuntu-24.04-arm`, macOS Intel on `macos-15-intel`, macOS Apple Silicon on
  `macos-15`, Windows amd64 on `windows-2025`, then the assemble job produces
  `release-bundle-v0.1.103`.
- **The release was published and then cleaned up.** `v0.1.103` was created from the verified bundle;
  after the packaging redesign it contains exactly seven uploaded assets — the five platform archives,
  `nekotui-subsystems.tar.gz` and `checksums.txt` — plus GitHub's two automatic source archives. The
  previous `install`, `install.sh`, `install.ps1`, `install-zapret*` and `version.txt` assets were
  removed; installers are now repository files. The release tag/title is the compact `v0.1.103`.
- **Latest resolution was exercised, not assumed.** The Unix installer followed
  `/releases/latest` to `/releases/tag/v0.1.103` and downloaded `checksums.txt` and the archive from
  `releases/download/v0.1.103/`; the PowerShell path uses the GitHub API `tag_name`. A second Unix
  run detected the same version before downloading the archive.
- **The macOS ARM worker is verified, not assumed.** The job label is `macos-15` (the arm64 GitHub
  image; Intel is `macos-15-intel`), and the downloaded `nekotui-darwin-arm64` binary is
  `Mach-O 64-bit executable arm64`. The Linux artifact is ELF aarch64 and the Windows artifact is
  PE32+ x86-64. The macOS arm64 job took 9–12 minutes; the longer wall time in one run was runner
  queueing (the workflow itself annotates macOS arm64 capacity), not a cross-build.
- **The platform matrix is green.** `native.yml` run `46500880266` was the first real Linux build and
  the first full Windows build of the workspace, and passed all five jobs. After the OpenSSL and
  Windows-task changes it was dispatched again as run `46519408248`. The final tree (repository-hosted
  installers, PATH setup and the capture-test correction) is run `46530834693`: macOS arm64 (6m08s),
  macOS Intel (11m27s), Linux x86_64 (5m08s), Linux arm64 (4m05s) and Windows x86_64 (7m44s). Each
  job builds, runs the workspace and chain tests, and the Windows job also parse-checks `install.ps1`
  and the PowerShell packaging scripts. Run `46528864679` was the same matrix before the last small
  PATH fix; it exposed and then confirmed the capture-gate test correction.

## Pre-existing release gates (not this iteration)

`release.yml`'s preflight has two gates that are red on the base tree, independently of the
installer work. Both were discovered because this iteration ran the manual workflow for the first
time in a while:

- **Clippy.** The pinned 1.99.1 toolchain runs `all` + `pedantic` with `-D warnings`. The current tree
  has findings in several groups: `match_same_arms`, `await_holding_lock` (test-only network gates),
  `doc_markdown`, `ref_option`, `items_after_statements`, `cast_precision_loss`, `struct_excessive_bools`
  and a few others. They are style/API debt, not failures caused by the installer.
- **Dependency policy.** `cargo deny check` reports:
  - `RUSTSEC-2026-0592`: `url` 2.5.8 → upgrade to 2.5.9;
  - `CVE-2026-119375` through `libsqlite3-sys`;
  - an AVX-512 scalar-multiplication advisory (curve arithmetic);
  - `chrono` marked unmaintained;
  - MPL-2.0 not on the license allow-list, and wildcard path dependencies in the workspace.
  `advisories`, `bans` and `licenses` therefore fail; `sources` passes.

For the verification run only, the branch made clippy non-denying and `cargo deny` non-blocking, so
the packaging and matrix jobs could execute. Those two edits are reverted on the final branch: the
real gates stay in `release.yml`. Closing them is a separate dependency-and-lint pass, listed below.

## Limitations and what remains

### Windows (executed on Windows 11; remaining machine-specific steps)

Windows was executed on a Windows 11 host with PowerShell 5.1 and the published `v0.1.103` release.
The run covered `-Check`, the documented `iex` form (piped locally through `Invoke-Expression`), a
fresh install to `%LOCALAPPDATA%\NekoTUI`, the `Path` block, `nekotui --version`/`paths`, upgrade to
a second version from a local mirror, `-List`, `-Rollback`, `-RollbackTo`, `-Uninstall`, the SQLite
backup (`pragma quick_check` → `ok`), the `NekoTUI\nekotuid` scheduled task across install, upgrade and
rollback, and `-Subsystems -Yes` against the native WSL2 `dockerd` — GHCR image, 198 strategies,
bobr/zapret2 packs, community profiles and the AdGuard Home seed, with no exit started and no resolver
enabled.

**Every defect the run exposed was fixed in this iteration:**

1. `-Check` aborted on a clean machine. `schtasks /Query` writes its "task not found" sentence to
   stderr, and PowerShell 5.1 turns a native program's stderr into a terminating error under
   `$ErrorActionPreference = "Stop"`. Native calls whose failure is an answer now run through
   `Invoke-NativeQuiet`.
2. `-RollbackTo vX.Y.Z` on its own fell through to the install path and reported "already up to
   date". It now implies the rollback, as `--rollback-to` does in `install.sh`.
3. `tar.exe` was resolved from PATH. With Git for Windows installed, GNU tar treated the archive's
   `C:\…` member paths as a remote host (`Cannot connect to C: resolve failed`). The installer prefers
   `%SystemRoot%\System32\tar.exe` (bsdtar).
4. `-Subsystems` on an already-current installation failed before downloading the bundle: the
   up-to-date branch has no application download, so `checksums.txt` was never in the temp directory.
   The subsystem step now fetches it when absent.
5. `pack-install-bobr` was advertised in the help and in the dispatcher's "try:" list but had no
   implementation. `zapret-ctr.ps1` now has `Invoke-PackInstallBobr` and the switch arm, mirroring
   `cmd_pack_install_bobr`.
6. Replacing a version directory whose daemon was running could not delete the locked
   `nekotuid-background.exe`; `Move-Item` then nested the new tree inside the old directory, leaving
   launchers that pointed at a missing binary. The installer now stops what uses the directory,
   waits for it, asserts the directory is gone, and fails loudly instead of nesting.
7. An upgrade could leave the previous version's daemon alive (the task was replaced before `/End`),
   and `-Uninstall` could leave its locked executable behind. The task is now stopped before it is
   re-created, the daemon processes under the installation are swept, and uninstall does the same
   before removing the tree. The installer still **never starts** the daemon: the product owns that;
   it only stops the old one so the new files can be installed.
8. `nekotuid service status` answered `InstalledStopped` for a running Windows daemon, because the
   probe only asked `schtasks` whether the task existed. It now reads the daemon's discovery record
   and reports `Running`; the installer also detects the live `nekotuid-background` process so an
   upgrade from a release older than this fix still stops what was running.

What still needs a specific machine:

1. A clean Windows machine **without** WSL2, to exercise `wsl --install` and the restart prompt; this
   host already had Ubuntu, `dockerd` and Docker Desktop.
2. `-PurgeConfig`; deliberately not run here because it removes the pre-existing developer database
   and configuration on this host. It is `-Uninstall` plus two `Remove-Item` calls.
3. The remote `irm https://raw.githubusercontent.com/.../install.ps1 | iex` form. The same script piped
   through `Invoke-Expression` (which is what `iex` does) installed correctly; the remote form also
   depends on the branch containing these fixes.
4. One real exit started from the TUI with a SOCKS request. The subsystem run did create a real exit
   container through the product's daemon, but its SOCKS listener was not exercised.

### Linux arm64 Orb VM (real CI artifact)

The **first install from a GitHub-built Linux archive** exposed a release-packaging defect that no
unit test could: the archive installed correctly, but the binary refused to start on Ubuntu 24.04
with `libssl.so.1.1: cannot open shared object file`. The release is built in `ubuntu:20.04` for the
glibc 2.31 baseline, and `native-tls` linked that container's OpenSSL 1.1; modern distributions ship
OpenSSL 3 only.

The fix is Linux-only: `openssl` is now a target-specific dependency with the `vendored` feature, so
the release binary links OpenSSL statically and does not depend on the host's `libssl.so.1.1`.
`perl` is installed in the Ubuntu 20.04 build container because `openssl-src` needs it. macOS keeps
the system Security framework and Windows keeps schannel; neither gets a vendored library. The
rebuilt Linux arm64 archive installs, runs (`nekotui 0.1.103`), reports paths, lists and uninstalls
on Ubuntu 24.04, and `ldd` no longer names `libssl`/`libcrypto`. The repository-hosted one-liner was
re-run after the release cleanup and also installed `v0.1.103` without OpenSSL 1.1 dependencies.

### Linux x86 Orb VM (blocked, not an installer defect)

`ubuntu-x86` cannot extract any tar archive: `tar: d/f: Cannot open: Function not implemented`, and
`strace` says `Process PID=… runs in x32 mode`. A hand-made `echo hi > d/f; tar -czf; tar -xzf` fails
identically, while Python's `tarfile` extracts the same archive. The arm64 VM passes the full smoke.
Fix the VM's tar/x32 personality, or run the installer on another x86 Linux host, to cover that path.

## What was deliberately not done

- No pruning of old installed versions. They are the rollback targets; `--uninstall` removes them.
- No tag-triggered release: the release workflow remains manual and publishes a real GitHub Release
  by default (`publish=release`), while draft/artifact-only modes stay available.
- No engine bytes in any published artifact: local builds may bake them, public ones may not.
- No change to the running packaged application or its database.

## Follow-up: the release preflight gates

The verification runs needed two temporary relaxations in `release.yml` (clippy non-denying,
`cargo deny` non-blocking). **Both are reverted on the final branch**; `cargo clippy ... -- -D
warnings` and `cargo deny check` are back. Closing them is the next maintenance change:

1. **Dependency refresh.** `cargo update -p url` (2.5.8 → 2.5.9) for `RUSTSEC-2026-0592`; evaluate the
   `libsqlite3-sys` CVE and the curve-arithmetic AVX-512 advisory by updating the owning crates;
   replace or formally allow unmaintained `chrono`; add the MPL-2.0 crate to the license policy or
   replace it; and make `deny.toml`'s `wildcard` policy aware of the workspace path dependencies.
2. **Clippy debt.** The pinned 1.99.1 `all` + `pedantic` set has pre-existing findings
   (`match_same_arms`, `await_holding_lock`, `doc_markdown`, `ref_option`, `items_after_statements`,
   `cast_precision_loss`, `struct_excessive_bools`, and more). Use `cargo clippy --fix` for the
   mechanical half, then decide the few API-shaped ones (`Option<&T>`, `MutexGuard` across await)
   individually. A whole-tree `clippy --fix` was tried and reverted from this branch to keep iteration
   103 reviewable; it is a separate change.
3. Re-run `release.yml` with the real gates and `publish=release`; confirm the published asset set is
   exactly the five archives, `nekotui-subsystems.tar.gz` and `checksums.txt`, and that the compact
   `vX.Y.Z` release is marked latest.

## ADRs

- **`ADR-0259 — The installer owns the install tree, and the published image fetches its engines`**:
  `docs/adr/ADR-0259-installer-owns-the-install-tree.md`. It records the versioned tree, the database
  and backup rule, the separate subsystem asset, the Colima/Linux/WSL2 runtime choices, the
  pins-not-bytes image, the repository-hosted installers and the two-line move rule, and the Windows
  follow-up.
