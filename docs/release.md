# Manual pre-stable release and installer workflow

Iteration 11 keeps **all GitHub Actions manual-only** while restoring the repository CI/release
surface. Nothing runs on push, pull request, tag, cron or other automatic repository events yet.
`ci.yml`, `native.yml`, `extended.yml` and `release.yml` are started only with
`workflow_dispatch` so the pre-stable project can exercise the complete gates without silently
burning runner time or publishing artifacts because somebody pushed a branch.

## Runtime dependency supply chain

Four external inputs are staged or fetched by `xtask`, plus one corpus that is committed rather than
fetched. **`docs/upstream-pinning.md` is the runbook**: it records where each pin lives, how to obtain
a new version and its digests from GitHub, every file that must change on a bump, and what fails if it
is done wrong.

Shipped in the release bundle:

- sing-box `1.14.4` from `SagerNet/sing-box`; every supported target has a literal SHA-256 in
  `upstream/sing-box.toml`;
- Xray `26.10.31` from `XTLS/Xray-core`; target asset names match the Go reference. `xtask` checks the
  downloaded archive against the literal SHA-256 in `upstream/xray.toml`. Those fields used to be
  empty and were the stable-release blocker this document named; the 26.10.31 security release filled
  them (`ADR-0179`), and `scripts/verify-static.py` fails if an empty pin reappears.

Optional, and deliberately absent from every bundle:

- zapret `72.13` from `bol-van/zapret` (Linux `nfqws`, Windows `winws` + WinDivert + Cygwin), pinned in
  `upstream/zapret.toml`;
- zapret-for-mac `0.2.0` from `naladwepo/zapret-for-mac` (macOS `zapretd` + `zaprctl`), pinned in
  `upstream/zapret-for-mac.toml`.

