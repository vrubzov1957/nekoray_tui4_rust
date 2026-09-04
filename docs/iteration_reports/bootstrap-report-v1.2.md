# nekotui-rs bootstrap iteration 1.2 report

**Iteration:** 1.2  
**Baseline:** user-supplied `archive_v1.1.zip`  
**Primary build evidence:** user-supplied `tui4-1.1.md`  
**Normative architecture:** `docs/architecture/implementation-foundation-handbook-v1.md`  
**Behavior/UX reference:** legacy NekoTUI source snapshot + `nekotui.png`  
**Workspace version:** `0.1.2`  
**Release toolchain pin:** Rust `1.98.1`; workspace MSRV remains `1.98.0`

## 1. Scope and source-of-truth

This iteration deliberately starts from the **formatted user-provided 1.1 archive**, not from an earlier generated copy of bootstrap 1.1. The embedded handbook in this repository is byte-for-byte the supplied normative handbook (SHA-256 `beecf2062b89afd8ef276880d040ae112ddceeab4bdf245310a56f2bf1ae8189`). Foundation research is retained for rationale only.

Priority used while changing the code:

1. implementation handbook / accepted ADRs;
2. the supplied 1.1 archive as actual current source baseline;
3. the real compiler output in `tui4-1.1.md`;
4. legacy NekoTUI and screenshot as behavioral/UX references.

No legacy Go architecture was copied over the Rust ownership/storage/runtime model.

## 2. Real 1.1 build result and immediate fixes

The developer-machine run reached:

```text
cargo fmt --all -- --check
cargo test -p neko-domain -p neko-import -p neko-store
```

and failed while compiling `neko-import` with:

```text
error[E0599]: no method named `ok` found for enum `Option<T>`
crates/neko-import/src/normalize.rs:205
```

The same compilation reported an unused `parse_vmess_object` import in `structured.rs`.

### Fixed in 1.2

`canonical_uri()` already returns `Option<String>`, therefore:

```rust
let canonical_uri = crate::export::canonical_uri(&mapped.spec, &mapped.name).ok();
```

was corrected to:

```rust
let canonical_uri = crate::export::canonical_uri(&mapped.spec, &mapped.name);
```

The unused `parse_vmess_object` import in `crates/neko-import/src/structured.rs` was removed. Its real implementation/use in the URI parser remains intact.

**Important verification classification:** these source defects are fixed against the supplied compiler evidence, but this artifact environment has no `rustc`/`cargo`/`rustfmt`/`clippy`, so a second compiler run of 1.2 is **NOT RUN here**. The report does not claim that later compiler errors cannot exist.

## 3. Repository/lock/toolchain corrections

### 3.1 Cargo.lock is no longer treated as a disposable seed

The supplied archive contains a fully resolved Cargo lockfile, not a tiny bootstrap placeholder. 1.2 therefore:

- keeps the dependency resolution/checksums from the user baseline;
- bumps only local workspace package versions from `0.1.1` to `0.1.2`;
- removes stale comments describing the lockfile as a seed;
- changes `just setup` from `cargo generate-lockfile` to:

```sh
cargo metadata --locked --no-deps > /dev/null
```

- adds/keeps `--locked` on normal Cargo recipes.

This follows the handbook requirement that `Cargo.lock` is committed and CI/release use `--locked`.

### 3.2 Rust version policy

The user’s compiler log shows Homebrew Rust `1.98.0`. The supplied baseline already had:

```toml
rust-version = "1.98.0"
```

and:

```toml
[toolchain]
channel = "1.98.1"
```

1.2 preserves this intentional distinction:

- `1.98.0` is the code compatibility/MSRV floor for this bootstrap source;
- official project verification/release remains pinned to `1.98.1` per the handbook.

The project must not begin depending on 1.98.1-only source features without an explicit toolchain decision.

### 3.3 CI workflow restoration/hardening

The user archive did not contain `.github/workflows` (most likely hidden-file packaging loss), so the iteration restores:

- `ci.yml`
- `native.yml`
- `nightly.yml`
- `fuzz.yml`
- `release.yml`

