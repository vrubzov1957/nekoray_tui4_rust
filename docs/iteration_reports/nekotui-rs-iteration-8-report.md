# NekoTUI Rust — iteration 8 report

**Status: PARTIAL**  
**Date:** 2026-09-06  
**Project id:** `nekotui-rs`  
**Authoritative current baseline:** `nekotui-rs-iteration-7-result.zip` (`sha256 ef638f82bd30de1edf3bb0f4b27d813754f6be4057cdd5988eb1b473559ce5f7`)  

`PARTIAL` means the requested source changes are present and the non-Rust checks available in this artifact environment pass, but this environment has no Rust/Cargo toolchain, PowerShell, sing-box/Xray runtime, macOS TUN, or GitHub Actions runner. Native compilation/tests and the actual privileged TUN path therefore remain **not-run**, not “passed”. Xray download/package support is implemented; ADR-0015 runtime backend classification/sidecar is intentionally still pending rather than faked.

## 0. Iteration-8 follow-up: sing-box bootstrap on older Intel macOS

After the first iteration-8 native run, `just run` reached `xtask sing-box`, downloaded sing-box 1.13.21 successfully, and then failed at the downloaded binary's `sing-box version` smoke with only the generic message `downloaded sing-box version check failed`.

The bootstrap path was tightened in-place, without opening iteration 9:

- for a **local** `x86_64-apple-darwin` fetch, `xtask` now reads `sw_vers -productVersion`; on macOS 10.x/11 it selects sing-box's upstream `darwin-amd64-legacy-macos-10.13` compatibility asset;
- macOS 12+ and explicit `--target x86_64-apple-darwin` release/cross-target requests keep the normal Darwin amd64 asset; this avoids silently changing release feature/tag parity merely because a package command happened to run on an old developer Mac;
- `upstream/sing-box.toml` now contains the reviewed legacy v1.13.21 asset URL and SHA-256;
- the tool cache stamp now contains **version + requested target + concrete asset target**, so an already cached normal Darwin binary cannot be reused after compatibility selection changes;
- a failed native `version` smoke now reports exit status plus bounded stdout/stderr instead of hiding the actual loader/runtime error;
- pure selector unit tests cover macOS 10/11 compatibility selection, macOS 12+ normal selection and explicit-target normal selection;
- the bootstrap static verifier now guards the compatibility asset, selector, cache identity and diagnostic error path.

This follows the upstream compatibility split rather than inventing our own rebuilt binary. Go 1.25 requires macOS 12+, while sing-box's Darwin build pipeline provides a dedicated amd64 legacy macOS 10.13 artifact for older Intel systems.

Primary-source check used for this follow-up:

- https://go.dev/doc/go1.25 (Darwin support floor);
- https://github.com/SagerNet/sing-box/releases/tag/v1.13.21 and the upstream sing-box Darwin build workflow/artifact naming.

### 0.1 Second follow-up: TOML legacy-target parse failure

The next native `just run` did not reach download/version validation. `xtask` failed while deserializing `upstream/sing-box.toml` with `missing field url` at the legacy target header. Root cause: the header was written as `[target.x86_64-apple-darwin-legacy-macos-10.13]`. In TOML, the dot in `10.13` separates dotted-key path segments, so the parser produced a parent target `x86_64-apple-darwin-legacy-macos-10` containing a nested `13` table. Serde then correctly reported that the parent was not a `Target` because it had no direct `url`.

The in-place iteration-8 hotfix now:

- quotes the complete compatibility target segment as `[target."x86_64-apple-darwin-legacy-macos-10.13"]`, so it deserializes as one flat target key;
- keeps the same generic `fetch_upstream` path used successfully by Xray — the downloader/checksum/extraction logic was not the failing component;
- adds a schema-level static check for both `upstream/sing-box.toml` and `upstream/xray.toml`, including required target fields and a specific assertion that the legacy macOS key is flat;
- adds an `xtask` unit regression that deserializes both embedded manifests and resolves the legacy sing-box target;
- updates README/CHANGELOG so maintainers do not accidentally reintroduce an unquoted dotted compatibility key.

