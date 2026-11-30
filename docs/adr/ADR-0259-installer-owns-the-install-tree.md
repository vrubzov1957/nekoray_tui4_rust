# ADR-0259 — The installer owns the install tree, and the published image fetches its engines

**Status:** Accepted (iteration 103).
**Date:** 2026-11-30
**Related:** `ADR-0031` (engine bytes stay between the user and the copyright holder),
`ADR-0041` (a container exit), `ADR-0044` (container tier), `ADR-0168` (the application archive
carries binaries and nothing else), `ADR-0028` (manifest pins),
`scripts/install.sh`, `scripts/install.ps1`, `scripts/package-subsystems.sh`,
`packaging/zapret-ctr/Dockerfile.published`, `.github/workflows/containers.yml`.

---

## Context

The pre-iteration installer downloaded one archive and unpacked it into one directory. That was
enough while every release replaced the previous one in place, but it made three things impossible:

1. **A failed upgrade had no way back.** The previous release's files were overwritten, and the only
   way to recover was to download the old release by hand.
2. **The database could be replaced by an upgrade.** A layout that keeps `catalog-v1.sqlite3` under
   the application root turns "install the new version" into "delete the user's data"; the desktop
   and XDG layouts happen to put the database elsewhere, but the installer did not own that rule.
3. **The subsystem half had no delivery path.** The Flowseal corpus, `scripts/zapret-ctr.sh` and the
   container files are not needed to launch the TUI and would add ~3.5 MB to every application
   archive (`ADR-0168`). A raw-tier user needs them; a plain SOCKS user does not.

The raw tier also needs a container image. A locally built image may contain the bol-van engine
because nothing leaves the user's machine, but a **published** image must not: `ADR-0031` keeps those
bytes between the user and the copyright holder. At the same time the exit needs an engine, and
macOS cannot use Docker Desktop as the L3 carrier.

Finally, the repository owner/name used to appear in several scripts and documents. A copy that
drifts from the publishing repository produces a release whose installer downloads from a repository
that does not exist — a failure found only after publication.

## Decision

**The installer is the only thing that owns the installation, releases are built by GitHub Actions,
and the published image carries pins rather than engine bytes.**

### 1. GitHub builds the artifacts; the installer only downloads and verifies

`release.yml` builds the five native archives and `containers.yml` builds the multi-arch image. Its
publication job creates a real GitHub Release by default (`publish=release`); `publish=draft` and
`publish=none` exist for review and artifact-only runs. A published release is marked latest, which
is what makes the documented `/releases/latest/download/install.sh` one-liner work.

The installers do not call the GitHub API. They read `version.txt` from
`releases/latest/download/` (or `download/vX.Y.Z/` for a pinned version) and download
`checksums.txt`, the platform archive and the optional subsystem bundle from the same base URL. A
draft release is therefore invisible to `latest`, exactly as GitHub defines it.

`install.sh` / `install.ps1` never invoke `cargo`. A local `just package` remains a developer
fallback and is not part of the user path.

### 2. One source for the repository

The download owner/name appears in exactly two source lines, because the two installers must be
self-contained for `curl | sh` and `irm | iex`:

- `scripts/install.sh`: `repository="@REPOSITORY@"`
- `scripts/install.ps1`: `[string]$Repository = "@REPOSITORY@"`

The release build substitutes both with `${{ github.repository }}`; a checkout derives it from
`origin`; `--repo` / `-Repository` and `NEKOTUI_REPOSITORY` override it. No workflow, packaging
script, TUI source or document carries a second handwritten copy. The placeholder is never a valid
fallback, so a template accidentally shipped unbaked fails immediately with an instruction instead
of downloading from a guessed repository. Moving to another GitHub repository means changing the
remote (or those two placeholders in a fork) and rerunning the release.

### 3. A versioned install tree

```
<install_root>/
├── versions/<vX.Y.Z>/      # one complete release per version, never edited in place
├── current                 # the version the launchers execute
├── previous                # the version `--rollback` returns to
└── subsystems/<vX.Y.Z>/    # the optional subsystem bundle for that release
```

- `versions/` keeps every installed release, so `--rollback` and `--rollback-to` are pointer moves,
  not downloads.
- `current` and `previous` are the only mutable state. A switch writes a temporary file and renames
  it, so a crash cannot leave a half-written pointer.
- Stable launchers live in `bin/` (`~/.local/bin` by default, `%LOCALAPPDATA%\NekoTUI\bin` on
  Windows). They read `current` on every start and export the engine paths of that version, including
  `NEKOTUI_MIERU`; a service definition therefore follows upgrades without being rewritten with a
  versioned path.
- An existing background service is re-registered through the stable launcher. It is restarted only
  when it was already running, and the installer says that active connections may be interrupted.

### 4. The database is always outside the replaceable tree

The catalog lives at the platform's user-data location, never under `versions/`. Before a switch the
installer takes a consistent SQLite backup (`.backup`, falling back to a copy) into
`<data>/installer-backups/` and keeps the three newest. A rollback keeps the database in place and
says plainly that a newer release may already have migrated it; the backup is the escape hatch.

`--uninstall` removes application files and launchers but keeps configuration and backups.
`--purge-config` is the explicit opt-in that removes them.

### 5. The subsystem half is a separate, opt-in release asset

`nekotui-subsystems.tar.gz` carries `scripts/zapret-ctr.{sh,ps1}`, `scripts/lib/toolchain.{sh,ps1}`,
the container files, the strategy fixtures, the bobr pack and the upstream manifests.
`install.sh --subsystems` downloads it into `subsystems/<version>/`, verifies it against
`checksums.txt`, and runs it with `NEKOTUI_CTR_BIN` pointing at the installed product. Without
`--subsystems` none of this is fetched.

