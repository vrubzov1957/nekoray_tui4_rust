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

- sing-box `1.14.3` from `SagerNet/sing-box`; every supported target has a literal SHA-256 in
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
├── nekotui-helper
├── start_nekotui.sh              # runs the bundle beside it
├── start_nekotui_sticky.sh       # the same, with the restore policy set
├── bin/sing-box
├── bin/xray
├── bin/usque
├── README.md
└── THIRD_PARTY_NOTICES
```

Windows additionally carries `nekotui-win-helper.exe` and `nekotuid-background.exe`, and its launch
pair is `start_nekotui.cmd` / `start_nekotui_sticky.cmd` instead of the two `.sh` files — a batch file needs no
execution policy and no POSIX shell, which a stock Windows host has neither of. The workspace version
is not part of the directory name; it lives in `dist/version.txt` once release metadata is generated.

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
arguments it was given. It sets **no** engine path: the product resolves `bin/sing-box`, `bin/xray` and
`bin/usque` beside itself and prefers them over the environment (`ADR-0018`), so a launcher that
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

The repository contains four manual-only workflows:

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
  Xray staging into `dist/<platform>/`, stable archives, checksums/installers, assembled-bundle
  verification and one aggregate release bundle.

All external GitHub Actions used by these workflows are pinned to full commit SHAs. Normal jobs
have `contents: read`; only the explicitly requested draft-publication job receives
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