Neither is redistributed: the licence position (bol-van's repository ships no LICENSE file) is
recorded in `THIRD_PARTY_NOTICES` and ADR-0031, and the historical user-facing fetch is
`scripts/install-zapret.sh` / `install-zapret.ps1`. Those scripts remain in the repository but are
deprecated and are **not** release assets; the raw tier is the container exit. `xtask package` stages
neither engine, so a bundle cannot carry one by accident. The Flowseal strategy corpus is committed
test data under `fixtures/zapret/` and is not part of any bundle either.

Developer recipes:

```sh
just sing-box
just xray
just upstreams
just upstream-check

# the raw tier: a container exit (ADR-0041), so the recipes are the ecosystem's
just zapret-ctr-doctor  # can this machine run an exit at all
just zapret-ctr-setup   # carrier -> doctor -> image -> four catalog layers -> status
just zapret-ctr-status  # the carrier, the image, the exits the product runs
```

The raw tier has ONE environment: `zapret-ctr-*` acts on the container tier (`target/nekotui-ctr`
for the fetched Linux engines), and the lifecycle of an actual exit belongs to the product
(`nekotui zapret exit up|down|status`). The catalog recipes take a `home`: the default is `package`
— the platform's own application directories, which `just run-package` reads — while `dev` and
`ctr` select `target/dev-home` and `target/ctr-home`. The `zapret-dev-*` and `zapret-pkg-*` families
this surface used to be split into — the developer sandbox and the staged bundle, each staging a
**host** engine — are gone with the host-engine track they prepared (ADR-0044), together with
`scripts/stage-zapret-engine.sh`. `test-zapret`, `zapret-check`, `zapret-ref-check` and `run-package`
stay repository-level and unprefixed (ADR-0038).

`just setup` runs `just upstreams` and deliberately does not fetch an engine; it prints the hint
instead. `xtask package` always stages both `bin/sing-box` and `bin/xray`
into `dist/<platform>/`, and refuses to archive a bundle that is missing either of them.
The current codebase consumes Xray as a deterministic auxiliary sidecar for the canonical Xray-only
semantics that Rust currently preserves. sing-box remains the default and still owns the public
SOCKS/TUN/routing/accounting plane. ADR-0015 records the deliberately incomplete boundary:
XHTTP/splitHTTP, FinalMask/mKCP canonical preservation and Xray-backed AUX are not enabled by a
runtime-error fallback and remain fail-closed until their typed migration is implemented.

## Local release preflight

On a machine with Rust 1.99.1 and `just`:

```sh
just verify
just package
just run-package
```

`just package` builds the workspace in release mode and stages a complete bundle into
`dist/<platform>/` for the host (`linux-amd64`, `linux-arm64`, `darwin-amd64`, `darwin-arm64`,
`windows-amd64`). The staged directory is the runnable unit and contains exactly what the published
archive expands to:

```
dist/darwin-arm64/
├── nekotui
├── nekotuid
├── nekotui-helper
├── start_nekotui.sh              # runs the bundle beside it
├── start_nekotui_sticky.sh       # the same, with the restore policy set
├── bin/sing-box
├── bin/xray
├── README.md
└── THIRD_PARTY_NOTICES
```

Windows additionally carries `nekotui-win-helper.exe` and `nekotuid-background.exe`, and its launch
pair is `start_nekotui.cmd` / `start_nekotui_sticky.cmd` instead of the two `.sh` files — a batch file needs no
execution policy and no POSIX shell, which a stock Windows host has neither of. The workspace version
is not part of the directory name; the Git tag on the release is the version.

### Launching a staged bundle

`start_nekotui` and `start_nekotui_sticky` are the two files a person runs. They live in `packaging/launch/` and are
copied into every staged bundle by `xtask package`, so `just package`, `just package-target` and the
release workflow all carry them without a separate step — and `scripts/archive-release.py` refuses to
archive a bundle that lost either one.

```sh
dist/darwin-arm64/start_nekotui.sh            # the bundle, as it is
dist/darwin-arm64/start_nekotui_sticky.sh     # the same, with NEKOTUI_RESTORE=full
```

`start_nekotui` does three things and nothing else: it finds the binary beside itself, clears the two
variables a **development** shell leaves behind (`NEKOTUI_HOME`, `NEKOTUI_DAEMON_EXE` — they would
point the bundle at `target/dev-home` and at a daemon from a build tree), and executes it with the
arguments it was given. It sets **no** engine path: the product resolves `bin/sing-box` and
`bin/xray` beside itself and prefers them over the environment (`ADR-0018`), so a launcher that
exported paths could only disagree with the directory it was shipped in. It also selects no backend —
a running daemon wins, otherwise the runtime is owned embedded (`ADR-0063`).

`start_nekotui_sticky` is `start_nekotui` plus one exported variable: it sets `NEKOTUI_RESTORE=full` and calls
`start_nekotui`, which is why the two cannot drift apart. On its own it restores nothing — the policy reaches
the **install** (`d`) and the daemon acts on it, exactly as the section below describes. It is the
file to hand somebody who wants "the thing that keeps working after a reboot".

Both scripts are the portable form. An **installed** release (`install.sh`, `install.ps1`) generates
its own launchers in `bin/`, which point at the versioned directory and follow `current`; the pair in
the archive is what a staged or unpacked bundle is started with.

`just run-package` starts that staged bundle exactly as an installed release would run: the binaries
come from `dist/` instead of `target/debug/`, and the catalog, configuration and logs live in the
platform's own application directories (`~/Library/Application Support/NekoTUI` and
`~/Library/Logs/NekoTUI` on macOS, the `$XDG_*` triple on Linux, `%APPDATA%\NekoTUI` and
`%LOCALAPPDATA%\NekoTUI` on Windows). Nothing is written into the build tree, so the state survives
`rm -rf target`; `just dev` keeps its disposable `target/dev-home` sandbox instead. It selects no
backend: the application prefers a compatible running daemon and otherwise owns the runtime in
embedded mode, and the in-engine switch moves between the two. `just run-package doctor` runs the
packaged non-interactive self-check.

### Restore after a restart (`NEKOTUI_RESTORE`)

A machine that comes back from a reboot comes back with what it had only if it was asked to. The
variable is three-valued, and it is **`off` by default** — a run that sets nothing restores nothing:

| Value | What a start brings back |
| --- | --- |
| `off` (the default) | nothing: no containers, no tunnels, no resolver |
| `containers` | the zapret exits and the AdGuard Home resolver — and **not** the runtime |
| `full` | those, plus the Primary, the chain session, the AUX channels and the system proxy |

