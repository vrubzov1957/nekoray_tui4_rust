# NekoTUI Rust — iteration 9 report

**Status: PARTIAL**  
**Date:** 2026-09-07  
**Project id:** `nekotui-rs`  
**Original iteration baseline:** `nekors_v8(1).zip` (`sha256 4a886ae6f67fe1149524f618a03e476e189530ed19ac3c3ca1e4051a52be12fe`)  
**Follow-up baseline:** previous `nekotui-rs-iteration-9-result.zip` (`sha256 2493b081cf36a5a79d6d3ef52f5f603523d92a01cea7683f91a087250a12ee37`)  
**Native feedback input:** `nrs9_test.md` (`sha256 d3119f41a15a7490d29be9e9480ca3e08f4f7eebad1ca9e1802e868d394f6b75`)

`PARTIAL` means the requested follow-up is implemented and the available shell/packaging/dev-launch smokes pass, but this environment still has no `cargo`, `rustc`, `rustfmt` or `just`. The native test run supplied by the user was executed **before** this follow-up and exposed one real `neko-import` regression; its root cause is fixed here, but the post-fix Rust suite cannot be rerun in this container and is therefore **not-run**, not claimed as passed.

The repository's full `scripts/verify-static.py` also remains non-self-contained because the authoritative baseline/current archive contains no `.github/workflows/ci.yml`. That pre-existing baseline defect is recorded under Checks and was not masked by reconstructing unrelated CI files.

## 1. Inputs and roles

- `nekors_v8(1).zip` — original authoritative iteration-9 project baseline.
- Previous `nekotui-rs-iteration-9-result.zip` — authoritative baseline for this **follow-up inside the same iteration**; the already implemented footer/service-engine/test-scheduling changes are preserved.
- `nrs9_test.md` — native test feedback from the user's Rust host. It shows the control/domain tests passing up to `neko-import`, where `source::decode_tests::decodes_utf16be_without_bom_by_nul_pattern` fails.
- Existing handbook and ADRs — architectural constitution. ADR-0007 (per-user daemon), ADR-0017 (direct dev recipe), handbook release layout/current-pointer rules and service ownership rules are the main constraints for this follow-up.

No reference archive was mixed into the code automatically in this follow-up. No dependency was added.

## 2. Iteration-9 functionality retained

The first iteration-9 slice remains intact:

- footer event TTL of 10 seconds, idle key-help/core version, and persistent structured latency/speed test progress;
- separate `Service: installed/not installed` and `Engine: Temporary/Background` controls with explicit disconnect/reconnect handoff;
- install/autostart semantics separated from daemon activation;
- default batch test scheduling plus disabled-by-default bounded `full-parallel-tests` work-conserving mode;
- macOS Background stop uses launchd unload semantics so KeepAlive cannot immediately undo a Temporary selection;
- structured test progress publication is coalesced while keeping row truth and existing ownership boundaries.

This follow-up focuses on the concrete failure discovered during testing: making the daemon artifact and its runtime context correct for **dev**, **release build/package**, and **curl-piped user installation**.

## 3. Root cause of the reported service failure

The visible error was:

`nekotuid executable is not next to the current executable`

The immediate cause was that `just dev` eventually used `cargo run -p nekotui`, which only guarantees the TUI binary is materialized. Service installation, however, resolved the daemon only as a sibling of the running TUI executable. A clean or partially built `target/debug` therefore legitimately had `nekotui` but no `nekotuid`.

Building the daemon sibling alone would only fix half the problem. A service manager starts the daemon outside the developer shell, so a raw `target/debug/nekotuid` would lose the dev-only `NEKOTUI_HOME=target/dev-home` and pinned runtime path. The TUI and daemon could then use different state/runtime locations even though installation appeared successful.

The fix therefore introduces an explicit, validated **stable daemon entrypoint** and makes both dev and installed layouts provide one.

## 4. Follow-up implementation

### 4.1 Daemon path resolution is explicit and validated

`neko-platform` now supports `NEKOTUI_DAEMON_EXE` as the authoritative daemon entrypoint when supplied.

Resolution order:

1. validated explicit `NEKOTUI_DAEMON_EXE`;
2. legacy sibling `nekotuid` / `nekotuid.exe` fallback;
3. actionable `NotFound` error describing both the sibling check and the optional override.