`--subsystems` **prepares**, it does not **activate**: it installs the runtime, pulls the image,
imports the strategy catalog and seeds AdGuard Home, but starts no exit and enables no resolver.
Preparation and activation stay different acts (`ADR-0041`).

The preflight reports what the machine has and what the flag would do, and `--check` prints the same
without changing anything. Where a command can install the missing piece, it does:

| Platform | Runtime | Missing pieces it installs |
|---|---|---|
| macOS | Colima only | Homebrew (official installer), `colima`, `docker`; warns if the Docker context is not Colima |
| Linux | native `docker` or `podman` | the CLI through `apt-get` / `dnf` / `pacman`; starts the daemon; explains the `docker` group when the daemon still refuses |
| Windows | native dockerd **inside WSL2** | WSL2 (`wsl --install`); Docker Desktop is rejected because it cannot forward at L3 |

The installer fails fast with an exact command only when it is not allowed to proceed (no terminal
and no `--yes`, an unsupported package manager, virtualization unavailable).

### 6. The published image carries pins, not engines

`packaging/zapret-ctr/Dockerfile.published` copies `entrypoint.sh`, `fetch-engines.sh` and the
generated `engine-pins.sh`, and nothing from `zapret`/`zapret2`. On the first exit start,
`fetch-engines.sh` downloads the pinned zapret, zapret2 and sing-box releases from their copyright
holders, verifies the archive and member digests, and writes them into the host cache mounted at
`/var/cache/nekotui-zapret`. Later exits reuse the cache. The product gained
`ExitRun::engine_cache_dir`, mounted from `<data>/zapret-ctr/engines`.

The pins are generated by `scripts/render-container-engine-pins.py` from `upstream/zapret.toml`,
`upstream/zapret2.toml` and `upstream/sing-box.toml`; `--check` fails on drift and an `xtask` test
fails if the generated file stops pinning exactly the manifest digests. A local
`scripts/zapret-ctr.sh build` still bakes the engines in and never takes the fetch path.

`containers.yml` publishes `ghcr.io/<repository>/zapret-exit` with `v<workspace version>`, `latest`
and `sha-<short>` tags. The installer pulls the exact release tag and falls back to `latest` when a
release predates a container rebuild; a locally tagged image is reused without a registry request.

### 7. Windows is the same design, executed through WSL2

`install.ps1` mirrors the parameters, versioned tree, backups, rollback and launchers. It separates
"the TUI runs on Windows" from "the raw tier runs in WSL2": the subsystem half installs a native
dockerd inside WSL2, where the L3 carrier and network namespaces exist. This path is parse-checked on
the Windows runner but has not been executed on real Windows hardware; the report records it as
partial.

## Why not the alternatives

- **Upgrade in place with a `.old` copy.** It keeps one previous binary but not a coherent version
  directory, and a partially overwritten tree is not runnable. A pointer between complete trees is
  simpler to reason about and makes rollback a one-line operation.
- **Install the subsystem bundle into the main archive.** It penalises every user who only wants a
  SOCKS proxy and makes the application archive depend on fixtures that the product never reads.
- **Bake the engines into the public image and call the registry private.** A private image makes the
  documented `curl | sh` path unusable without a GitHub token, and it does not change the licence
  position: publishing the bytes is redistribution either way.
- **Docker Desktop on macOS.** It does not provide the L3 forwarding the exit needs; Colima with
  `--vm-type vz` does. The preflight says so rather than letting the user discover it at first exit.
- **Build on the user's machine.** It requires a Rust toolchain, is slow, and makes the shipped
  artifact different from the one CI verified. It remains only as a developer path.

## Consequences

- Disk use grows by one release per version (tens of MB), bounded by `--uninstall`; there is no
  automatic pruning of old versions because a rollback target is exactly what they are for.
- The first `--subsystems` on a new machine downloads the image and, on the first exit, ~86 MB of
  sing-box plus the zapret archives into the cache. The installer and the exit log say when this is
  happening.
- A published release now needs two workflows to have run: `release.yml` for the application assets
  and `containers.yml` for the image. The installer degrades to `latest` if the exact tag is missing,
  and says so.
- Repository owner/name is still visible in generated release assets (that is the point of the
  substitution); what is forbidden is a second handwritten copy.
- The Linux archive is built against glibc 2.31 in `ubuntu:20.04`, which originally linked that
  image's OpenSSL 1.1 and made the binary fail on distributions that only ship OpenSSL 3. `openssl`
  is therefore vendored **for Linux only**; macOS keeps the system Security framework and Windows
  keeps schannel. `perl` is part of the Linux build container because `openssl-src` needs it.

## Windows follow-up

1. Run `install.ps1 -Check` on a clean Windows 11 machine and compare its output with `install.sh
   --check` on macOS/Linux.
2. Install, upgrade from the previous release, `-Rollback`, `-List`, `-Uninstall`, then
   `-PurgeConfig`; confirm the database survives the first four and disappears only with the last.
3. Register the background daemon (`nekotuid service install`), then upgrade and roll back; confirm
   `schtasks /Query /TN "NekoTUI\nekotuid" /XML` points at the active version's
   `nekotuid-background.exe` and that the task is restarted only when it was already running.
4. Run `-Subsystems -Yes` on a machine without WSL2; confirm `wsl --install` is attempted, the
   published image is pulled inside WSL2, and the strategy catalog lands in the Windows data
   directory.
5. Start one real exit from the TUI and confirm the SOCKS port answers; this is the only step that
   proves the WSL2 carrier, and it is why this document calls Windows partial rather than verified.
