# Manual pre-stable release and installer workflow

Iteration 8 intentionally keeps **all GitHub Actions manual-only**. The repository can build and
assemble release assets, but it does not create/publish a GitHub Release automatically yet.

## Runtime dependency supply chain

Two external runtime executables are staged by `xtask`:

- sing-box `1.13.21` from `SagerNet/sing-box`; every supported target has a literal SHA-256 in
  `upstream/sing-box.toml`;
- Xray `26.3.27` from `XTLS/Xray-core`; target asset names match the Go reference. During the current
  pre-stable integration, `xtask` checks the downloaded archive against the SHA-256 `digest` from the
  exact tagged GitHub release API. The empty `sha256` fields in `upstream/xray.toml` are an explicit
  stable-release blocker: copy reviewed literal hashes there before calling Xray a stable pinned
  dependency.

Developer recipes:

```sh
just sing-box
just xray
just upstreams
just upstream-check
just xray-check
```

`just setup` runs `just upstreams`. `xtask package` always stages both `bin/sing-box` and `bin/xray`.
Iteration 10 now consumes Xray as a deterministic auxiliary sidecar for the canonical Xray-only
semantics that Rust currently preserves. sing-box remains the default and still owns the public
SOCKS/TUN/routing/accounting plane. ADR-0015 records the deliberately incomplete boundary:
XHTTP/splitHTTP, FinalMask/mKCP canonical preservation and Xray-backed AUX are not enabled by a
runtime-error fallback and remain fail-closed until their typed migration is implemented.

## Local release preflight

On a machine with Rust 1.98.1 and `just`:

```sh
just verify
just build-release
just package
```

For an explicit native target:

```sh
just package-target x86_64-apple-darwin
```

The package stage verifies the exact external runtime artifact before copying it into `dist/`.

## Manual GitHub Actions build

> Iteration-9 baseline note: the authoritative/current archive does not contain `.github/workflows/*`.
> The workflow contract below remains the intended release design, but it is not runnable from this
> snapshot until those files are restored from an authoritative source. Use the local preflight/package
> commands above in the meantime; do not reconstruct CI from prose during an unrelated release.

Open **Actions -> Release build (manual) -> Run workflow** and enter the exact workspace version,
for example `v0.1.2`. Equivalent GitHub CLI invocation:

```sh
gh workflow run release.yml -f version=v0.1.2
```

The workflow does not publish a release. It performs:

1. request/version validation;
2. static verifier + installer smoke;
3. fmt/check/test/clippy plus pinned `cargo-deny 0.20.2` native preflight;
4. native builds for Linux amd64/arm64, macOS amd64/arm64 and Windows amd64; Linux runs inside an Ubuntu 20.04 build container so release binaries stay on the handbook's glibc 2.31 baseline;
5. verified sing-box + Xray staging through `xtask package`;
6. stable archive naming (`nekotui-linux-amd64.tar.gz`, etc.);
7. assembly of `version.txt`, `checksums.txt`, Unix `install`/`install.sh` and Windows `install.ps1`;
8. upload of a single `release-bundle-vX.Y.Z` workflow artifact.

Every third-party GitHub Action is pinned to a full commit SHA. The workflow has `contents: read` and
contains no release-write credentials.

## Manual publication

After all native jobs and manual smoke checks pass, a maintainer may create a GitHub **draft** release
for the same `vX.Y.Z` and upload every file from `release-bundle-vX.Y.Z`. Do not upload only a subset
of target archives as a stable release.

Before public stable publication, the foundation handbook still requires signing/notarization,
SBOM/notices, provenance/attestation, signed `update.json`, native self-check/doctor bundle smoke and
literal Xray target hashes. Those gates are not bypassed by this manual pre-stable workflow.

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

The installer smoke builds a fake local release mirror, verifies checksums, exercises the documented `curl | bash`
pipeline (the POSIX `curl | sh` form uses the same script), installs a versioned bundle containing both application binaries and both runtime executables, verifies the
stable daemon launcher contract, refreshes a simulated pre-existing service definition, uninstalls, and confirms user
config is preserved. The release-packaging smoke stages all five fake target bundles, asserts each archive contains
`nekotuid`, archives them with the same script used by Actions, generates installer/checksum metadata, validates the
baked repository installer sentinel, and cleans its artifacts. PowerShell syntax/install smoke must run on a Windows
native runner before stable publication.