Configured relative paths are made absolute before service registration, and both `default_daemon_exe` and service installation reject paths that are not real files. Unit-level source tests cover explicit-entrypoint priority and sibling fallback.

`nekotuid service install` no longer duplicates install/autostart logic. It delegates to the same `neko_platform::service::perform(ServiceAction::Install)` path used by the application so CLI and TUI cannot silently diverge in daemon resolution or autostart semantics.

### 4.2 `just dev` now materializes a service-capable dev layout

New `scripts/run-dev.sh` is the common dev launcher. `just run`, `just run-embedded`, `just run-daemon`, `just run-remote`, and therefore `just dev`, all use it.

On Linux/macOS it:

1. requires the pinned sing-box produced by the normal `sing-box` recipe;
2. incrementally runs `cargo build -p nekotuid --locked` before the TUI starts;
3. creates an executable stable dev daemon wrapper at `target/nekotui-dev/bin/nekotuid`;
4. the wrapper exports the same `NEKOTUI_HOME=target/dev-home` and pinned sing-box path before executing `target/debug/nekotuid`;
5. exports `NEKOTUI_DAEMON_EXE` to the TUI so service installation records the wrapper, not an accidental sibling;
6. launches the TUI through `cargo run -p nekotui --locked` or the daemon foreground path for `just run-daemon`.

This keeps ADR-0017 intact: `just dev` remains a direct development run rather than a verification gate. It only materializes the runtime prerequisite required by a first-class UI action, and Cargo's incremental build keeps the repeat path cheap.

The important invariant is now: **the TUI and a service started from a dev run use the same dev home and the same pinned runtime path**.

### 4.3 Release/user installation uses a stable daemon launcher

The Unix installer continues to install versioned, prebuilt payloads under the application install root. The release archive must contain all of:

- `nekotui`;
- `nekotuid`;
- `bin/sing-box`;
- `bin/xray`.

End users do **not** compile Rust during `curl | bash` / `curl | sh` installation. `nekotuid` is built by the release pipeline and shipped in the archive.

The generated stable `nekotui` and `nekotuid` launchers now export `NEKOTUI_DAEMON_EXE=<stable bin-dir>/nekotuid`. Therefore a service definition points at the stable launcher, which resolves the current version at execution time, rather than pinning itself to `versions/vX.Y.Z/nekotuid`.

On reinstall/upgrade, if a Unix service definition already existed, the installer re-runs `nekotuid service install` through the **new stable launcher** after the `current` switch. If the service had been running, it is restarted so the active daemon cannot remain on the old version while the TUI points at the new one. The restart can interrupt active proxy/TUN connections and the installer says so explicitly.

On uninstall, the Unix script attempts `nekotuid service uninstall` before deleting the stable launchers/application tree, preventing a service manager from retaining a dead executable path.

The installer also normalizes custom install/bin paths to absolute paths before they can be embedded in service-facing launchers.

### 4.4 Generated `curl | bash` installer metadata bug fixed

The release metadata generator substitutes `@REPOSITORY@` in the Unix/PowerShell installer templates. The previous Unix/PowerShell validation logic also contained that exact literal as the “still unexpanded” sentinel, so global substitution rewrote the sentinel too. A baked installer could then reject the very repository that had just been baked into it.

Both `install.sh` and `install.ps1` now construct the sentinel from split string fragments so release-time substitution changes only the intended repository value. The release-packaging smoke executes a baked installer path to catch this class of regression.

### 4.5 Native test regression from `nrs9_test.md` fixed

The supplied native run reached `neko-import` with 29/30 tests passing and failed only `decodes_utf16be_without_bom_by_nul_pattern`.

Root cause: `likely_utf16()` used floor-divided thresholds such as `pairs / 10`. For the short five-code-unit fixture, that threshold became zero, turning the intended “zero count is less than 10%” check into `0 < 0`, which is false. Valid short BOM-less UTF-16BE was therefore rejected as binary/unsupported text.

The heuristic now compares bounded integer ratios by multiplication instead of floor-dividing thresholds. The existing UTF-16BE regression remains, and a symmetric short UTF-16LE test was added. This patch still requires a native post-fix `cargo test` run on the user's host before the iteration can be marked fully validated.

## 5. Changed / new files in this follow-up