Third-party actions are referenced by full commit SHA, not moving tags. The primary CI also includes `cargo-deny`, warning-denied docs and `scripts/verify-static.py` after normal Rust tests.

## 4. Backend / daemon / embedded correctness fixes

### 4.1 Critical per-PID runtime-directory bug fixed

The supplied 1.1 platform path resolver used the current **process ID** in the Linux temporary fallback and in the normal macOS runtime path. That means a LaunchAgent/daemon and an interactive TUI naturally resolved different `daemon.json`, `daemon.token` and `runtime-owner.json` locations. In practice this could make daemon auto-discovery fail and, more importantly, undermine the single-runtime-owner boundary.

1.2 changes Unix runtime identity to a stable per-user key derived from the home-directory owner UID without introducing unsafe FFI:

- Linux still prefers `XDG_RUNTIME_DIR`; its `/tmp` fallback is per-user, not per-process.
- macOS now uses `$TMPDIR/NekoTUI-<uid>` as required by the handbook.
- `NEKOTUI_HOME` test/developer override remains deterministic.

Runtime directories are still forced private by the existing `0700` path initialization.

The owner-lock file is also created with mode `0600` at open time on Unix. A malformed existing owner lock now fails safe with `runtime_owned_elsewhere`; it is not automatically renamed stale because this platform layer has no runtime-journal evidence proving takeover is safe. Parsed locks whose PID/start identity is actually stale are still quarantined and retried once.

### 4.2 `--safe` now actually suppresses automatic runtime recovery

Handbook startup semantics say safe mode must not automatically recover/start managed runtime. In 1.1 `start_embedded(... recover_runtime=false)` still unconditionally called `recover_before_runtime_start` before testing the flag.

1.2 gates the recovery call itself with `if recover_runtime`. Normal embedded mode still performs crash recovery; safe mode does not.

### 4.3 Canonical typed runtime apply command

The handbook names `SetRuntimeDesired` and `POST /v1/runtime/apply` as a core command boundary. High-level connect/AUX/TUN actions existed, but the canonical transport endpoint was absent.

1.2 adds:

- `AppService::set_runtime_desired(DesiredRuntime)`;
- `Client::set_runtime_desired(...)` for both embedded and remote clients;
- `POST /v1/runtime/apply` in Axum;
- the same common runtime reconciler behind both paths.

The command still resolves full server specs by stable IDs through control/store boundaries; it does not put row indexes or full catalogs into runtime contracts.

### 4.4 Remote SSE lifetime bug fixed

1.1 constructed the shared Reqwest client with a 15-second **whole-request** timeout. That timeout also applies while consuming a streaming response, so a healthy `/v1/events` connection could be terminated around 15 seconds and continuously reconnect.

1.2:

- retains the 750 ms connect timeout on the shared client;
- removes its global whole-request timeout;
- applies the 15-second timeout only to normal JSON request/unit calls;
- leaves the SSE body intentionally long-lived.

### 4.5 SSE replay-to-live race fixed

Calling replay and subscribe as independent `EventHub` commands leaves a window where an event can be emitted after replay is computed but before the live broadcast receiver is created.

1.2 adds `ReplaySubscribe` handled in one EventHub owner turn. Replay calculation and `broadcast::Sender::subscribe()` are therefore atomic with respect to event emission in that owner.

### 4.6 Correct resync behavior

The SSE server now emits `ResyncRequired` and terminates the stale stream when:

- backend instance ID changed;
- requested replay cursor fell outside the bounded ring;
- the live broadcast client lagged.

The remote client clears `Last-Event-ID` after an explicit resync event instead of reconnecting forever with the same stale cursor.

A no-cursor connection starts as a fresh live subscription rather than treating `after=0` as a replay request that might immediately be outside the ring.

### 4.7 Bootstrap subscription ordering

The TUI now establishes its backend event stream **before** fetching the bootstrap snapshot. Events that race with the snapshot remain queued and are reduced once the initial state is installed, closing another startup loss window.

### 4.8 Event/log sequence consistency