This exact upstream tag remains an immutable GitHub release (`v1.13.21`). The legacy asset URL used by the manifest resolves through GitHub's release-asset endpoint; direct artifact download/checksum execution is still not possible from this container because outbound DNS is disabled.

### 0.2 Third follow-up: authoritative two-level speed verdicts and non-destructive GeoIP

The next native test exposed a state-flow bug in the iteration-7/8 confidence model: speed testing reused relaxed latency as availability evidence. A node that had previously become blue `Reachable` could therefore remain blue even when the current speed data path failed. The Go reference also showed that speed modes collect exit GeoIP through the tested proxy and preserve older Geo when a later lookup/test fails. Throne's simple-download path was used as the permissive data-path reference rather than treating latency alone as speed reachability.

This in-place iteration-8 follow-up now:

- treats the **current speed test as authoritative** for the row's current `test_status`; if both the bounded quick-download tier and the full throughput tier fail, the persisted status becomes `Unavailable` regardless of older blue/green latency evidence;
- requires real payload for the relaxed speed tier: request up to 256 KiB and require at least 64 KiB of response data, with an 8 s permissive timeout and Cloudflare/CacheFly targets; quick data-path success with strict failure is blue `Reachable`;
- keeps the existing full download/upload session as strict evidence; any successful strict throughput result is green `Available`; strict latency remains best-effort metadata and does not gate throughput;
- starts GeoIP lookup concurrently with speed through the **same disposable proxied HTTP client** and races several providers (`ip-api`, `ipapi.co`, `ipwho.is`, Cloudflare trace), preferring country+city and accepting country-only fallback;
- stores Geo only when a valid new country observation exists. A speed failure, latency failure, Geo timeout/provider error, cancellation restore, import refresh or other result without new Geo leaves the previous country/city untouched;
- persists the final speed verdict, optional latency/speed values and successful Geo in one DB/event patch, removing the old transient latency-status write that could race the speed verdict;
- renders Geo like the Go reference as `name [CC, City]` / `name [CC]` at presentation time, without mutating the canonical stored server name;
- adds store/TUI/runtime regression coverage and structural guards for the exact "old blue -> current speed unavailable" and "failed test must not erase Geo" cases.

The current Rust schema already has canonical `geo_country_code` and `geo_city`, so this follow-up reuses those fields and does not introduce a migration. Go's additional exit-IP/ASN/provider-confidence fields remain outside this narrow fix.

## 1. Inputs, roles and repository assessment

The inputs were kept in separate roles; reference trees were not merged into Rust code.

- `nekotui-rs-iteration-7-result.zip` — **authoritative current baseline** for this iteration, because the user requested the next iteration from the saved current result.
- `nekors_v6.zip` (`sha256 f1db97d35624c63225411745f4abc2b60607dd12304cf503979ecd905374e977`) — **historical baseline snapshot**, used only to understand lineage.
- `nekotui_go_v162.zip` (`sha256 20a012ea69e958c2070eab29c2850f7731ea268e68361bcd8d9e6ed4884a7845`) — **behavior/reference implementation**, especially TUN, Xray packaging/runtime direction and file logging.
- `throne_124.zip` (`sha256 b67ddee9a57fecc3869c7a4174bca74a256d558b654e160fbef19c12f57b5ad3`) — **network/TUN reference**, not a source-code donor.
- `nekotui.png` / `nekors5.png` — **visual references** only.
- `docs/architecture/implementation-foundation-handbook-v1.md` and repository ADRs — **architectural constitution**.

The repository remains a Rust 2024 Cargo workspace with bounded domain/store/import/runtime/platform/control/api/tui layers, `nekotui` and `nekotuid` front ends, a Windows helper, and `xtask`. The iteration preserves the existing high-volume list architecture: compact summaries, SQLite actor, bounded queues and visible-row Ratatui rendering.

## 2. What was implemented

### 2.1 Xray download/verification/package recipe

`xtask` now treats Xray as a first-class reviewed external runtime artifact beside sing-box:

- new `xtask xray [--target ...]` command;
- new `upstream/xray.toml` with Xray `26.3.27`, the same five target asset names used by the Go reference, source/license metadata and archive member names;
- `just xray`, `just upstreams` and `just xray-check` recipes;
- `just setup` fetches/verifies both upstream runtimes;
- release packaging stages `bin/sing-box` **and** `bin/xray`;
- target-aware cache stamps prevent a foreign-target download from being silently reused as another architecture;
- foreign-target packaging may not fall back to a host build by accident;
- native downloaded binaries run their own `version` command and must report the pinned version.

The sing-box manifest keeps reviewed literal SHA-256 pins. Xray target SHA fields are deliberately still empty during this pre-stable bootstrap. In that case `xtask` queries the **exact tagged, non-draft, non-prerelease GitHub Release** and verifies the archive against the release asset's `sha256:` digest. Per handbook §20.5, literal reviewed hashes for every target are still required before stable publication.

This is only the supply-chain/bootstrap half of ADR-0015. Runtime traffic does not select Xray yet; it remains gated on preserving Xray-only canonical semantics and a deterministic `RequiredBackend` classifier.

### 2.2 Manual-only CI/CD and release assembly

All five workflows are now explicitly `workflow_dispatch` only. There is no push/PR/schedule/release trigger in this pre-stable phase.

CI/release hardening added:

- Rust toolchain pinned to `1.98.1` in Actions;
- `cargo-deny` pinned to `0.20.2` rather than installing an unbounded newest version;
- third-party Actions pinned to full commit SHAs;
- `contents: read` and no release-write permission in the release workflow;
- static/installer/release-packaging smoke before native gates;
- manual native checks on Linux/macOS/Windows;
- manual release build matrix for Linux amd64/arm64, macOS amd64/arm64 and Windows amd64;
- Linux release builds run inside Ubuntu 20.04 to preserve the handbook's glibc 2.31 baseline;
- one final `release-bundle-vX.Y.Z` workflow artifact contains all five archives, `install`, `install.sh`, `install.ps1`, `version.txt` and `checksums.txt`;
- workflow assembles artifacts only; it does **not** create/publish a GitHub Release automatically.

New release scripts provide deterministic archive names and network-free packaging/install smoke coverage. Unix and Windows installers use versioned application directories, verify platform archive SHA-256 before installing, require both external runtimes in the bundle, and leave user configuration in place on normal uninstall.

### 2.3 `just dev` is now a direct run recipe

`just dev` is now simply an alias/dependency on `run`. It no longer runs the full test/verification suite before launching the TUI. Heavy gates remain explicit as `just verify-fast`, `just verify`, `just test-*` and release recipes.

`run` still fetches only sing-box because runtime Xray selection is not implemented yet; downloading Xray on every ordinary development launch would add latency without changing runtime behavior. `just setup` / `just upstreams` performs the two-runtime bootstrap when requested.

This developer-workflow decision is recorded in `ADR-0017-dev-recipe-is-direct-run.md`.

### 2.4 `TestStatus::Reachable` coherence and the supplied compile failure

The exact iteration-7 archive was inspected before changing this area. It already contains both:

- `TestStatus::Reachable` in `crates/neko-domain/src/server.rs`;
- the `"reachable" <-> TestStatus::Reachable` DB mapping in `crates/neko-store/src/actor.rs`.

Therefore the reported `E0599` from a local checkout cannot be reproduced from the exact supplied iteration-7 source tree as-is; it is consistent with a partially updated/stale local tree where `neko-store` and `neko-domain` came from different revisions.

Iteration 8 hardens this contract instead of hiding it:

- `Reachable` remains a first-class enum variant;
- domain regression asserts it is non-destructive evidence;
- store regression round-trips `Reachable` and checks destructive cleanup behavior;
- static verifier asserts the enum and DB mapping stay coherent.

A separate lockfile hazard was also found in iteration 7: root `Cargo.toml` declared unused `tracing-appender = "0.2.3"`, while the committed `Cargo.lock` contained no `tracing-appender` package. That stale declaration was removed. Iteration-8 logging was implemented without introducing that dependency.

### 2.5 `u` now deletes only definitively unavailable rows

The destructive cleanup semantics are now strict and centralized:

- only `TestStatus::Unavailable` is considered `is_definitively_unavailable()`;
- `Reachable` (blue relaxed success) is preserved;
- `Available` is preserved;
- `Error` is also preserved because a transient/test infrastructure error is not positive evidence that the server is unavailable;
- store SQL deletes exactly `test_status='unavailable'`;
- active-runtime conflict protection uses the same domain predicate.

