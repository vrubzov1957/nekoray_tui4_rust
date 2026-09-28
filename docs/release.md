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

- sing-box `1.13.21` from `SagerNet/sing-box`; every supported target has a literal SHA-256 in
  `upstream/sing-box.toml`;
- Xray `26.3.27` from `XTLS/Xray-core`; target asset names match the Go reference. During the current
  pre-stable integration, `xtask` checks the downloaded archive against the SHA-256 `digest` from the
  exact tagged GitHub release API. The empty `sha256` fields in `upstream/xray.toml` are an explicit
  stable-release blocker: copy reviewed literal hashes there before calling Xray a stable pinned
  dependency.

Optional, and deliberately absent from every bundle:

- zapret `72.13` from `bol-van/zapret` (Linux `nfqws`, Windows `winws` + WinDivert + Cygwin), pinned in
  `upstream/zapret.toml`;
- zapret-for-mac `0.2.0` from `naladwepo/zapret-for-mac` (macOS `zapretd` + `zaprctl`), pinned in
  `upstream/zapret-for-mac.toml`.

Neither is redistributed: the licence position (bol-van's repository ships no LICENSE file) is
recorded in `THIRD_PARTY_NOTICES` and ADR-0031, and the user-facing fetch is
`scripts/install-zapret.sh` / `install-zapret.ps1`, published as a release asset. `xtask package`
stages neither engine, so a bundle cannot carry one by accident. The Flowseal strategy corpus is
committed test data under `fixtures/zapret/` and is not part of any bundle either.

Developer recipes:

```sh
just sing-box
just xray
just upstreams
just upstream-check

just zapret-dev-engines     # this host's engine only
just zapret-dev-setup       # fetch it, import the corpus, report what the product makes of it
just zapret-dev-status      # engine availability and version; macOS daemon state
just zapret-dev-run         # run the TUI with the engine wired
just zapret-dev-teardown    # remove the fetched engines
```

Every environment-scoped zapret recipe names its environment as its second segment: `zapret-dev-*`
acts on the `target/dev-home` sandbox and the `target/nekotui-tools` engine overrides, while
`zapret-pkg-*` acts on the staged bundle in `dist/<platform>` through `scripts/run-package.sh`. So
`just --list | grep zapret-dev` and `grep zapret-pkg` each print a complete surface, and no recipe
has to be guessed at (ADR-0038).

`just setup` runs `just upstreams` and deliberately does not fetch an engine; it prints the hint
instead. `xtask package` always stages both `bin/sing-box` and `bin/xray`
into `dist/<platform>/`, and refuses to archive a bundle that is missing either of them.
The current codebase consumes Xray as a deterministic auxiliary sidecar for the canonical Xray-only
semantics that Rust currently preserves. sing-box remains the default and still owns the public
SOCKS/TUN/routing/accounting plane. ADR-0015 records the deliberately incomplete boundary:
XHTTP/splitHTTP, FinalMask/mKCP canonical preservation and Xray-backed AUX are not enabled by a
runtime-error fallback and remain fail-closed until their typed migration is implemented.

## Local release preflight

On a machine with Rust 1.98.1 and `just`:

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
├── bin/sing-box
├── bin/xray
├── README.md
└── THIRD_PARTY_NOTICES
```

Windows additionally carries `nekotui-win-helper.exe`. The workspace version is not part of the
directory name; it lives in `dist/version.txt` once release metadata is generated.

`just run-package` starts that staged bundle exactly as an installed release would run: the binaries
come from `dist/` instead of `target/debug/`, and the catalog, configuration and logs live in the
platform's own application directories (`~/Library/Application Support/NekoTUI` and
`~/Library/Logs/NekoTUI` on macOS, the `$XDG_*` triple on Linux, `%APPDATA%\NekoTUI` and
`%LOCALAPPDATA%\NekoTUI` on Windows). Nothing is written into the build tree, so the state survives
`rm -rf target`; `just dev` keeps its disposable `target/dev-home` sandbox instead. It selects no
backend: the application prefers a compatible running daemon and otherwise owns the runtime in
embedded mode, and the in-engine switch moves between the two. `just run-package doctor` runs the
packaged non-interactive self-check.

A staged bundle starts with an **empty catalog**: `just zapret-dev-import` writes the `target/dev-home`
sandbox that this run deliberately does not read, so a first `just run-package` reports
`catalog empty` and `z` shows no strategies. One command fills in both halves — the engine and the
catalog:

```sh
just package           # stage the bundle (no raw-tier engine — ADR-0031)
just zapret-pkg-setup  # stage the engine AND import the corpus, then report
```

The bundle carries no raw-tier engine by design: `package` stages `sing-box` and `xray` only, and
ADR-0031 keeps the engine out of release archives, so `just zapret-pkg-engines` copies the fetched
bytes into `dist/<platform>/bin/`. The strategies arrive with them because they are already on disk
in `fixtures/zapret` — an engine that resolves but has an empty catalog reads as a broken raw tier,
so requiring a third command would be ceremony. `just zapret-pkg-import` and `just zapret-pkg-status`
stay available alone, and all of them run through `scripts/run-package.sh`, so they and the TUI agree
on which home counts. `scripts/archive-release.py` refuses to archive a bundle that still holds the
engine bytes. *Step 2* of `docs/zapret-dev-runbook.md` covers all of it.

`run-package` itself requires none of this. A bundle without the engine is complete and runs exactly
as an installed release does; `run-package` prints one line naming `just zapret-pkg-setup` when it
notices the engine is absent, so the missing half is a signpost rather than a dead end.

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

The repository contains four manual-only workflows:

- **CI verification (manual)**: static architecture checks, rustfmt, workspace check/tests,
  parser/store/API-control/TUI test lanes, Clippy, rustdoc, pinned `cargo-deny 0.20.2`, installer
  smoke and release-packaging smoke;
- **Native platform matrix (manual)**: native build/test/check on Linux amd64/arm64, macOS
  Intel/Apple Silicon and Windows amd64, plus a PowerShell parse check of the installer and
  packaging scripts on the Windows runner;
- **Extended verification (manual)**: upstream runtime-manifest verification, dependency policy,
  the 100k-row TUI performance fixture and installer/package smokes;
- **Release build (manual)**: full preflight, five native release packages, verified sing-box +
  Xray staging into `dist/<platform>/`, stable archives, checksums/installers, assembled-bundle
  verification and one aggregate release bundle.

All external GitHub Actions used by these workflows are pinned to full commit SHAs. Normal jobs
have `contents: read`; only the explicitly requested draft-publication job receives
`contents: write`.

To build a release bundle, open **Actions -> Release build (manual) -> Run workflow** and enter the
exact workspace version, for example `v0.1.2`. Equivalent GitHub CLI invocation:

```sh
gh workflow run release.yml -f version=v0.1.2 -f publish_draft=false
```

The default (`publish_draft=false`) only produces workflow artifacts. It performs:

1. requested/workspace version validation;
2. static verifier + full Rust preflight + pinned `cargo-deny` + release-packaging smoke;
3. native builds for Linux amd64/arm64, macOS amd64/arm64 and Windows amd64;
4. Linux release builds inside Ubuntu 20.04 containers to retain the handbook glibc 2.31 baseline;
5. verified sing-box + Xray staging through `xtask package` into `dist/<platform>/`;
6. stable archive naming (`nekotui-linux-amd64.tar.gz`, etc.) from the staged platform directory;
7. assembly of `version.txt`, `checksums.txt`, Unix `install`/`install.sh` and Windows
   `install.ps1`;
8. validation of the assembled bundle with `scripts/verify-release-bundle.py` — one top-level
   `nekotui-<platform>` directory per archive, the required members inside it, and a `checksums.txt`
   that covers exactly the published assets with matching digests;
9. upload of a single `release-bundle-vX.Y.Z` workflow artifact.

Release binaries are compiled with `NEKOTUI_GIT_COMMIT`, `NEKOTUI_DISTRIBUTION` and a per-job
`NEKOTUI_BUILD_DATE_UTC`, which `crates/neko-domain/src/build_meta.rs` bakes in at compile time, so a
downloaded artifact can report its real provenance instead of `unknown`/`dev`.

Setting the manual input `publish_draft=true` adds one final, explicitly privileged job that creates
or updates a **draft** GitHub Release and uploads the complete bundle. There is still no automatic
tag-triggered publication and no workflow publishes a non-draft release.

## Stable-publication gates

A successful manual workflow is not, by itself, approval for a public stable release. Before stable
publication the foundation handbook still requires signing/notarization, SBOM/notices,
provenance/attestation, signed `update.json`, native self-check/doctor bundle smoke and literal Xray
target hashes. Those gates are not bypassed by the manual pre-stable workflow.

## User install scripts

Once the generated installer assets are attached to a release, Unix installation can use the baked
repository script:

Either pipe the baked installer directly or save it first:

```sh
curl -fsSL https://github.com/OWNER/REPO/releases/latest/download/install | sh
# bash is also supported:
curl -fsSL https://github.com/OWNER/REPO/releases/latest/download/install | bash
# or save it first:
curl -fsSL https://github.com/OWNER/REPO/releases/latest/download/install -o /tmp/nekotui-install
sh /tmp/nekotui-install
```

A specific release can be selected with `--version vX.Y.Z`. The script verifies the platform archive
against `checksums.txt`, requires `nekotui`, `nekotuid`, sing-box and Xray inside the bundle, installs under the user
account (`~/.local/lib/nekotui` on Linux; Application Support on macOS), and creates launchers in
`~/.local/bin` unless overridden by environment variables. The Unix `nekotui` launcher exports a stable daemon
entrypoint (`NEKOTUI_DAEMON_EXE`) that resolves through the `nekotuid` launcher/current pointer instead of pinning
a service definition to one version directory. If a service definition already exists during reinstall/upgrade, the
installer refreshes it through the new launcher; if it was running, it is restarted after the version switch so the
active daemon cannot silently remain on the previous release. End-user installation never builds Rust sources.

Windows users download `install.ps1` and run it with PowerShell. It uses `%LOCALAPPDATA%`, verifies the
archive with `Get-FileHash`, and creates stable `.cmd` launchers. Normal installation is unprivileged;
TUN authorization remains a runtime concern.

Uninstall preserves user configuration by default:

```sh
sh /tmp/nekotui-install --uninstall
```

Use `--purge-config` only when the user explicitly wants application data/config/state removed.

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

PowerShell syntax is parse-checked on a Windows runner by the native platform matrix.
PowerShell install-execution smoke must still run on a Windows native runner before stable
publication.