| Path | What / why |
|---|---|
| `CHANGELOG.md` | records iteration-9 service/dev/install follow-up and UTF-16 regression fix |
| `README.md` | documents that `just dev` prepares the daemon/service entrypoint and that user installs use a prebuilt daemon |
| `bins/nekotuid/src/main.rs` | makes CLI `service install` use the same platform action as TUI/service management |
| `crates/neko-import/src/source.rs` | fixes short BOM-less UTF-16 detection and adds the symmetric LE regression |
| `crates/neko-platform/src/service.rs` | adds validated `NEKOTUI_DAEMON_EXE`, sibling fallback, file validation and resolver tests |
| `docs/adr/ADR-0017-dev-recipe-is-direct-run.md` | clarifies that direct dev may incrementally materialize required runtime artifacts without becoming a verification gate |
| `docs/adr/ADR-0018-stable-daemon-entrypoint.md` | records the stable daemon entrypoint decision for dev and versioned installs |
| `docs/architecture/implementation-foundation-handbook-v1.md` | aligns daemon/current-pointer and canonical dev-launch rules with the stable entrypoint |
| `docs/release.md` | documents prebuilt daemon packaging, stable service target, upgrade refresh/restart and `curl | bash` smoke |
| `justfile` | routes run/dev/embedded/daemon/remote recipes through the common service-capable dev launcher |
| `scripts/install.ps1` | fixes the baked repository sentinel; Windows service-layout migration is intentionally deferred to native Windows validation |
| `scripts/install.sh` | stable daemon launcher export, absolute paths, existing-service detection/refresh/restart, unregister-before-uninstall and safe baked-repository sentinel |
| `scripts/run-dev.sh` | new incremental daemon build + Linux/macOS dev service wrapper preserving dev home/runtime context |
| `scripts/test-install-sh.sh` | exercises a local fake release through the documented `curl | bash` pipeline, stable daemon entrypoint, service refresh and uninstall |
| `scripts/test-release-packaging.sh` | asserts `nekotuid` is present in every package and validates the baked installer sentinel |
| `docs/iteration_reports/nekotui-rs-iteration-9-report.md` | this consolidated iteration-9 report |

The result archive remains a full repository snapshot; the table above is the **follow-up diff against the previous iteration-9 result**, not a claim that earlier iteration-9 files were removed.

## 6. Important architectural decisions

1. **Daemon location is a runtime contract, not an executable-layout accident.** `NEKOTUI_DAEMON_EXE` is explicit, validated and absolute before service registration; sibling resolution is only compatibility fallback.
2. **A dev service points at a dev launcher, not merely `target/debug/nekotuid`.** The launcher preserves dev home/runtime environment across the service-manager boundary, preventing UI/daemon split-brain state.
3. **A production service points at a stable launcher, not a version directory.** `current` can switch atomically while the service definition remains stable across upgrades.
4. **User installation never builds Rust.** Release/package jobs build `nekotuid`; `curl | bash` verifies and installs the prebuilt artifact.
5. **Existing installed services are refreshed after an upgrade.** If running, they are restarted after the version pointer switch so binary/API state cannot silently span releases.
6. **Service install logic has one owner.** `nekotuid service install` delegates to the same platform action as the TUI.
7. **Windows is not silently declared equivalent.** The repository keeps packaged sibling behavior there and only fixes the installer sentinel in this follow-up; stable Task Scheduler launcher/update migration needs a native Windows pass.
8. **The parser test failure is fixed at the heuristic, not hidden in the fixture.** Ratio comparison semantics were corrected for short UTF-16 samples and tested symmetrically.

These decisions are recorded in ADR-0018 and the related ADR-0017/handbook updates.

## 7. Checks

