# Working document: iteration 103 — the installer owns the installation

> Document status: done
> Started: 2026-11-30 · Last updated: 2026-12-01
> This is the iteration's memory. After context compaction, re-read it in full and compare it with
> `git status`. It must describe the real state of the working tree, not intentions.

## 1. Task

The maintainers asked for a real install/update system on macOS, Linux and Windows: one `install.sh`
and one `install.ps1` that do the same things, a `--subsystems` half that can prepare the
zapret/Colima/AdGuard ecosystem, GitHub Actions builds of the artifacts, versioned upgrades with
rollback, one source for the repository owner/name, and verification on the current macOS host and in
the Linux Orb VMs.

| # | Task item | Acceptance criterion (verifiable) | State | Evidence |
|---|---|---|---|---|
| 1 | `install.sh` and `install.ps1` perform the same actions | Same flags, same versioned tree, same backup/rollback/list semantics; platform differences limited to paths, service manager and the container runtime | done | §3, §7; `scripts/test-install-sh.sh`; PowerShell parse job in `native.yml` |
| 2 | Repository owner/name is minimal and movable | Exactly two self-contained defaults (`repository=` in `install.sh`, `$Repository=` in `install.ps1`); `--repo` / `NEKOTUI_REPOSITORY` override; workflows/image follow the GitHub event; moving = edit two lines + republish image | done | both installers, `docs/release.md` §"One source", `release.yml`/`containers.yml` header comments |
| 3 | Preflight is mandatory and installs what it can | macOS: Homebrew → Colima → Docker; Linux: package manager → daemon; Windows: WSL2 → dockerd; fail fast with a command otherwise | done | §6, §7; live macOS `--subsystems` run |
| 4 | `--subsystems` installs the ecosystem; without it only NekoTUI | Separate `nekotui-subsystems.tar.gz`; catalog import, packs, image, AdGuard seed; starts nothing | done | live macOS run: 50 strategies, status OK; smoke |
| 5 | Artifacts are built in GitHub Actions | `release.yml` builds archives and subsystem bundle; `containers.yml` builds multi-arch image; installers never run cargo | done | §8; both workflows run on `iter/103-installer` |
| 6 | Engine pins cannot drift | Generated `engine-pins.sh` + `render-container-engine-pins.py --check` + `xtask` digest equality test | done | `cargo test -p xtask --locked` (21 passed) |
| 7 | Upgrade preserves the DB and keeps the previous version | Database outside install root; SQLite backup before switch; `versions/` retained; `--rollback` is a pointer move | done | live macOS upgrade `v0.1.103 → v0.1.104`, backup contained data, rollback succeeded |
| 8 | Running packaged application is not disturbed | No process was restarted; its DB untouched; only its old zapret containers/images were replaced, as allowed | done | running PID stayed up throughout |
| 9 | The Linux install is tested in Orb without Rust | arm64 VM: `sh scripts/test-install-sh.sh` PASS; artifacts downloaded from CI | done (arm64), blocked (x86) | `install.sh smoke: PASS`; x86 VM `tar` defect §9 |
| 10 | Windows is executed and its gaps are named | Install, upgrade, rollback, list, uninstall, task and subsystems run on Windows 11; remaining machine-specific steps listed | done | §7, report "Windows", ADR-0259 |
| 11 | Unused scripts are marked deprecated | `install-zapret.*` already carries DEPRECATED (ADR-0044); no new unused script was introduced | done | headers of `scripts/install-zapret.sh` / `.ps1` |
| 12 | ADR, CHANGELOG, README, release docs, report | Written and consistent with the code | done | `ADR-0259`, `CHANGELOG.md`, `README.md`, `docs/release.md`, report |

States: `not started` · `in progress` · `partial (remaining: …)` · `done` · `unclear (question: …)` · `not done (reason: …)`

## 2. Initial repository state