`EventHub::log` previously read the current sequence with a separate `Stats` command and then emitted the log. Another event could be inserted between those commands, making `PublicLogEntry.seq`, `LogBatch.from_seq/to_seq` and the actual `EventEnvelope.seq` disagree.

1.2 adds an owner-handled `Cmd::Log`; the sequence, public log entry, replay ring entry and broadcast envelope are now produced in one EventHub transition.

## 5. Security / packaging / developer tooling fixes

### 5.1 Daemon token creation permissions

On Unix the token file is now opened with creation mode `0600` through `OpenOptionsExt::mode`, rather than relying solely on a later chmod. The existing post-create permission setting remains as defense in depth.

### 5.2 sing-box supply-chain state

The bootstrap continues to pin sing-box `1.13.21`. `upstream/sing-box.toml` contains literal 64-hex SHA-256 values for all five handbook release targets:

- `x86_64-unknown-linux-gnu`
- `aarch64-unknown-linux-gnu`
- `x86_64-apple-darwin`
- `aarch64-apple-darwin`
- `x86_64-pc-windows-msvc`

No runtime "latest" resolution was introduced.

### 5.3 Clean-checkout perf generation

`xtask generate-perf` now creates `fixtures/perf/` before writing a generated dataset. The previous path could fail immediately on a clean checkout if that directory did not already exist.

### 5.4 Package staging

`xtask package` now additionally:

- finds the Windows helper in `target/<target>/release` when appropriate;
- includes `LICENSE`, `LICENSES/`, `THIRD_PARTY_NOTICES`, README;
- writes a basic `manifest.json` carrying schema/app/target/sing-box/distribution metadata.

This improves bootstrap package structure but is **not** claimed to complete signed release/update requirements.

## 6. Handbook conformance audit after 1.2

The audit below distinguishes architecture already present in 1.1 from 1.2 fixes. "Implemented" means the source contains the required architecture/flow; native behavior may still be not-run where noted.

| Handbook area | 1.2 status | Evidence / notes |
|---|---|---|
| Rust/Ratatui/Tokio/rusqlite/Axum/Reqwest fixed stack | Implemented | Workspace dependency families match handbook; release toolchain pinned 1.98.1. |
| Single `DbActor`, bounded queue 128 | Implemented | Dedicated DB thread, typed messages; static regression check. |
| `ServerSummary` / `ServerSpec` split | Implemented | Summary query explicitly excludes `spec_json`, raw URI, source metadata. |
| Active O(1) ID index | Implemented | Catalog state uses ID maps rather than row-index identity. |
| Visible rows only | Implemented | Ratatui table slices viewport projection before row construction. |
| Bounded UI/runtime/parser/events/graph | Implemented | 512 / 64 / parser semaphore 2 / replay 4096+8MiB / graph 600 checked. |
| Embedded + daemon use same `AppService` | Implemented | Remote API is a transport adapter, no second business implementation. |
| Single runtime owner | **Hardened 1.2** | Per-user runtime/discovery path, private owner lock, stale PID/start-ID check and malformed-lock fail-safe; native race smoke still required. |
| Safe-mode no automatic recovery | **Fixed 1.2** | Recovery call is now directly gated. |
| Compact status; catalog through summary endpoint | Implemented | No full spec catalog in status path. |
| Typed `/v1/runtime/apply` | **Fixed 1.2** | Added server/client/AppService path. |
| SSE replay and resync | **Hardened 1.2** | Atomic replay+subscribe; stale stream closes. |
| No frequent full-state polling | Implemented | TUI receives events; traffic/log delivery event-driven. |
| External pinned sing-box | Implemented architecture | 1.13.21 + all-target SHA pins; real fetch/check not-run here. |
| Selected-only Primary compile | Implemented | Runtime loads referenced specs only, not catalog. |
| Primary / TUN / AUX planes | Implemented architecture | Independent planning/supervision; native privileged smoke outstanding. |
| sing-box `check` before replacement | Implemented source | Requires real pinned binary verification on developer/CI host. |
| Import compatibility/repair pipeline | Implemented broad bootstrap scope | URI + structured formats + conservative mapping; exhaustive legacy corpus still needs continued native fixture validation. |
| Atomic import/subscription replace | Implemented | DB mutations use transactions/revisions; static SQLite core checked. |
| Declarative TUI hotkeys/help/footer | Implemented | Same registry supplies UI/input semantics. |
| Modal enum model | Implemented | No independent modal boolean architecture. |
| Braille Primary/All history, fixed ring | Implemented | 600 samples; autoscale; `g` mode cycle. |
| System proxy exact ownership | Partial/platform dependent | Linux/macOS source path exists; Windows parity/native smoke incomplete. |
| Windows narrow elevated helper | Partial | Full SID-DACL pipe/challenge/watchdog contract remains a known gap. |
| Legacy Go DB one-way migration | Partial | Legacy-shaped JSON import exists; released SQLite converter/backup/report still incomplete. |
| Doctor diagnostic bundle | Partial | Summary exists; final zip/tar bundle behavior incomplete. |
| Signed updater/release hardening | Partial | Manifest/package pieces exist; signature/switch/rollback/notarization/native matrix incomplete. |