It is not a flag for the launch. What it acts on is the **daemon's** own observation ("this is what
was running a moment ago", written on change and kept in a row of its own, so the `F`/`f` snapshot —
the state the user chose by hand — is never touched by it), and only a process that outlives the
interface can honour that. A packaged run owns its runtime embedded when no daemon answers, an
embedded runtime dies with its process, and the restore is therefore the daemon's alone: an embedded
run restores nothing whatever the variable says.

What the variable does at launch is reach the **install**. Press `d` in a session that carries it and
the policy is recorded in the configuration, next to the base port; from then on every daemon start
restores, including the one the login item makes after a reboot, and a later launch *without* the
variable keeps the recorded answer. `d` installs and enables autostart but deliberately starts nothing
— an embedded owner is live, and two runtime owners is the invariant it must not break — so the first
restore is the daemon's next start; `b` (switch to Background) records the same policy and starts the
daemon immediately, which is the way to see the restore happen in the same session. That is what makes
one policy work on all three platforms: a launchd plist and a systemd unit can carry an environment
and a Task Scheduler action cannot, so the registration is not where this can live.

```sh
just run-package                    # policy off, unless the shell already exports the variable
just run-package-dar                # NEKOTUI_RESTORE=full — then press `d` to record it
just run-package-dar containers     # the exits and the resolver only, never the runtime
```

`run-package-dar` is named for the daemon (`dar`: daemon auto restore) because the daemon is what
restores and the run is not; it is the same shape as `run-package-port`, with the same rule — the
value moves this run and only the install writes it down. A mistyped value is refused rather than
guessed (`NEKOTUI_RESTORE=flul` keeps the stored policy and logs the refusal), because a typo is not a
request to connect.

A staged bundle starts with an **empty catalog**. `just zapret-ctr-setup` defaults to the `package`
home, so it fills the platform's own application directories — the same home `just run-package`
reads — and imports all four catalog layers (Flowseal z1, Flowseal z2, the other suppliers' z1,
ZapretGUI z2). `just zapret-ctr-import-app` is the catalog-only spelling of exactly that import: the
name is kept from when it ran only the z1 step, and it still defaults to `package`:

```sh
just package                    # stage the bundle (no raw-tier engine — ADR-0031)
just zapret-ctr-import-app      # four catalog layers into the app's own home
```

The import is additive — it writes the strategy rows, the `zapret` group and the asset catalog and
touches no other table — so it is safe against an installation that already holds servers. The image
needs no equivalent step, because a docker image is global to the daemon and the product probes it
with `image inspect` rather than looking for a receipt in the app's home.

If the exit image is already present, `just zapret-ctr-import-app` is the whole preparation and no
image build is needed. Point `NEKOTUI_CTR_BIN` at the staged binary to keep the catalog steps from
compiling the workspace (use `$env:NEKOTUI_CTR_BIN = 'dist\windows-amd64\nekotui.exe'` in
PowerShell):

```sh
NEKOTUI_CTR_BIN=dist/<platform>/nekotui just zapret-ctr-import-app
```

For an installed release with no checkout, the same four steps by hand are the product commands with
no `NEKOTUI_HOME` in the environment, in this order:

```sh
nekotui zapret import fixtures/zapret/bat --assets fixtures/zapret/assets --tag 1.10.3
nekotui zapret pack install
nekotui zapret import fixtures/zapret/corpus/winws1 --assets fixtures/zapret/assets \
  --tag 21.1.1.7 --supplier zapretgui --supplier-prefix original_bolvan=bolvan
nekotui zapret pack install --file packaging/zapret-pack/zapretgui-z2-v1.jsonl.deflate
```

The bundle carries no raw-tier engine by design: `package` stages `sing-box` and `xray` only, and
ADR-0031 keeps the engine out of release archives — the raw tier's engine lives in the container
image, which `just zapret-ctr-build` produces and `scripts/archive-release.py` has no opinion about.
`scripts/archive-release.py` still refuses to archive a bundle that holds host-engine bytes, so the
ADR-0031 property survives even if a local preflight drops some there.

`run-package` itself requires none of this. A bundle without the engine is complete and runs exactly
as an installed release does; the raw tier reaches it through a container exit.

`package-macos`, `package-linux` and `package-windows` are host-OS-guarded aliases of `package`. For
an explicit target:

```sh
just package-target x86_64-apple-darwin
```