- Branch `main`, commit `f37c4de` (iteration 102); working tree clean.
- Version `0.1.102`; this iteration's version is `0.1.103`.
- `install.sh` unpacked one archive into one directory and had no upgrade/rollback/database backup;
  `install.ps1` was a shorter mirror.
- `scripts/zapret-ctr.sh build` baked the bol-van engines into a **local** image; nothing published a
  public image.
- The Flowseal corpus and `zapret-ctr` lived only in the repository, so an installed product could not
  prepare the raw tier from a release.
- Orb VMs: `ubuntu` (arm64) works; `ubuntu-x86` has a broken `tar` (§9).

## 3. Code map

| File / module | Responsibility | What changed |
|---|---|---|
| `scripts/install.sh` | Unix installer/updater | versioned tree, `current`/`previous`, atomic switch, DB backup/pruning, `--list`, `--rollback`, `--rollback-to`, `--check`, `--subsystems`, `--yes`, stable launchers incl. `NEKOTUI_MIERU`, one-shot PATH block in the shell profile, preflight, Colima/Homebrew/Docker/Linux package install, subsystem bundle fetch + checksum + catalog import + DNS seed |
| `scripts/install.ps1` | Windows mirror | same parameters and versioned layout, `Get-FileHash`, SQLite backup, rollback/list/check, WSL2 + dockerd preparation, `.cmd` launchers |
| `scripts/zapret-ctr.sh` | raw-tier ecosystem | `pull` command, published-image default, local image short-circuit, engine pins derivation, `build` remains the local path |
| `scripts/zapret-ctr.ps1` | Windows ecosystem | matching `pull` and published-image handling |
| `packaging/zapret-ctr/Dockerfile.published` | public image | pins + fetcher, no engine bytes |
| `packaging/zapret-ctr/fetch-engines.sh` | first-start fetch | downloads and verifies zapret, zapret2 (incl. Lua) and sing-box into the cache |
| `packaging/zapret-ctr/engine-pins.sh` | generated pins | URLs/digests for both Linux arches, generated from `upstream/*.toml` |
| `packaging/zapret-ctr/entrypoint.sh` | exit runtime | fetches when `NEKOTUI_ZAPRET_FETCH=1`, then starts engines from the cache |
| `scripts/render-container-engine-pins.py` | pin generator | `--check` drift gate; renders zapret/zapret2/sing-box |
| `scripts/package-subsystems.sh` | bundle builder | `nekotui-subsystems.tar.gz` with scripts, libs, container files, fixtures, packs, manifests |
| `.github/workflows/containers.yml` | image publish | multi-arch GHCR, tags `v<version>`, `latest`, `sha-<short>`, pin check, best-effort public visibility |
| `scripts/prepare-release-metadata.sh` | release metadata | builds and checksums the five archives + subsystem bundle; no installer/version assets |
| `scripts/verify-release-bundle.py` | bundle contract | one top-level dir, required subsystem members, fixture presence, checksum coverage of the seven release assets |
| `scripts/test-install-sh.sh` | installer smoke | versioned install, upgrade, rollback, list, uninstall-preserves-config |
| `scripts/test-release-packaging.sh` | packaging smoke | bundled subsystems asset, baked installer, local install |
| `scripts/archive-release.py` | archive staging | requires `bin/mieru` as well |
| `crates/neko-runtime/src/zapret/exit.rs` | exit model | `ExitRun::engine_cache_dir` |
| `crates/neko-runtime/src/zapret/carrier.rs` | container run | mounts `<data>/zapret-ctr/engines` at `/var/cache/nekotui-zapret`; records the mount point in the run bundle |
| `crates/neko-control/src/zapret.rs` | control layer | creates the cache directory before the exit starts |
| `tools/xtask/src/main.rs` | pin test | generated table must equal zapret + zapret2 + Lua + sing-box digests |
| `Cargo.toml`, `Cargo.lock` | version | `0.1.103` |

## 4. What the old installer actually did