The store regression seeds Unavailable + Reachable + Error, runs `drop_unavailable`, and asserts that exactly one row is removed.

### 2.6 macOS TUN `bad tun name: nekotui0`

The failure was traced to generated sing-box TUN config, not privilege prompting. The Rust compiler forced Linux-style `interface_name = "nekotui0"` on every OS. Both references independently avoid that on macOS:

- Go `tunInterfaceName()` returns an empty name on Darwin and `tunStack()` also leaves the stack unset;
- Throne `genTunName()` returns an empty name under `Q_OS_MACOS`.

Rust now follows that platform boundary:

- macOS omits `interface_name`, `stack` and Linux-only `auto_redirect`, allowing sing-box to allocate a valid `utun*` interface/compatible stack;
- Linux keeps named `nekotui0`, `stack = "system"` and configured `auto_redirect`;
- focused compiler tests cover both generated shapes.

This extends `ADR-0014-tun-session-authorization.md`. The iteration-7 one-session authorization design is retained; no new per-restart password path was added.

Actual macOS privileged TUN startup is **not-run** in this artifact environment and must be verified on the user's Mac.

### 2.7 Full/lite/import file logging with bounded non-blocking rotation

The Go implementation was audited, then the Rust implementation was aligned to the current handbook rather than copying Go's sensitive/raw import corpus behavior. The handbook explicitly forbids raw URI/body/credential logging.

A shared platform logger now provides:

- optional **full** stream with debug-ish operational context;
- always-on **lite** stream at info+ with high-volume sing-box runtime chatter reduced;
- isolated **import** stream for safe import decode/parse/preview metrics;
- 10 MiB per file, current + four rotated files per stream;
- private `0600` log files on Unix;
- bounded `sync_channel(4096)` and dedicated writer threads so normal tracing does not synchronously block the TUI/runtime path on filesystem I/O;
- dropped-event and write-error counters retained in logger guards;
- queued log flush on shutdown;
- interactive Ratatui does not mirror tracing to stderr/alternate screen; explicit CLI/daemon operation may mirror stderr.

Import diagnostics record encoding, byte counts, sanitized-control count, detection, entry/result counts and elapsed time. They do not log raw imported text, proxy URIs, credentials or bodies.

`ADR-0016-rotating-diagnostic-log-streams.md` records the decision. A remaining handbook item is wiring drop/write counters into the public `DiagnosticsSnapshot` and adding the broader secret-bait/redaction suite.

### 2.8 Foundation-handbook continuity

The handbook/release docs were advanced for this slice rather than leaving implementation undocumented:

- both pinned runtime dependencies are now part of package/release layout;
- Xray pre-stable digest vs stable literal-hash rule is explicit;
- `just dev` direct-run semantics and explicit verification recipes are documented;
- manual-only CI/release behavior is documented;
- full/lite/import logging and non-blocking rotation are documented;
- ADR-0015 status now distinguishes “packaged candidate” from “runtime fallback implemented”.

Important parity items still outstanding are listed under Known limitations rather than masked with placeholders.

## 3. Changed / new files