The package stage verifies the exact external runtime artifact before copying it into `dist/`, and
`scripts/archive-release.py` refuses to archive a bundle that is missing the application binaries or
either runtime. Windows hosts without Git Bash (and therefore without the `sh` that the recipes run
under) can use the native entry points directly:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\package.ps1
powershell -NoProfile -File scripts\run-package.ps1
```

## Manual GitHub Actions gates

The repository contains five manual-only workflows:

- **CI verification (manual)**: static architecture checks, rustfmt, workspace check/tests,
  parser/store/API-control/TUI test lanes, Clippy, rustdoc, pinned `cargo-deny 0.20.2`, installer
  smoke and release-packaging smoke;
- **Native platform matrix (manual)**: native build/test/check on Linux amd64/arm64, macOS
  Intel/Apple Silicon and Windows amd64, plus a PowerShell parse check of the installer and
  packaging scripts on the Windows runner;
- **Extended verification (manual)**: upstream runtime-manifest verification, dependency policy,
  the 100k-row TUI performance fixture, installer/package smokes, and the `chain-live` job that
  fetches the pinned sing-box and Xray and runs `just chain-check` against them;
- **Release build (manual)**: full preflight, five native release packages, verified sing-box +
  Xray staging into `dist/<platform>/`, stable archives, checksums/installers/subsystem bundle,
  assembled-bundle verification and one aggregate release bundle;
- **Container images (manual)**: the multi-arch `zapret-exit` image pushed to GHCR with the
  workspace version, `latest` and `sha-<short>` tags, with the engine-pin drift check in front of
  it. `push=false` builds an OCI archive artifact instead and touches no registry.

All external GitHub Actions used by these workflows are pinned to full commit SHAs. Normal jobs
have `contents: read`; only the explicitly requested publication job receives
`contents: write`.

**A release does not run unless `chain-live` was green on the same commit.** The chain gates are
claims about the *pinned* sing-box and Xray (`docs/architecture/nekotui-implementation-chain-handbook-v1.md`
§3.1), and a release built from a commit whose gates were never run against those bytes is a release
whose chain mode is unverified — the one thing the manual `extended.yml` job exists to prevent.
Run **Actions -> Extended verification (manual)** on the release commit and let `chain-live` finish
before **Actions -> Release build (manual)**. The rule is not waived for a documentation-only
change: a bump of a pin under `upstream/` is exactly the change it is written for (§14.3).

To build a release bundle, open **Actions -> Release build (manual) -> Run workflow** and enter the
exact workspace version, for example `v0.1.2`. Equivalent GitHub CLI invocation:

```sh
gh workflow run release.yml -f version=v0.1.2 -f publish=release
```

`publish=release` (the default) publishes a real GitHub Release after every package succeeds, so
`/releases/latest` points at it immediately. `publish=draft` creates or updates a draft instead, and
`publish=none` only produces workflow artifacts. The release tag is compact (`vX.Y.Z`, the same value
as the workspace version), the release title is the tag, and a newly created tag points at the
workflow commit (`gh release create --target "$GITHUB_SHA"`). The workflow performs:

1. requested/workspace version validation;
2. static verifier + full Rust preflight + pinned `cargo-deny` + release-packaging smoke;
3. native builds for Linux amd64/arm64, macOS amd64/arm64 and Windows amd64;
4. Linux release builds inside Ubuntu 20.04 containers to retain the handbook glibc 2.31 baseline;
5. verified sing-box + Xray staging through `xtask package` into `dist/<platform>/`;
6. stable archive naming (`nekotui-linux-amd64.tar.gz`, etc.) from the staged platform directory;
7. assembly of `checksums.txt` and the `nekotui-subsystems.tar.gz` bundle; the installers are
   **not** release assets — they live in the repository and are fetched from
   `raw.githubusercontent.com`;
8. validation of the assembled bundle with `scripts/verify-release-bundle.py` — one top-level
   `nekotui-<platform>` directory per archive, one top-level `nekotui-subsystems` directory in the
   subsystem bundle, the required members inside both, and a `checksums.txt` that covers exactly the
   published assets with matching digests;
9. upload of a single `release-bundle-vX.Y.Z` workflow artifact;
10. publication of that bundle as a GitHub Release (unless `publish=none`), marked latest so
    `/releases/latest` resolves to it. The release contains only the five platform archives, the
    subsystem bundle and `checksums.txt`.

The `zapret-exit` image is a separate manual run (**Actions -> Container images (manual)**) because
it is not tied to the five native archives and because a release may legitimately reuse an image
whose pins did not change. Run it on the release commit before announcing a release:

```sh
gh workflow run containers.yml -f version=v0.1.103 -f push=true
```

The installer requests `ghcr.io/<repository>/zapret-exit:vX.Y.Z` and falls back to `latest` when the
exact tag is absent, so a release does not become unusable if the image run happens afterwards. The
workflow makes the package public on a best-effort basis; if the token cannot change visibility, set
**Package settings -> Visibility -> Public** once after the first push.

Release binaries are compiled with `NEKOTUI_GIT_COMMIT`, `NEKOTUI_DISTRIBUTION` and a per-job
`NEKOTUI_BUILD_DATE_UTC`, which `crates/neko-domain/src/build_meta.rs` bakes in at compile time, so a
downloaded artifact can report its real provenance instead of `unknown`/`dev`.

The publication job is the only job with `contents: write`. It uploads the complete bundle from the
`release-bundle-vX.Y.Z` artifact and either creates the release or updates the existing assets in
place. That is deliberate: a rerun of the same version uploads new bytes with `--clobber` without
moving the tag, so the tag continues to name the source commit while the assets are replaceable
during iteration.

The install scripts are **not** downloaded from the release. They live in the repository and are
fetched from `raw.githubusercontent.com`; the release is only the artifact store. The Unix installer
resolves `latest` by reading the final URL of `https://github.com/<repository>/releases/latest`
(GitHub redirects it to `/releases/tag/vX.Y.Z`); the PowerShell installer asks the GitHub API for
`tag_name`. A pinned version bypasses the lookup. Both then download `checksums.txt` and the platform
archive from `releases/download/<tag>/`, so a draft release is invisible to `latest` exactly as GitHub
defines it, and no `version.txt` asset is needed.

