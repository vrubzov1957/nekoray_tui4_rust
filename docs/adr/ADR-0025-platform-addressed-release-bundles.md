# ADR-0025: Platform-addressed release bundles and the packaged run path

Status: Accepted  
Date: 2026-09-21

## Context

`xtask package` staged a bundle into `dist/nekotui-<version>-<target>`, while the published archive,
both installers and `docs/release.md` all addressed a bundle as `nekotui-<platform>` (for example
`darwin-arm64`). One artifact therefore had three names — the Rust triple, the version-qualified
staging directory, and the platform label — and only `scripts/archive-release.py` knew how to get
from one to the next. The staged directory was not runnable, not addressable by hand, and not
comparable with what users actually download.

Three further defects followed from that shape:

- release binaries were compiled without `NEKOTUI_GIT_COMMIT`, `NEKOTUI_BUILD_DATE_UTC` and
  `NEKOTUI_DISTRIBUTION`, which `crates/neko-domain/src/build_meta.rs` reads through `option_env!`;
  a downloaded artifact would have reported `git_commit: unknown` and `distribution: dev`;
- `scripts/test-install-sh.sh` hardcoded `linux-amd64` while `install.sh` derives the asset name
  from `uname`, so the installer smoke could not run on a macOS developer machine at all;
- `scripts/test-release-packaging.sh` staged its fake bundles directly into the repository `dist/`
  and deleted them on exit, which destroyed a real local package produced by `just package`.

There was also no way to run a packaged bundle locally: `just dev` always rebuilt and ran
`target/debug`, so the release artifact was only ever exercised by end users.

## Decision

1. `xtask package` stages into `dist/<platform>/`, where `<platform>` is one of `linux-amd64`,
   `linux-arm64`, `darwin-amd64`, `darwin-arm64`, `windows-amd64`. The workspace version travels
   separately in `dist/version.txt`, which is how the archive and the installer already treated it.
   `PLATFORM_TARGETS` in `tools/xtask/src/main.rs` is the source of truth; `PLATFORMS` in
   `scripts/archive-release.py` mirrors it and `scripts/verify-static.py` fails when they disagree.
2. The staged bundle is the runnable unit and carries `nekotui`, `nekotuid`, the Windows TUN helper
   on Windows, the digest-verified sing-box and Xray pair under `bin/`, and the notices. The same
   content contract is enforced twice: `archive-release.py` refuses to archive an incomplete
   staging directory, and `scripts/verify-release-bundle.py` validates the assembled bundle in the
   release workflow's assembly job.
3. `just package` stages for the host; `just package-macos`, `package-linux` and `package-windows`
   are host-OS-guarded aliases; `just package-target <triple>` remains the explicit cross-target
   entry point. All four go through `scripts/package.sh`.
4. `just run-package` launches the staged bundle for the host through `scripts/run-package.sh`. It
   selects no backend: `nekotui` started without flags prefers a compatible running daemon
   discovered through `NEKOTUI_HOME/daemon.json` and otherwise owns the runtime in embedded mode,
   and the in-app Engine switch performs the transition. There is deliberately no external
   daemon/embedded flag, because that switch already lives in the application. The packaged run
   originally used its own `target/package-home`, with ADR-0018's stable launcher recreated under
   `target/nekotui-package/bin/`; **ADR-0026 supersedes that half of this decision**, because state
   under `target/` did not survive a build-tree removal. The packaged run now clears `NEKOTUI_HOME`
   and `NEKOTUI_DAEMON_EXE` and uses the platform application directories.
5. Windows: the `just` recipes run through `sh` exactly as `just dev` already requires (Git Bash /
   MSYS). `scripts/package.ps1` and `scripts/run-package.ps1` are native entry points for hosts
   without `sh`, and the native platform matrix parse-checks every PowerShell script on a Windows
   runner, because none of them can be executed on the maintainer machines.
6. `scripts/test-release-packaging.sh` stages into a temporary dist directory, verifies the
   generated archives with the shared bundle verifier, and then installs the generated bundle
   through the generated installer from a local `file://` mirror. Packaging and installer can no
   longer drift apart without the smoke failing, and a real `dist/` is never touched.
7. The release workflow sets `NEKOTUI_GIT_COMMIT`, `NEKOTUI_DISTRIBUTION` and a per-job
   `NEKOTUI_BUILD_DATE_UTC` before building, so release artifacts carry real provenance.
8. `scripts/test-install-sh.sh` builds its mirror for the host platform and simulates the platform's
   own service definition, so the installer smoke runs on macOS and Linux.

## Consequences

`dist/<platform>/` is directly runnable with `just run-package` and is byte-for-byte the layout the
published archive expands to, so the packaged path is exercised locally instead of only in
production. The platform table is duplicated in exactly two places and guarded by a static check
rather than by discipline.

`dist/` is a build output and is now ignored by Git; the staging directory no longer embeds the
workspace version, so the release version has a single home in `dist/version.txt`.

Windows still keeps the packaged sibling-executable contract for the background service and
`install.ps1` does not yet refresh a pre-existing Task Scheduler entry on upgrade; per ADR-0018 that
migration needs native Windows validation, which is now partly covered by the PowerShell parse check
but not by an execution smoke.