| Command / evidence | Status | Result / reason |
|---|---|---|
| user host: `cargo test --workspace --locked` from `nrs9_test.md` | **failed (pre-fix)** | control/domain tests shown in the log pass; `neko-import` is 29/30 with only `decodes_utf16be_without_bom_by_nul_pattern` failing. Root cause patched in this follow-up. |
| post-fix `cargo test --workspace --locked` | **not-run** | `cargo`/`rustc` are not installed in this environment; must be rerun on the user's Rust host |
| `sh -n scripts/install.sh` | **passed** | Unix installer parses |
| `sh -n scripts/run-dev.sh` | **passed** | dev launcher parses |
| `sh -n scripts/test-install-sh.sh` | **passed** | installer smoke script parses |
| `sh -n scripts/test-release-packaging.sh` | **passed** | packaging smoke script parses |
| `sh scripts/test-install-sh.sh` | **passed** | fake release installed through `curl ... | bash`; daemon/runtime payload, stable daemon env, pre-existing service refresh, uninstall and config preservation verified |
| `sh scripts/test-release-packaging.sh` | **passed** | fake target archives include `nekotuid`; checksums/metadata and baked installer sentinel verified |
| focused follow-up source-contract assertions | **passed** | 18/18 assertions passed for explicit daemon resolver, file validation, CLI ownership, run/dev/embedded/daemon/remote launcher wiring/context, Unix installer stability/refresh, Unix + PowerShell baked-repository sentinels, `curl | bash`, package daemon assertion, UTF-16 fix and ADR |
| isolated `scripts/run-dev.sh` smoke with fake Cargo/daemon | **passed** | both TUI and daemon paths received identical `target/dev-home`, pinned sing-box and `target/nekotui-dev/bin/nekotuid` entrypoint |
| `PYTHONDONTWRITEBYTECODE=1 python3 scripts/verify-static.py` | **failed (pre-existing baseline issue)** | TOML/upstream schema/placeholders/shell-string checks pass, then verifier reports no workflow YAML and raises `FileNotFoundError` for missing `.github/workflows/ci.yml` |
| `cargo fmt --all -- --check` | **not-run** | `cargo`/`rustfmt` unavailable in this environment |
| `cargo check --workspace --all-targets --locked` | **not-run** | Rust toolchain unavailable |
| `cargo check --workspace --all-targets --all-features --locked` | **not-run** | Rust toolchain unavailable; still required for `full-parallel-tests` |
| `cargo test --workspace --all-features --locked` | **not-run** | Rust toolchain unavailable |
| `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings` | **not-run** | Rust toolchain unavailable |
| `just verify-fast` / `just verify` | **not-run** | `just` and Rust toolchain unavailable |
| real systemd-user / launchd / Task Scheduler service transition | **not-run** | this container cannot exercise the user's login service-manager session |

Explicit tool availability in this environment: `cargo: NOT FOUND`, `rustc: NOT FOUND`, `rustfmt: NOT FOUND`, `just: NOT FOUND`.

## 8. Exact build / dev / test commands

### Normal developer path

A clean developer should use the repository recipe rather than raw `cargo run -p nekotui` when service controls are expected to work:

```sh
just dev
```

`just dev` now resolves to the service-capable path and will incrementally build `nekotuid` itself after the pinned sing-box recipe has prepared the runtime. Equivalent explicit recipes:

```sh
just run
just run-embedded
just run-daemon
just run-remote
```

To force the clean-tree scenario that originally failed:

```sh
cargo clean
just dev
```

Expected dev artifacts on Linux/macOS after startup:

```text
target/debug/nekotuid
target/nekotui-dev/bin/nekotuid
target/dev-home/
```

The second path is the service-facing dev entrypoint.

### Native regression checks required after this follow-up

Run the exact previously failing case first:

```sh
cargo test -p neko-import --locked source::decode_tests::decodes_utf16be_without_bom_by_nul_pattern
cargo test -p neko-import --locked source::decode_tests::decodes_short_utf16le_without_bom_by_nul_pattern
```

Then the normal gates:

```sh
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo check --workspace --all-targets --all-features --locked
cargo test --workspace --locked
cargo test --workspace --all-features --locked
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
```

Repository recipes where the environment has the required tools:

```sh
just verify-fast
just verify
```

### Build/package path

Normal debug build builds the whole workspace, including both application binaries:

```sh
just build
```

Release/package path:

```sh
just build-release
just package
```

`just package` performs a workspace release build and the package smoke/assertions require `nekotuid` in the produced release layout. End-user installers consume that prebuilt daemon; they do not invoke Cargo.

## 9. User installer / upgrade behavior

For a published generated installer:

```sh
curl -fsSL https://github.com/OWNER/REPO/releases/latest/download/install | bash
```

POSIX `sh` remains supported as documented:

```sh
curl -fsSL https://github.com/OWNER/REPO/releases/latest/download/install | sh
```

After install, both stable commands should exist:

```sh
command -v nekotui
command -v nekotuid
nekotui doctor
```

On first service installation from the TUI, the service definition should target the stable `nekotuid` launcher in the configured bin directory, not `.../versions/vX.Y.Z/nekotuid`.