### One source for the download repository

The owner/name is written in exactly two source lines, one per installer, because each script must be
self-contained when piped from `raw.githubusercontent.com`:

- `scripts/install.sh`: `repository="vrubzov1957/nekoray_tui4_rust"`
- `scripts/install.ps1`: `[string]$Repository = "vrubzov1957/nekoray_tui4_rust"`

Everything else follows the repository automatically:

- `release.yml`, `native.yml`, `extended.yml` and `containers.yml` use `${{ github.repository }}` or
  the `GITHUB_REPOSITORY` environment variable;
- the GHCR image reference is built from `${{ github.repository }}` in `containers.yml` and from
  `ghcr.io/$repository/zapret-exit` in the installers, so it follows the same two defaults;
- the generated release notes use `${GITHUB_REPOSITORY}` and the default branch from the event;
- `README.md` and the other docs use the `OWNER/THIS_REPO` placeholder, not the current name;
- `Cargo.toml`'s `repository` field is package metadata, not a download source.

**When moving to another GitHub repository**, change those two defaults (and republish the container
image under the new owner). Nothing in `.github/workflows/` needs editing, because it reads the
repository from the event. `--repo` / `-Repository` and `NEKOTUI_REPOSITORY` override the defaults
for a one-off run without editing the files.

## Stable-publication gates

A successful manual workflow is not, by itself, approval for a public stable release. Before stable
publication the foundation handbook still requires signing/notarization, SBOM/notices,
provenance/attestation, signed `update.json`, native self-check/doctor bundle smoke and literal Xray
target hashes. Those gates are not bypassed by the manual pre-stable workflow. Iteration releases
such as `v0.1.103` are published to exercise the install/update path, not as a stable announcement.

## User install scripts

The scripts live in the repository; a published `latest` GitHub Release supplies the archives. Unix
installation pipes the script from `raw.githubusercontent.com` (the `blob` URL returns HTML and must
not be piped):

```sh
curl -fsSL https://raw.githubusercontent.com/OWNER/REPO/main/scripts/install.sh | sh
# bash is also supported:
curl -fsSL https://raw.githubusercontent.com/OWNER/REPO/main/scripts/install.sh | bash
# or save it first:
curl -fsSL https://raw.githubusercontent.com/OWNER/REPO/main/scripts/install.sh -o /tmp/nekotui-install
sh /tmp/nekotui-install
```