| Path | What / why |
|---|---|
| `.github/workflows/ci.yml` | manual-only main CI; pinned Rust/cargo-deny/actions; installer/package smokes and native gates |
| `.github/workflows/fuzz.yml` | manual-only parser robustness regression workflow |
| `.github/workflows/native.yml` | manual Linux/macOS/Windows native smoke matrix |
| `.github/workflows/nightly.yml` | converted former scheduled intent into manual extended validation |
| `.github/workflows/release.yml` | manual five-target build/package/metadata artifact workflow; no publication permission |
| `Cargo.toml` | remove stale unused `tracing-appender` declaration |
| `Cargo.lock` | local workspace dependency entries updated for import tracing/platform tracing-subscriber |
| `CHANGELOG.md` | iteration-8 behavior/constraints plus old-Intel-macOS sing-box bootstrap hotfix |
| `README.md` | iteration-8 runtime/logging/CI documentation plus local old-Intel-macOS sing-box compatibility note |
| `THIRD_PARTY_NOTICES` | Xray-core MPL-2.0 packaged executable notice |
| `bins/nekotui/src/main.rs` | initialize shared file logging without corrupting interactive TUI stderr |
| `bins/nekotuid/src/main.rs` | initialize same rotating logger for daemon mode |
| `crates/neko-domain/src/server.rs` | definitive-unavailable predicate + Reachable regression invariant |
| `crates/neko-domain/src/event.rs` | extend incremental server patches with optional/non-destructive Geo country/city updates |
| `crates/neko-store/src/actor.rs` | exact-unavailable cleanup plus authoritative speed verdict/Geo persistence; failed speed/latency regressions preserve prior Geo |
| `crates/neko-control/src/app.rs` | use domain cleanup predicate; persist speed status/metrics/Geo atomically so current speed can replace older blue evidence without erasing Geo on failure |
| `crates/neko-control/src/catalog.rs` | apply incremental Geo country/city patches to the in-memory compact catalog |
| `crates/neko-import/Cargo.toml` | tracing dependency for pipeline diagnostics |
| `crates/neko-import/src/lib.rs` | safe validate/parse/preview pipeline telemetry |
| `crates/neko-import/src/source.rs` | safe decode/encoding/control-sanitization telemetry |
| `crates/neko-platform/Cargo.toml` | tracing-subscriber dependency for platform logging |
| `crates/neko-platform/src/lib.rs` | export logging module/API |
| `crates/neko-platform/src/logging.rs` | new bounded non-blocking rotating full/lite/import file logger |
| `crates/neko-runtime/src/singbox/compiler.rs` | platform-specific TUN fields; omit forced macOS interface/stack; tests |
| `crates/neko-runtime/src/tester.rs` | two-level speed evidence with real quick payload proof, concurrent proxied GeoIP provider fallback and non-fatal Geo diagnostics |
| `crates/neko-runtime/src/supervisor.rs` | stable `sing_box` tracing target so lite filtering can reduce runtime chatter |
| `tools/xtask/src/main.rs` | Xray fetch/verify, generic upstream support, old-Intel-macOS sing-box compatibility selection, concrete-asset cache identity, actionable native version-check diagnostics, two-runtime packaging/check, manifest-deserialization regression |
| `upstream/sing-box.toml` | GitHub metadata plus pinned v1.13.21 legacy macOS 10.13 amd64 compatibility asset; compatibility target key quoted so `10.13` remains one TOML key |
| `upstream/xray.toml` | reviewed Xray version/assets/license and pre-stable integrity policy |
| `justfile` | direct `dev`, Xray/upstreams/upstream-check recipes |
| `scripts/install.sh` | SHA-verified versioned Unix installer requiring sing-box + Xray |
| `scripts/install.ps1` | SHA-verified versioned Windows installer requiring sing-box + Xray |
| `scripts/archive-release.py` | deterministic stable archive names from xtask staged packages |
| `scripts/prepare-release-metadata.sh` | bake repository into installers and generate release checksums/version metadata |
| `scripts/test-install-sh.sh` | network-free Unix installer/launcher/uninstall smoke |
| `scripts/test-release-packaging.sh` | network-free five-target archive + metadata assembly smoke |
| `crates/neko-tui/src/app.rs` | consume incremental Geo patches without forcing catalog reloads |
| `crates/neko-tui/src/table.rs` | render non-mutating Go-style `[CC, City]` Geo suffix and preserve blue/green result styling |
| `scripts/verify-static.py` | iteration-8 status/TUN/Xray/logging/manual-CI invariants plus two-level speed/Geo preservation guards, upstream schema validation and old-macOS bootstrap regression guard |
| `docs/release.md` | exact manual release/install procedure and stable blockers |
| `docs/architecture/implementation-foundation-handbook-v1.md` | implementation-aligned Xray/logging/just/release rules |
| `docs/adr/ADR-0014-tun-session-authorization.md` | macOS sing-box-owned utun naming/stack decision |
| `docs/adr/ADR-0015-xray-indirect-fallback.md` | packaged bootstrap accepted; runtime classifier/sidecar still pending |
| `docs/adr/ADR-0016-rotating-diagnostic-log-streams.md` | new Rust logging architecture decision |
| `docs/adr/ADR-0017-dev-recipe-is-direct-run.md` | new developer-run recipe decision |
| `docs/iteration_reports/nekotui-rs-iteration-8-report.md` | this report |