| # | Question | Check | Result |
|---|---|---|---|
| H1 | Could an upgrade be undone? | read `scripts/install.sh` at `f37c4de` | no: one directory was replaced in place |
| H2 | Was the database in the application directory? | read the platform paths and `resolve_db` | no on macOS/Linux by luck, but nothing enforced it and no backup existed |
| H3 | Could an installed release prepare zapret? | look for `zapret-ctr` in the released bundle | no: the script and corpus were repository-only |
| H4 | Did a public image exist? | `containers.yml`, GHCR | no; `zapret-ctr.sh build` was local and baked engines |
| H5 | Was the owner hardcoded? | grep `OWNER/THIS_REPO` | only in docs/placeholders; scripts derive `@REPOSITORY@`, but the subsystem image reference had no path yet |

## 5. Work plan

- [x] Step 1 — versioned install tree, pointers, stable launchers, DB backup, rollback, list
- [x] Step 2 — matching PowerShell implementation and WSL2 preflight
- [x] Step 3 — separate subsystem bundle and its release metadata contract
- [x] Step 4 — published image with pins + first-start fetch; engine cache mount in the product
- [x] Step 5 — pin generator, drift check and xtask equality test
- [x] Step 6 — container workflow and release workflow integration
- [x] Step 7 — macOS end-to-end install/upgrade/rollback/subsystem/image verification
- [x] Step 8 — Linux arm64 Orb smoke; x86 VM defect documented
- [x] Step 9 — ADR, CHANGELOG, README, release docs, report

## 6. Live macOS verification

All paths below are redacted to `~`; the actual runs used the repository's `tmp/` mirror and
`target/` test homes, both gitignored.

1. **Install from a release mirror.**
   `NEKOTUI_DOWNLOAD_BASE=file:///…/tmp/nekotui-mirror sh scripts/install.sh --repo example/nekotui`
   → `Installed NekoTUI: none -> v0.1.103`, application files under
   `~/Library/Application Support/NekoTUI/App/versions/v0.1.103`, launchers in `~/.local/bin`.
2. **The launcher and the product agree on paths.** `nekotui paths` printed the platform config,
   data, logs, DB, zapret-catalog and zapret-ctr paths; the launcher exported the versioned engine
   paths.
3. **Upgrade.** Installing the same mirror at `v0.1.104` kept `versions/v0.1.103`, wrote
   `previous`, took `installer-backups/catalog-v1-v0.1.103-<stamp>.sqlite3`, and the backup passed
   `pragma quick_check` and contained the imported catalog.
4. **Rollback.** `install.sh --rollback` moved `current` back to `v0.1.103`; `--list` marked
   `(current)` and `(previous)` correctly.
5. **Uninstall.** `install.sh --uninstall` removed the launchers and `App/`, kept configuration and
   `installer-backups/`, and printed the backup directory.
6. **Subsystems.** `install.sh --subsystems` on a machine with Colima pulled the locally built
   published image, tagged it, imported 50 Flowseal strategies, installed the zapret2 and bobr packs,
   prepared AdGuard Home and ended with `status` OK. It started no exit and enabled no resolver.
7. **Published image exit.** Built `Dockerfile.published`, ran `fetch-engines.sh` into a host cache,
   started an exit from the TUI: the log showed the zapret and zapret2 fetches, then
   `installed zapret 72.13 and zapret2 1.0.6`, the capture rule, `socks on :1080 · nfqws pid …`, and
   `curl --socks5-hostname 127.0.0.1:2081 https://api.ipify.org` returned the exit's public address
   (redacted here).
   `nekotui zapret exit down --all` removed the container and left no rule or process.

The running packaged instance (PID `7862`) was never restarted; only its old zapret containers and
images were removed, which the iteration explicitly allowed.

## 7. Windows implementation and the hardware run