### Core architecture rules checked explicitly

The static verifier covers or source-audits the most regression-prone constitution rules:

- no list/spec coupling;
- no full-catalog table rendering;
- bounded queues/rings;
- single DB ownership shape;
- one embedded/daemon application service;
- push event architecture;
- fixed upstream checksums;
- no implementation `TODO`/`unimplemented!` placeholders;
- no obvious shell-string execution path;
- action/API additions retain stable-ID commands rather than row indexes.

This is a structural audit, not a substitute for Rust type checking or runtime tests.

## 7. Verification performed in the artifact environment

### PASSED

| Check | Result |
|---|---|
| `python3 scripts/verify-static.py` | **PASS — 41/41** |
| TOML parsing | PASS — 18 files |
| GitHub workflow YAML parsing | PASS — 5 files |
| Exact 1.1 E0599 regression scan | PASS |
| Exact 1.1 unused import regression scan | PASS |
| Cargo.lock local versions / non-seed policy | PASS |
| daemon/TUI per-user runtime path + owner-lock fail-safe checks | PASS |
| safe-mode recovery gate | PASS |
| SSE no-global-timeout regression | PASS |
| atomic replay+subscribe structure | PASS |
| resync closes stale SSE stream | PASS |
| TUI event-before-bootstrap ordering | PASS |
| EventHub log sequence owner allocation | PASS |
| `/v1/runtime/apply` client/server wiring | PASS |
| all five sing-box SHA-256 pins | PASS |
| full-SHA GitHub Actions references | PASS |
| SQL migration core tables | PASS |
| compact summary SQL excludes full spec/raw/source metadata | PASS |
| `EXPLAIN QUERY PLAN` group/order index use | PASS |
| temporary SQLite 100k compact-summary row count | PASS |
| artifact-container 100k compact query | ~218–236 ms across repeated runs (informational; **not** reference-hardware performance acceptance) |
| `sh -n scripts/install.sh` | PASS |
| repository cache/generated-artifact hygiene | PASS |

### FAILED / historical input failure

The supplied **1.1** developer run failed at the `neko-import` `E0599` described above. That is the failure this iteration directly repairs. There is no new known failed Rust compiler result for 1.2 because Rust cannot be executed in this artifact environment.

### NOT RUN here

The following cannot honestly be called passing in this environment:

- `cargo fmt --all -- --check` on the modified 1.2 tree;
- `cargo test -p neko-domain -p neko-import -p neko-store --locked`;
- `cargo check --workspace --all-targets --locked`;
- `cargo test --workspace --locked`;
- `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`;
- `cargo deny check`;
- warning-denied `cargo doc`;
- real pinned sing-box download/check/version execution;
- real generated-config `sing-box check` suite;
- Ratatui TestBackend/golden tests;
- real daemon embedded/remote behavior suite;
- native owner-lock race and crash recovery tests;
- privileged Linux/macOS/Windows TUN tests;
- system-proxy apply/restore tests on disposable sessions;
- Windows PowerShell installer parse (PowerShell is unavailable here);
- all five native build/package/install smoke tests;
- reference-hardware 10k/50k navigation performance acceptance.