## 4. Important architectural decisions

1. **`Reachable` and `Unavailable` are different evidence classes.** Relaxed reachability must never be removed by a destructive “drop unavailable” action; transient `Error` is also non-destructive.
2. **macOS owns the TUN device name.** Do not force the Linux interface name into Darwin config; this is confirmed independently by both Go and Throne behavior.
3. **Xray fallback is semantic, not error-driven.** Packaging Xray is safe now; routing to it is blocked until canonical data can prove sing-box cannot losslessly represent a node and Xray can.
4. **External runtime packaging is deterministic.** Exact target/version/asset integrity is checked before staging; target cache identity includes architecture.
5. **Pre-stable automation is manual-only.** Workflows validate/build artifacts but have no automatic triggers and no release publication permission.
6. **`just dev` optimizes the edit/run loop, not correctness gates.** Expensive checks are explicit commands and remain release prerequisites.
7. **Logging follows the Rust handbook's security policy, not Go's raw sensitive import-debug corpus.** Import diagnostics are isolated but sanitized. Writers are bounded/non-blocking and rotate at the current handbook's 10 MiB / five-file policy.
8. **Speed availability must be based on speed data-path evidence.** Relaxed latency is useful metadata but cannot keep a failed speed test blue; the current speed run may downgrade older evidence to `Unavailable`.
9. **GeoIP is monotonic observational metadata.** Only a successful proxied Geo observation may replace country/city; unrelated test failures and missing Geo observations must preserve the previous value. The TUI adds the suffix at render time instead of rewriting server names.

## 5. Checks

| Command / check | Status | Result / reason |
|---|---|---|
| `PYTHONDONTWRITEBYTECODE=1 python3 scripts/verify-static.py` | **passed** | 62 passed, 0 failed; includes two-level speed/Geo preservation guards, a SQLite old-blue -> unavailable/Geo-preservation smoke, TOML/upstream schema validation, manual-only workflows, old-macOS sing-box bootstrap invariant, Rust delimiter scan and 100k compact SQLite query smoke (~0.25 s in artifact container) |
| `sh -n scripts/install.sh` | **passed** | shell syntax |
| `sh -n scripts/prepare-release-metadata.sh` | **passed** | shell syntax |
| `sh -n scripts/test-install-sh.sh` | **passed** | shell syntax |
| `sh -n scripts/test-release-packaging.sh` | **passed** | shell syntax |
| `PYTHONDONTWRITEBYTECODE=1 python3 -m py_compile scripts/archive-release.py scripts/verify-static.py` | **passed** | Python syntax; generated cache removed afterward |
| `sh scripts/test-install-sh.sh` | **passed** | fake local release, checksum verification, launcher execution, uninstall, config preservation |
| `sh scripts/test-release-packaging.sh` | **passed** | all five fake platform bundles archived; metadata/checksums generated; placeholders rejected; temporary `dist` cleaned |
| `cargo test -p neko-domain -p neko-import -p neko-store --locked` | **not-run** | exact user-reported command; `cargo`/`rustc` are not installed in the artifact environment |
| `cargo test -p neko-runtime -p neko-control -p neko-tui --locked` | **not-run** | new speed/Geo/runtime/TUI regressions require the Rust toolchain, which is unavailable here |
| `cargo fmt --all -- --check` | **not-run** | `cargo`/`rustfmt` unavailable |
| `cargo check --workspace --all-targets --locked` | **not-run** | Rust toolchain unavailable |
| `cargo test --workspace --locked` | **not-run** | Rust toolchain unavailable |
| `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings` | **not-run** | `cargo`/Clippy unavailable |
| `cargo deny check` | **not-run** | `cargo`/`cargo-deny` unavailable |
| `cargo run -p xtask --locked -- xray` | **not-run** | `cargo` unavailable and artifact container cannot resolve external GitHub DNS |
| `cargo run -p xtask --locked -- upstream-check` | **not-run** | same limitation |
| `pwsh -File scripts/install.ps1 ...` | **not-run** | PowerShell unavailable; must be exercised by native Windows/manual workflow |
| actual GitHub Actions manual workflows | **not-run** | repository artifact environment cannot execute GitHub-hosted runners; YAML/structure only verified locally |
| actual macOS TUN start/stop/restart | **not-run** | no macOS/utun/sudo environment in artifact container |
| generated-config `sing-box check` / Xray native version smoke | **not-run** | external executables unavailable locally |
| `cargo run -p xtask --locked -- sing-box` against GitHub asset | **not-run** | Rust toolchain absent and container outbound DNS disabled; TOML/schema path is validated structurally, exact asset URL was checked through GitHub web release routing |