The script resolves `latest` from the `/releases/latest` redirect, then verifies the platform archive
against `checksums.txt` downloaded from the resolved tag. Pass `--version vX.Y.Z` to pin a release; an
upgrade without `--force` stops before downloading when the active version is already that latest
value. It requires `nekotui`, `nekotuid`, `bin/sing-box`, `bin/xray`, `bin/sing-box-lx` and `bin/mieru`
inside the bundle, and installs under the user account. End-user installation never builds Rust
sources; the archives come from `release.yml`.

Windows uses the PowerShell twin:

```powershell
irm https://raw.githubusercontent.com/OWNER/REPO/main/scripts/install.ps1 | iex
```

`install.ps1` has the same repository default and resolves `latest` through the GitHub API. Because
`iex` cannot pass switches, save the script first when using `-Subsystems`, `-Check` or `-Rollback`:

```powershell
irm https://raw.githubusercontent.com/OWNER/REPO/main/scripts/install.ps1 -OutFile install.ps1
.\install.ps1 -Subsystems -Yes
```

### Install tree and upgrades

```
<install_root>/
├── versions/<vX.Y.Z>/        # one complete, immutable release per version
├── current                   # what the stable launchers execute
├── previous                  # what --rollback returns to
└── subsystems/<vX.Y.Z>/      # only when --subsystems ran
```

`<install_root>` is `~/Library/Application Support/NekoTUI/App` on macOS and `~/.local/lib/nekotui`
on Linux; `NEKOTUI_INSTALL_ROOT` overrides it. Launchers go to `~/.local/bin` unless
`NEKOTUI_BIN_DIR` says otherwise, and read `current` on every start, so an upgrade does not rewrite
them and a service definition follows the pointer. The `nekotui` launcher exports the version's
`NEKOTUI_SING_BOX`, `NEKOTUI_XRAY`, `NEKOTUI_SING_BOX_LX` and `NEKOTUI_MIERU`, plus
`NEKOTUI_DAEMON_EXE` for the matching `nekotuid` launcher.

When the launcher directory is not already on `PATH`, the Unix installer adds a marked block to the
shell profile it detects (`~/.zshrc`, `~/.bashrc`/`~/.bash_profile`, `~/.profile` or the fish config)
and asks for a terminal restart; a second install does not duplicate it, and `--uninstall` removes it.
The Windows installer appends the launcher directory to the user `Path` variable and updates the
current process. If the directory is already on `PATH`, no change and no restart instruction are
printed.

The release archive is also usable directly: unpack it and run `./nekotui` (Windows `nekotui.exe`)
from the resulting directory, without installing launchers. The archive carries `start_nekotui` and
`start_nekotui_sticky`; run the sticky variant when the background-service mode and restoring the
last connection after a reboot are wanted (`NEKOTUI_RESTORE=full`).

A reinstall or upgrade without `--force` resolves the latest tag and compares it with `current` before
downloading an archive; `--force` reinstalls the same version.

`--list` prints installed versions and marks `(current)`/`(previous)`. `--rollback` switches to
`previous`; `--rollback-to vX.Y.Z` switches to any installed version. A switch writes `current` and
`previous` atomically, re-registers an existing background service through the stable launcher and
restarts it only if it was running, warning that active connections may drop.

### The database and backups

The catalog is outside the install tree on every platform. Before switching versions the installer
takes a consistent SQLite backup (`sqlite3 .backup`, falling back to a file copy) into
`<data>/installer-backups/catalog-v1-<from>-<UTC>.sqlite3` and keeps the three newest. Linux uses
`${XDG_DATA_HOME:-~/.local/share}/nekotui`, macOS
`~/Library/Application Support/NekoTUI`, Windows `%LOCALAPPDATA%\NekoTUI`, and `NEKOTUI_HOME`
overrides the data root when set.

A rollback does **not** restore a database: it keeps the current one and prints the backup directory,
because a newer release may already have migrated it. If the older release refuses the schema, restore
the matching backup or reinstall the newer release.

Uninstall preserves user configuration and installer backups by default:

```sh
sh /tmp/nekotui-install --uninstall
```

Use `--purge-config` only when the user explicitly wants application data/config/state and backups
removed.

### `--subsystems`

Without the flag only the base NekoTUI install happens; the ecosystem is a second release asset,
`nekotui-subsystems.tar.gz`, and is not downloaded. The **same** installer handles it; there is no
second entry point to keep in sync.