On Linux inspect with:

```sh
systemctl --user cat nekotuid.service
systemctl --user status nekotuid.service
```

On macOS inspect with:

```sh
plutil -p "$HOME/Library/LaunchAgents/app.nekotui.nekotuid.plist"
launchctl print "gui/$(id -u)/app.nekotui.nekotuid"
```

During an upgrade, an already installed service is refreshed after the current-version switch. A service that was running is restarted intentionally so the active daemon matches the installed release.

## 10. Manual verification checklist for the reported bug

1. On a Rust-equipped Linux/macOS host, optionally `cargo clean`, then run `just dev`.
2. In the TUI press the Service control while it says `Service: not installed`.
3. Verify there is **no** `nekotuid executable is not next to the current executable` error.
4. Inspect the service definition. In a dev run its program must resolve to `<repo>/target/nekotui-dev/bin/nekotuid`, not only `<repo>/target/debug/nekotuid`.
5. Switch `Engine: Temporary` → `Engine: Background`, accept the disconnect/reconnect warning, and reconnect. Verify the Background daemon sees the same dev configuration/state as Temporary mode.
6. Switch back to Temporary and verify the service remains installed while the daemon is stopped for the current handoff, matching iteration-9 semantics.
7. Run the two focused UTF-16 tests, then `cargo test --workspace --locked`.
8. Build a release bundle and run `sh scripts/test-install-sh.sh` and `sh scripts/test-release-packaging.sh`.
9. For an actual generated release installer, install with `curl | bash`, install the service, and inspect that the service program points at the stable user launcher. Upgrade to a newer version and confirm the service definition is refreshed and a previously running daemon restarts on the new version.
10. Before deleting/moving a repo used for dev service testing, uninstall that dev service; its stable dev launcher intentionally lives under that repository's `target/` tree.

## 11. Known limitations

- The post-fix Rust suite has not been executed in this container. The single failing native test from the user's log has a source-level root-cause fix, but only the user's Rust host can close that validation gap.
- Windows `install.ps1` received the baked-repository sentinel fix, but this follow-up does not migrate Task Scheduler to the same stable launcher/current-pointer contract used on Unix. That needs a native Windows service/install/update test rather than an unverified cross-platform rewrite.
- On Windows/MSYS dev, `scripts/run-dev.sh` currently falls back to the built `target/debug/nekotuid.exe`; Linux/macOS are the paths that preserve the full isolated dev environment through a wrapper. Native Windows dev-service parity remains follow-up work.
- A dev-installed service points into `<repo>/target/nekotui-dev`. Running `cargo clean`, deleting `target`, or moving the repository while that service is still installed will invalidate the dev service program path. This is deliberate for a development-only service; uninstall it before cleaning/moving the repo.
- A same-version reinstall without `--force` follows the existing early-exit behavior and therefore does not act as a generic legacy-service repair command. Published upgrades naturally change version; use `--force` when intentionally repairing the same version.
- Refreshing a **running** installed service during a user upgrade restarts it and may interrupt active proxy/TUN connections. This is intentional to avoid old-daemon/new-UI version skew.
- The baseline/current archive still lacks `.github/workflows/ci.yml`, so `scripts/verify-static.py` cannot complete. This was not reconstructed from prose in an unrelated service/build follow-up.
- The previously documented iteration-9 limitations still apply: real multi-platform engine handoff needs native smoke coverage, live connection migration is intentionally absent, and handbook §11.9 DB-write batching remains future work.

## 12. Important next iteration work

1. On the user's Rust host, rerun the focused UTF-16 tests and full default/all-features Cargo gates; do not mark iteration 9 SUCCESS until they pass.
2. Exercise the new `just dev` Service install and Temporary ↔ Background handoff on macOS and Linux from a clean `target/` tree.
3. Add native Windows coverage before extending the stable daemon-launcher/current-pointer pattern to Task Scheduler and Windows dev service mode.
4. Add service-manager fixture/abstraction tests for generated program paths and upgrade refresh behavior where practical.
5. Repair the repository packaging/baseline process so `.github/workflows` is retained and `scripts/verify-static.py` becomes self-contained again.
6. Continue handbook §11.9 DB/result-write batching only after the service/build/install path is natively green; avoid mixing a larger persistence refactor into this follow-up.