## 8. Recommended next developer-machine build sequence

Do **not** jump directly to a long packaging command. Capture the next compiler layer incrementally:

```sh
rustc --version
cargo --version
cargo fmt --all -- --check
cargo test -p neko-domain -p neko-import -p neko-store --locked
cargo check --workspace --all-targets --locked
cargo test --workspace --locked
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
```

If the above passes:

```sh
cargo deny check
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked
python3 scripts/verify-static.py
```

Then validate the external engine/runtime:

```sh
just setup
just sing-box-check
just run-embedded
```

For daemon parity, use two terminals:

```sh
# terminal A
just run-daemon

# terminal B
just run-remote
```

Only after that should the broader package/native paths be treated as the next gate.

If compilation fails again, capture the **full output from the first failing command**, preferably starting with `cargo test -p neko-domain -p neko-import -p neko-store --locked` or `cargo check --workspace --all-targets --locked`. That gives the next iteration a precise compiler boundary instead of requiring guesses.

## 9. Known functional gaps intentionally left open

Iteration 1.2 is a compilation/correctness hardening pass; it does not falsely relabel deferred/stable-release work as complete.

### Windows platform parity

Still incomplete:

- native system-proxy adapter parity;
- native clipboard parity;
- complete elevated TUN helper handshake with current-user SID-restricted named pipe ACL, protected challenge, validated runtime path, daemon-death watchdog and native UAC smoke.

### Latency/speed parity

Current implementation is useful but not yet exact legacy behavior for arbitrary catalog nodes:

- latency is currently closer to endpoint/TCP probing than the final temporary-proxy HTTPS route behavior;
- speed tests are centered on active SOCKS connections rather than exact `s=current group` / `S=all groups` arbitrary-node temporary sing-box orchestration.

This remains important behavioral parity work and should not be hidden behind UI-complete claims.

### Migration

The stable one-way migration path from actually released legacy Go SQLite databases still needs:

- schema/version detection;
- consistent source backup/snapshot;
- old→new ID mapping;
- preservation of test/traffic/profile metadata;
- transactionally written Rust DB;
- redacted migration report.

Legacy-shaped JSON mapping is not a replacement for that migration path.

### Release/diagnostics

Still incomplete before stable replacement:

- final `doctor --bundle` archive;
- signed update manifest verification/switch/rollback implementation evidence;
- macOS public codesign/notarization;
- Windows public signing path;
- five-target native package/install/uninstall smoke;
- controlled performance evidence.

## 10. Files materially changed from the supplied 1.1 baseline

In addition to the new report and restored `.github/workflows/`, the iteration changes:

```text
CHANGELOG.md
Cargo.lock
Cargo.toml
README.md
bins/nekotui/src/main.rs
bins/nekotuid/src/main.rs
crates/neko-api/src/client.rs
crates/neko-api/src/server.rs
crates/neko-control/src/app.rs
crates/neko-control/src/event_hub.rs
crates/neko-import/src/normalize.rs
crates/neko-import/src/structured.rs
crates/neko-platform/src/owner_lock.rs
crates/neko-platform/src/paths.rs
crates/neko-tui/src/app.rs
justfile
scripts/verify-static.py
tools/xtask/src/main.rs
```

No generated `target/`, `dist/`, `.git`, Python cache or similar build cache is part of the deliverable.

## 11. Iteration conclusion

Bootstrap 1.2 addresses the **actual first compiler failure** instead of guessing past it, and also fixes several correctness defects that matter directly to the handbook architecture: per-user daemon/TUI runtime identity and fail-safe ownership, safe-mode recovery, runtime command parity, durable SSE behavior, replay/resync ordering, log sequence ownership, lockfile immutability and package/dev hygiene.

The source remains aligned with the central performance design: one cursor move and one patch do not require decoding or scanning every server; the TUI still builds only visible rows; daemon events remain deltas; runtime configs remain selected-only.

The next authoritative evidence is the developer-machine Rust run. Until those Cargo gates execute on 1.2, this report deliberately classifies Rust compilation as **NOT RUN**, not as successful.