No native check above is reported as passed merely because the static verifier passed.

## 6. Exact build / run / verification commands

### Developer setup and launch

```sh
just setup
just dev
```

`just dev` now launches the app path directly; it does not invoke the full test suite first.

To download/check the external runtime candidates explicitly:

```sh
just sing-box
just xray
just upstreams
just upstream-check
```

For the reported sing-box bootstrap failure, the shortest native verification is now:

```sh
just run
```

On Intel macOS older than 12, the fetch should print `macOS < 12 detected; using sing-box legacy macOS 10.13 compatibility asset` before launching the TUI. No manual cache deletion is required because the cache stamp now includes the concrete selected asset. If execution still fails, copy the new `status=... stdout=... stderr=...` diagnostic; it now preserves the loader/runtime reason that iteration 8 originally discarded.

### Reproduce the previously failing focused tests first

```sh
cargo test -p neko-domain -p neko-import -p neko-store --locked
```

Then run the normal gates:

```sh
just verify-fast
just verify
```

If the focused command still reports that `TestStatus::Reachable` does not exist, verify that the local checkout actually contains `Reachable` in `crates/neko-domain/src/server.rs`; that error indicates a mixed/stale source tree rather than the coherent iteration-8 archive.

### Manual macOS TUN verification

```sh
just dev
```

In TUI select a working server and press `t` to enable TUN. Verify:

1. no `bad tun name: nekotui0` startup error;
2. sing-box reports/uses a macOS `utun*` device rather than a forced `nekotui0`;
3. traffic traverses TUN and remains connected while the TUI state tracks it;
4. turn TUN off/on again in the same app session — ordinary restarts should reuse the iteration-7 authorization session rather than prompting for a password every change;
5. stop/quit restores only state owned by NekoTUI.

### Manual `u` cleanup verification

Produce at least one blue `Reachable`, one green `Available`, one `Error` and one real `Unavailable` result in the same group. Press `u`. Only the `Unavailable` row should be removed; blue Reachable and Error evidence must remain.

### Manual two-level speed / GeoIP verification

Use a group containing a mix of working and failing nodes. First run latency so at least one row is blue, then run speed from that row downward. Verify:

1. a node whose current quick and strict speed data paths both fail becomes `Unavailable` even if the prior latency result was blue;
2. a node that transfers the quick proof but fails the full throughput check finishes blue `Reachable`;
3. a node with full throughput evidence finishes green `Available`;
4. successful speed GeoIP adds a suffix such as `[NL, Amsterdam]` or `[NL]`;
5. after Geo is present, force a later latency failure and a later speed/Geo failure — the suffix must remain unchanged;
6. cancelling a running speed test restores the previous test/speed state and does not erase Geo.

For focused native regressions:

```sh
cargo test -p neko-store speed_verdict_overrides_old_reachable_without_erasing_geo --locked
cargo test -p neko-runtime normalize_geoip --locked
cargo test -p neko-tui geo_suffix_is_rendered_without_mutating_the_stored_name --locked
```

### Logging verification

With default `file_log_mode = full`, exercise normal traffic, a runtime line and an import. Expected TUI log locations:

- macOS: `~/Library/Logs/NekoTUI/nekotui.log`, `nekotui-lite.log`, `nekotui-import.log`;
- Linux: `${XDG_STATE_HOME:-~/.local/state}/nekotui/logs/` with the same stems;
- development `NEKOTUI_HOME=target/dev-home`: `target/dev-home/logs/`;
- daemon files use the `nekotuid*` stems.