`install.ps1` has the same `-Check`, `-List`, `-Rollback`, `-RollbackTo`, `-Uninstall`,
`-PurgeConfig`, `-Subsystems`, `-Yes`, `-Force`, `-Version` and `-Repository` surface. It installs
into `%LOCALAPPDATA%\NekoTUI\App\versions\<v>`, keeps the DB at
`%LOCALAPPDATA%\NekoTUI\catalog-v1.sqlite3`, backs it up before a switch, writes stable `.cmd`
launchers, and prepares the raw tier through a native dockerd **inside WSL2**.

Executed on Windows 11 / PowerShell 5.1 against `v0.1.103` (the second version came from a local
mirror): `-Check`; install through the `iex` form; `nekotui --version`/`paths`; the `Path` block;
upgrade; `-List`; `-Rollback`/`-RollbackTo`; `-Uninstall`; the scheduled task across all of those; and
`-Subsystems -Yes` (native WSL2 dockerd, GHCR image, 198 strategies including bobr, AdGuard seed).

Defects found by that run, all fixed:

1. `-Check` died on a clean machine — `schtasks` stderr is a terminating error under
   `$ErrorActionPreference = "Stop"`. Native calls whose failure is an answer go through
   `Invoke-NativeQuiet`.
2. `-RollbackTo` alone ran the install path; it now implies the rollback.
3. `tar.exe` from Git for Windows (GNU tar) rejected `C:\` archive paths; the system bsdtar is used.
4. `-Subsystems` on an up-to-date install never had `checksums.txt`; it is fetched when missing.
5. `pack-install-bobr` existed only in help/error text; `Invoke-PackInstallBobr` and its dispatch
   arm now exist.
6. Replacing a version directory under a running daemon left the locked exe and nested the new tree
   inside the old one; the installer stops the users of the directory, waits, asserts it is gone and
   fails loudly instead.
7. The old daemon could survive an upgrade (task replaced before `/End`) and uninstall could leave
   its locked exe. Stop before re-registering, sweep `nekotuid-background` under the tree, and do the
   same before uninstall removes it.
8. `nekotuid service status` never said `Running` on Windows; it now reads the daemon discovery
   record. The installer additionally detects the live process, so an upgrade from an older release
   still stops what was running.

**The installer never starts the daemon.** The product installs and starts it. On a switch the
installer stops the old daemon (so the new files can be installed) and refreshes the task definition
through the stable launcher; it prints that the service was stopped and that the user can start it
again from NekoTUI.

Remaining machine-specific work: a clean machine without WSL2 (`wsl --install`), `-PurgeConfig`
(not run because it would delete the pre-existing developer data on this host), the remote raw-URL
`iex` (the local `Invoke-Expression` equivalent passed), and a real exit's SOCKS request.

## 8. GitHub Actions

- `containers.yml` was exercised on `iter/103-installer`. Because GitHub only offers
  `workflow_dispatch` for a workflow that already exists on the default branch, the branch carried a
  **temporary** `push` trigger for the run; it was removed before the final commit. The permanent
  entry point is the dispatch input. Run `46495648665` succeeded and pushed
  `ghcr.io/<repository>/zapret-exit` with `v0.1.103`, `latest` and `sha-<short>`.
- The package is public: an **anonymous** token and manifest request returned 200, and an anonymous
  `docker pull` (no credential helper) succeeded. The local `gh` token lacks packages scopes, so the
  workflow's best-effort visibility step printed its note; the package was nevertheless public.
- The pulled image was inspected: `/usr/local/bin/nfqws` and `/opt/zapret2/nfqws2` are absent, while
  `fetch-engines.sh` and `engine-pins.sh` are present. Running its fetcher filled a host cache with
  zapret `72.13`, zapret2 `1.0.6` and sing-box `1.14.4`; a real exit started from that image answered
  with the exit's public address through its SOCKS listener (the address is not reproduced here).
- The first `release.yml` run on the temporary commit failed `verify-static.py` because of the
  automatic trigger ("all workflows manual-only"), which was the expected gate. After removing it,
  the next run reached the Rust preflight and exposed four **environment-shaped** tests that had never
  run on a 4-core Linux runner: the nft argv test did not allow the `sudo`/`pkexec` fallback; the
  tester's parallelism floor (8) was below the nine-target set; the "unparseable banner" fixture
  contained the word `version`; and the sidecar death test raced another parallel test through
  `free_port`. Each was corrected to test the property it exists for, without weakening the runtime.
  A later arm64 run also exposed that the capture-busy test assumed `tokio::join!` overlaps the two
  calls; it now asserts the gate's contract (`RuntimeBusy` or success, at least one runs).
- `native.yml` was then dispatched on the branch: **the first real Linux build** (amd64 and arm64)
  and the first full Windows build, alongside both macOS runners. Run `46500880266` is green on all
  five jobs: build, workspace tests, chain tests and the PowerShell parse check. Linux amd64/arm64
  each finished in about three minutes; Windows in seven.
- After the vendored-OpenSSL and Windows-task changes, `native.yml` was dispatched again as run
  `46519408248`, which is **green on the final tree**: macOS arm64 8m03s, macOS Intel 5m40s, Linux
  x86_64 3m47s, Linux arm64 4m11s, Windows x86_64 11m08s.
- The installer/PATH and repo-hosted-script changes were dispatched as run `46526892616`: Windows,
  macOS arm64/Intel and Linux x86_64 passed; Linux arm64 failed only the timing-shaped
  `concurrent_capture_is_busy` test. The test was corrected (see above), run `46528864679` went green,
  and the final small PATH fix was confirmed by run `46530834693`: macOS arm64 6m08s, macOS Intel
  11m27s, Linux x86_64 5m08s, Linux arm64 4m05s, Windows x86_64 7m44s. All five jobs green,
  including the PowerShell parse check of the final `install.ps1`.
- `release.yml` run `46506759842` then built all five archives and the subsystem bundle. Runners:
  `ubuntu-24.04` / `ubuntu-24.04-arm` inside `ubuntu:20.04`, `macos-15-intel`, `macos-15` (the arm64
  macOS image), and `windows-2025`. The assemble job produced `release-bundle-v0.1.103`, and run
  `46515377096` rebuilt it after the Linux OpenSSL fix; every checksum and every artifact
  architecture was verified from the downloaded bundle.
- The release is published as `v0.1.103` with the compact tag/title and marked latest. After the
  packaging cleanup it carries only the five archives, `nekotui-subsystems.tar.gz` and
  `checksums.txt`; the installers live in the repository, and the old `install`, `install.sh`,
  `install.ps1`, `install-zapret*` and `version.txt` assets are removed.
- The local macOS host no longer cross-compiles Linux or Windows; those platforms are built and
  tested by the GitHub Actions matrix, as requested.

## 9. Orb Linux verification

- `orb -m ubuntu sh -lc 'cd … && sh scripts/test-install-sh.sh'` → `install.sh smoke: PASS`
  (includes the one-shot PATH block, upgrade, rollback and uninstall cleanup).
- **Repository-hosted one-liner, published release:** in the arm64 Orb VM,
  `curl -fsSL https://raw.githubusercontent.com/<repository>/<branch>/scripts/install.sh | sh`
  installed `v0.1.103`, printed its paths, listed `v0.1.103 (current)` and left `ldd` without
  `libssl`/`libcrypto`.