```sh
base=https://raw.githubusercontent.com/OWNER/REPO/main/scripts/install.sh
curl -fsSL "$base" | sh -s -- --subsystems   # prepare Colima/Docker, image, strategies, AdGuard
curl -fsSL "$base" | sh -s -- --check        # report only; changes nothing
```

`--subsystems` downloads and checksum-verifies the bundle into `subsystems/<version>/`, then runs its
`scripts/zapret-ctr.sh` with `NEKOTUI_CTR_BIN` pointing at the installed release. It prepares:

- a container runtime: Colima + Docker through Homebrew on macOS (Docker Desktop is refused because
  it cannot forward at L3); `docker.io`/`docker`/`podman` through the system package manager on Linux,
  with the daemon started and the `docker` group explained; WSL2 + native dockerd on Windows;
- the published `zapret-exit` image, tagged exactly as the release (`vX.Y.Z`) or `latest`;
- the Flowseal strategy catalog, the zapret2 pack and the bobr pack;
- the AdGuard Home image and seed configuration.

It starts no exit and enables no resolver. Preparation and activation are different acts; the TUI
starts them (`ADR-0041`, `ADR-0044`). `--yes` answers Homebrew/package-manager prompts when the script
is piped and has no terminal.

The subsystem scripts receive `NEKOTUI_CTR_HOME`, which defaults to the product's `package` home
(`NEKOTUI_HOME` when set) so the catalog lands where the installed TUI reads it.

### Windows

Windows users run `install.ps1` with PowerShell. It uses `%LOCALAPPDATA%\NekoTUI\App` for versions
and `%LOCALAPPDATA%\NekoTUI\bin` for `.cmd` launchers, verifies the archive with `Get-FileHash`, and
supports `-Check`, `-List`, `-Rollback`, `-RollbackTo`, `-Uninstall`, `-PurgeConfig`, `-Subsystems`
and `-Yes`. Normal installation is unprivileged; TUN authorization remains a runtime concern.
`-Subsystems` installs a native dockerd **inside WSL2** and does not use Docker Desktop. The
subsystem path is passed explicitly to the WSL setup, so the `irm ... | iex` form does not depend on
`$PSScriptRoot` being set.

The Windows path was executed on Windows 11 / PowerShell 5.1 against `v0.1.103`: `-Check`, the
`iex` install form, upgrade, `-List`, `-Rollback`, `-RollbackTo`, `-Uninstall`, the SQLite backup, the
user `Path`, the `NekoTUI\nekotuid` scheduled task and `-Subsystems -Yes` (native WSL2 dockerd, GHCR
image, catalog and AdGuard seed). The installer stops an old daemon when it replaces the files but
never starts one — that belongs to the product. The few steps that need a specific machine (a clean
host without WSL2, `-PurgeConfig`, the remote raw-URL one-liner and a real exit's SOCKS request) are
listed in `docs/iteration_reports/nekotui-rs-iteration-103-report.md`.

## Installer/release smoke

The repository provides network-free installer and release-packaging smokes:

```sh
sh scripts/test-install-sh.sh
sh scripts/test-release-packaging.sh
```

The installer smoke builds a fake local release mirror **for the host platform**, because
`install.sh` derives the asset name from `uname`; it verifies checksums, exercises the documented
`curl | bash` pipeline (the POSIX `curl | sh` form uses the same script), installs a versioned bundle
containing both application binaries and both runtime executables, verifies the stable daemon
launcher contract, refreshes a simulated pre-existing service definition (systemd on Linux,
LaunchAgent on macOS), uninstalls, and confirms user config is preserved.

The release-packaging smoke stages all five platform bundles into a temporary directory — never into
the repository `dist/` — archives them with the same script used by Actions, generates
installer/checksum metadata, validates the baked repository installer sentinel, runs the shared
`scripts/verify-release-bundle.py` content contract, and then installs the generated bundle through
the generated installer from a local `file://` mirror. That last step is the only check that ties the
archive name, the archive's inner directory and the installer's asset resolution together.

PowerShell syntax is parse-checked on a Windows runner by the native platform matrix, and the
install/upgrade/rollback/subsystem sequence has been executed by hand on Windows 11 (iteration 103
follow-up). There is no automated PowerShell install-execution smoke yet.