Confirm the lite stream suppresses ordinary sing-box INFO flood, full retains operational detail, import contains pipeline metrics but not a supplied secret-bearing raw URI/body, files are mode `0600` on Unix, and rotation keeps no more than current + four `.1`…`.4` files per stream after crossing 10 MiB.

### Manual release build

From GitHub UI: **Actions -> Release build (manual) -> Run workflow**, version matching `Cargo.toml`.

CLI equivalent for the current workspace version:

```sh
gh workflow run release.yml -f version=v0.1.2
```

After it succeeds, download `release-bundle-v0.1.2`, inspect all five platform archives/checksums/installers, run native smoke, then create a draft release manually if desired. The workflow itself does not publish.

Local release smoke/build commands:

```sh
sh scripts/test-install-sh.sh
sh scripts/test-release-packaging.sh
just release-check
```

## 7. Known limitations

- On Intel macOS < 12, **local** `just run`/`just sing-box` selects the upstream legacy artifact. Explicit cross-target/release packaging for `x86_64-apple-darwin` intentionally keeps the normal artifact; perform that release build on the configured modern GitHub macOS runner rather than treating the developer compatibility binary as the release payload.
- Native Rust compilation/format/Clippy/tests/cargo-deny could not be executed here. The first acceptance gate on the user's machine is the exact focused `cargo test -p neko-domain -p neko-import -p neko-store --locked`, followed by `just verify-fast`.
- macOS TUN config generation is fixed structurally but actual `utun` startup and session-level sudo behavior still require the user's native test.
- Xray is downloaded, verified and packaged, but **runtime Xray selection is not implemented**. ADR-0015 still requires canonical Xray-only semantics, deterministic `RequiredBackend`, resolver/config generation, sidecar lifecycle and tester/runtime parity.
- `upstream/xray.toml` intentionally has empty literal SHA-256 pins and temporarily uses exact tagged GitHub release asset digests. Per handbook this blocks stable release promotion until reviewed literal hashes are committed.
- GitHub Actions jobs were not executed from this environment. In particular Windows PowerShell installer behavior and the five native release builders need real workflow runs.
- Logging now has isolated full/lite/import streams and bounded rotation, but diagnostic dropped/write-error counters are not yet exposed through `DiagnosticsSnapshot`, the full secret-bait redaction suite is still pending, and error-priority bypass under queue saturation has not been added.
- The internal TUN bridge/controller port plan still needs the handbook's bounded collision shifting rather than configured fixed defaults.
- Large all-server test results are still persisted/emitted individually; the handbook 32-results/100ms batching remains an important large-list optimization.
- Speed GeoIP currently persists the canonical country code/city fields that already exist in the Rust schema. Go-reference exit IP, ASN/ISP, provider source/confidence and dedicated Geo cache timestamps are not yet modeled.
- Legacy GeoIP/Geosite rule-set migration/cache/integrity remains incomplete and fails closed for unsupported legacy rules.
- Windows system proxy/clipboard and the full SID-restricted helper/challenge/watchdog boundary remain incomplete compared with the handbook.
- One-way legacy Go SQLite migration and final `doctor --bundle` archive are still incomplete.
- Stable release hardening still needs literal Xray hashes, SBOM/provenance/attestation, signing/notarization/AuthentiCode and signed updater switch/rollback.

## 8. What matters for the next iteration

1. Re-run `just run`, then the focused store/runtime/TUI speed+Geo tests and `just verify-fast` on the real Rust machine; fix any compiler/rustfmt/Clippy/native failures against this exact archive before adding another wide feature slice.
2. Run macOS TUN on/off/restart and capture the first startup + authorization log if any failure remains.
3. Run the manual GitHub native/release workflows once, especially Windows installer and Linux arm64/container packaging.
4. Implement ADR-0015's **canonical Xray fields -> `RequiredBackend` classifier -> Xray sidecar** as one coherent slice; do not fallback to Xray on arbitrary sing-box errors.
5. Continue large-list hardening with batched test-result persistence/events and bounded internal TUN port allocation.
6. Wire logging counters into diagnostics and add secret-bait/redaction tests before treating file diagnostics as release-complete.