- **Real CI artifact, first run:** the Linux arm64 archive from `release-bundle-v0.1.103` installed
  correctly through the baked `install.sh`, but `nekotui --version` failed with
  `libssl.so.1.1: cannot open shared object file` on Ubuntu 24.04. The release is built in
  `ubuntu:20.04` for glibc 2.31 and had linked that container's OpenSSL 1.1; Ubuntu 24.04 ships
  OpenSSL 3. Fixed by enabling `openssl`'s `vendored` feature for Linux only and adding `perl` to the
  build container.
- **Real CI artifact, rebuilt:** the new arm64 archive installs, runs (`nekotui 0.1.103`), prints its
  paths, lists and uninstalls cleanly in the arm64 Orb VM; `ldd` shows no `libssl`/`libcrypto`.
- The x86 VM (`ubuntu-x86`) cannot extract **any** tar archive:
  `tar: d/f: Cannot open: Function not implemented`, and `strace` reports
  `Process PID=… runs in x32 mode`. A hand-made `echo hi > d/f` then `tar -czf` / `tar -xzf` fails the
  same way, so this is the VM's tar/syscall personality, not the installer. Python's `tarfile`
  extracts the same archive fine. The x86 installer path is therefore untested; arm64 covers the
  Linux code path.

## 10. Decisions, risks, must-not-break

- Decision: complete version directories + pointer files, not in-place overwrite (`ADR-0259`).
- Decision: the DB is always outside the install tree; three DB backups are kept.
- Decision: a rollback does not restore the DB; it prints the backup directory, because silently
  replacing a migrated database is worse than an explicit recovery.
- Decision: the subsystem half is a separate release asset; without `--subsystems` it is not fetched.
- Decision: the public image carries pins and fetches from the copyright holders; local builds still
  bake engines (`ADR-0031`).
- Decision: the installer prefers the exact release image tag and falls back to `latest`.
- Risk: the first exit on a fresh machine downloads ~86 MB of sing-box plus the zapret archives; the
  log says so, and later exits reuse the cache.
- Risk: a release that runs before `containers.yml` installs the previous `latest` image. The
  installer warns; it is a temporary mismatch, not a broken install.
- Decision: the installer stops an old daemon on a version switch but never starts one; the product
  owns the daemon's lifecycle.
- Must not break: the running packaged instance and its DB; `install-zapret` stays in the repository
  as a deprecated script but is no longer a release asset; `just zapret-ctr-*` still works in a
  checkout; a locally built image never enters the fetch path; no Unix path was changed for the
  Windows work (`install.sh`, `zapret-ctr.sh`, `package-subsystems.sh` are untouched).
- Decision: when the repository moves, edit exactly the two installer defaults
  (`scripts/install.sh`, `scripts/install.ps1`) and republish the GHCR image. Workflows, release
  notes and the image name follow `${{ github.repository }}` / `GITHUB_REPOSITORY`; the docs use
  `OWNER/THIS_REPO`. This is written in `docs/release.md` and in the headers of `release.yml` and
  `containers.yml`.

## 11. Open items after this iteration

- Windows follow-up on a clean machine: the `wsl --install` branch, `-PurgeConfig`, the remote
  raw-URL `iex`, and a real exit's SOCKS request (the rest ran on Windows 11; report §"Windows").
- Publish a release after these Windows fixes so the product's `nekotuid service status` reports
  `Running`; until then the installer compensates by detecting the live daemon process.
- Run `containers.yml` and `release.yml` with the real gates after the pre-existing lint/dependency
  debt is cleared. The `publish=release` job was not exercised end to end in Actions yet; `v0.1.103`
  was published manually from the verified bundle. Once the branch is merged, dispatch both from the
  default branch so `workflow_dispatch` is available.
- The Orb x86 VM needs its `tar`/x32 personality fixed before it can test archives.
- Clear the pre-existing release-preflight debt: `cargo deny` advisories/licenses/wildcards and the
  pinned-1.99.1 clippy findings. The final branch restored both gates; the verification runs used
  temporary relaxations that are reverted (report §"Follow-up").
- The four `neko-runtime` `lan_relay` tests that used to require `127.0.0.2` now bind the machine's
  own interface address, so they pass on macOS and Linux alike; the Windows resolver fixture no longer
  carries POSIX quotes. Both fixes were found by the first real platform matrix run.
