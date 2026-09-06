# NekoTUI Rust — iteration 7 report

**Status: PARTIAL**  
**Date:** 2026-09-06  
**Project id:** `nekotui-rs`  
**Baseline:** `nekors_v6.zip` (`sha256 f1db97d35624c63225411745f4abc2b60607dd12304cf503979ecd905374e977`)

## 1. Input roles and repository assessment

The archives were not merged blindly.

- `nekors_v6.zip` — **authoritative baseline** for this iteration.
- `nekotui_go_v162.zip` — **behavioral/reference implementation** only. It was inspected for group editing, import decoding, backend selection and privilege/TUN handling.
- `throne_124.zip` — **network-behavior reference** only. It was inspected mainly for permissive URL testing, simple download testing and mature Xray/network patterns.
- `nekotui.png` — desired visual/interaction reference.
- `nekors5.png` — current Rust TUI visual reference.
- `docs/architecture/implementation-foundation-handbook-v1.md` and existing ADRs inside the baseline remain the architectural constitution.

The Rust baseline is a Cargo workspace (edition 2024, Ratatui UI) split into domain/store/import/runtime/platform/control/api/tui crates plus `nekotui`, `nekotuid`, helper and `xtask` binaries. State flow remains: import/domain -> SQLite actor/catalog -> control service -> embedded/remote API -> Ratatui; runtime ownership remains sing-box Primary/TUN/AUX under one coordinator.

The supplied baseline archive again omitted `.github/workflows`, although the handbook, static verifier and earlier repository reports define five workflow skeletons as part of the repository. They were restored as repository-owned CI scaffolding; no code was taken from the Go/Throne references for this.

## 2. What was implemented

### 2.1 Full group settings management

Group management now covers the handbook-required practical edit surface rather than rename-only behavior:

- edit group name;
- switch `manual <-> subscription`;
- edit subscription URL;
- preserve revision/stale-write checks;
- keep create/delete/reorder/switch flows intact;
- atomically create/update/remove the subscription row when group kind changes;
- refresh group and subscription state in embedded and remote TUI flows.

The TUI group manager uses `G`; `e`/`v` opens edit. Inside edit, `Tab` changes field, `Alt+Space` toggles manual/subscription, `Ctrl+Enter` saves.

### 2.2 Active latency/speed buttons and repeat-to-cancel

Operation snapshots now expose their logical test scope. The TUI therefore highlights only the exact running test button (`l`, `L`, `s`, `S`) instead of using a global busy approximation.

Pressing the same active action again cancels that operation. Scope and operation kind are both checked, so a current-group test is not confused with all-groups or another test kind. Existing operation cancellation tokens remain the cancellation mechanism; completed row results are preserved, while the in-flight row restores its previous telemetry when cancellation wins.

### 2.3 Current-group tests start at the cursor and only go downward

Lowercase tests now snapshot the current projection and start at the selected server:

- `l` — latency from cursor to the end of the current visible sort order;
- `s` — speed from cursor to the end of the current visible sort order;
- `L` / `S` — retain all-groups behavior.

The active sort (`original/name/latency/speed/traffic`) is serialized as a small `TestOrder` value for remote mode so embedded and daemon-backed clients select the same suffix. A regression test asserts that rows above the cursor are excluded.

The original-order path was also tightened for large catalogs: sorting now compares typed `ServerId` values directly instead of allocating a UUID string per row.

### 2.4 Large legacy-encoded text imports

File and subscription byte loading no longer assumes UTF-8 before deciding that content is textual. The bounded decoder now supports:

- UTF-8 and UTF-8 BOM;
- UTF-16 LE/BE BOM;
- BOM-less UTF-16 heuristic based on NUL position;
- Windows-1251;
- Windows-1252;
- sparse damaged control-byte replacement for otherwise clearly textual large inputs;
- fail-closed rejection for dense binary-like NUL/control content.

Legacy encoding selection scores only a bounded prefix and decodes only the selected candidate, avoiding two full fallback strings near the 64 MiB input ceiling. File imports surface normalization/sanitization warnings. Subscription fetches use the same byte decoder before parsing.

### 2.5 Two confidence tiers for latency/speed results

The server tester now has two explicit confidence levels.

**Discovery / relaxed tier -> blue `reachable`:**

- latency uses short HTTP probes, with Throne's `http://cp.cloudflare.com/` behavior represented directly;
- simple speed discovery uses Throne's default-style 1 MiB HTTP download endpoint `http://cachefly.cachefly.net/1mb.test`;
- an HTTP response is treated as reachability evidence even if the stricter probe later fails.

**Strict tier -> green `available`:**

- existing HTTPS latency targets;
- existing bounded full throughput session (download/upload attempts);
- strict success sets `ServerTestResult.strict = true`.

Persistence gained the `reachable` test status, DB mapping was extended, and the Ratatui result cell renders `reachable` values blue while strict `available` remains green. `drop unavailable` does not delete blue/reachable rows.

### 2.6 TUN absolute-path failure and one-session authorization direction

The direct failure `TUN executable/config paths must be absolute` is addressed at the path boundary rather than hidden in the supervisor:

- relative `NEKOTUI_HOME` and platform roots are normalized before owned runtime/config paths are built;
- Linux temporary runtime fallback and macOS `$TMPDIR/NekoTUI-<uid>` use stable per-user identity instead of a process ID, preventing daemon/TUI path divergence;
- generated TUN config paths therefore remain absolute and under the owned runtime directory.

Privilege behavior was reworked without violating the handbook invariant that Primary/AUX stay unprivileged:

- **Linux preferred path:** make a private TUN-only copy of the resolved sing-box binary, authorize only that copy once with `cap_net_admin,cap_net_raw=ep` via fixed-argv `pkexec setcap`, and reuse it while the source path/size/mtime stamp matches;
- Primary/AUX continue to execute the original sing-box binary and do not inherit those file capabilities;
- Linux retains narrow `pkexec` / already-authorized `sudo -n` compatibility fallback when file capabilities cannot be used;
- **macOS:** validate/prompt once, then keep the sudo ticket alive every 60 seconds for the controller process lifetime; TUN restarts no longer terminate the authorization lease; `sudo -k` is never used;
- supervisor journaling/stopping now tracks whether the actual child process itself is privileged rather than equating "TUN" with "privileged process".

This decision is recorded in `ADR-0014-tun-session-authorization.md`.

### 2.7 Xray fallback: architecture spike completed, runtime implementation deliberately not faked

The Go reference was inspected for its backend classifier and Xray sidecar behavior. The current Rust canonical model rejects or discards several backend-relevant fields too early (for example XHTTP/FinalMask-class semantics). Adding only an Xray process launcher would therefore create a misleading fallback that cannot reproduce the source configuration.

`ADR-0015-xray-indirect-fallback.md` fixes the migration boundary:

1. preserve backend-relevant canonical fields before classification;
2. sing-box remains the default;
3. choose Xray only from a deterministic `RequiredBackend` compatibility decision when sing-box cannot represent semantics losslessly and Xray can;
4. arbitrary sing-box startup/test failures must **not** trigger Xray fallback;
5. Xray-required nodes use a bounded loopback SOCKS sidecar, while the existing sing-box control plane still owns routing/TUN/accounting;
6. live runtime and tests use the same classifier;
7. dedupe/persistence must include backend-relevant normalized semantics.

Current upstream primary documentation was rechecked during this spike: Xray still documents XHTTP and FinalMask-related transport semantics as first-class transport behavior, while sing-box keeps its own TUN/transport model. That confirms the need for semantic classification rather than error-driven backend switching.

**The Xray runtime sidecar is not implemented in iteration 7.** This is the primary reason the iteration status is `PARTIAL` rather than `SUCCESS`.

### 2.8 Repository/handbook continuity

The five previously-defined workflow skeletons were restored because the supplied baseline archive lost the hidden `.github/workflows` directory again. They use runner tools directly and introduce no floating third-party `uses:` actions.

The static architecture verifier was expanded for the new group/test/encoding/TUN/Xray/performance invariants.

## 3. Changed / new files

| Path | What / why |
|---|---|
| `CHANGELOG.md` | iteration-7 behavior, limitations and architecture decisions |
| `crates/neko-domain/src/operation.rs` | `TestOrder`; operation scope in snapshots for exact UI state/cancellation |
| `crates/neko-domain/src/server.rs` | add persistent `Reachable` confidence state |
| `crates/neko-store/src/actor.rs` | atomic group settings update; subscription kind/URL transition; `Reachable` DB mapping; regression tests |
| `crates/neko-import/src/source.rs` | bounded UTF BOM/UTF-16/CP1251/CP1252 text decoder, binary guard, sparse-control repair, tests |
| `crates/neko-runtime/src/tester.rs` | relaxed Throne-like discovery tier + strict tier and confidence bit |
| `crates/neko-runtime/src/supervisor.rs` | consume actual privilege mode from platform TUN command; session-scoped privilege refresh ownership |
| `crates/neko-platform/src/paths.rs` | absolute application roots and stable per-user temporary runtime identity |
| `crates/neko-platform/src/elevation.rs` | TUN-only Linux capability copy, one-time grant/reuse, macOS session sudo lease, privilege metadata |
| `crates/neko-control/src/operation_registry.rs` | publish logical operation scope in snapshots |
| `crates/neko-control/src/subscription_service.rs` | decode fetched subscription bytes through the new textual decoder |
| `crates/neko-control/src/app.rs` | group settings service, subscriptions list, cursor-down selection, confidence persistence, file decoder integration, tests |
| `crates/neko-api/src/wire.rs` | group settings wire request; test ordering field with serde default |
| `crates/neko-api/src/server.rs` | group settings/subscription routes; cursor/order-aware test dispatch |
| `crates/neko-api/src/client.rs` | embedded/remote group settings/subscriptions and cursor-aware test methods |
| `crates/neko-tui/src/state.rs` | edit-group modal state; allocation-free original sort |
| `crates/neko-tui/src/app.rs` | exact test cancel/restart behavior; cursor-down starts; full group edit flow; subscription refresh |
| `crates/neko-tui/src/modal/mod.rs` | group edit fields/help and manager copy |
| `crates/neko-tui/src/render.rs` | exact active-test button highlighting |
| `crates/neko-tui/src/table.rs` | blue `Reachable` vs green strict `Available` display |
| `docs/adr/ADR-0014-tun-session-authorization.md` | accepted TUN authorization/path decision |
| `docs/adr/ADR-0015-xray-indirect-fallback.md` | accepted Xray fallback architecture; implementation pending |
| `scripts/verify-static.py` | static invariants/regressions for iteration 7 |
| `.github/workflows/ci.yml` | restored primary fmt/check/test/clippy/doc/static/cargo-deny skeleton |
| `.github/workflows/native.yml` | restored Linux/macOS/Windows smoke matrix |
| `.github/workflows/nightly.yml` | restored parser/store/100k/release-build validation |
| `.github/workflows/fuzz.yml` | restored parser robustness regression smoke |
| `.github/workflows/release.yml` | restored native release-build preflight |
| `docs/iteration_reports/nekotui-rs-iteration-7-report.md` | this report, shipped inside the result archive |

No dependency was added and no Cargo package topology was changed.

## 4. Important architectural decisions

- **Groups remain store-owned revisioned state.** Kind/URL changes are transactional with the group row; TUI does not synthesize a parallel group model.
- **Cursor-down means a snapshot of the active projection.** The daemon receives stable server ID + sort enum, never a row index; list mutation after start does not reinterpret already-selected rows.
- **Test confidence is explicit state, not color-only UI metadata.** `Reachable` is persisted so daemon/embedded/UI agree and cleanup logic does not mistake relaxed success for failure.
- **Cancellation is operation-scoped.** The UI uses operation kind + scope and reuses the existing cancellation token registry instead of introducing TUI-local task ownership.
- **Legacy decoding stays bounded.** Encoding scoring is prefix-bounded and only one legacy candidate is fully materialized.
- **TUN privilege is isolated from Primary/AUX.** Linux capabilities are never placed on the ordinary sing-box executable used by non-TUN planes.
- **Xray selection will be semantic, never error-driven.** This avoids masking DNS/credential/runtime failures and keeps test/runtime behavior deterministic.
- **Reference implementations are behavioral evidence, not a source tree to merge.** Go/Throne code was inspected and translated only where it fits the Rust handbook boundaries.

## 5. Checks

### 5.1 Executed in this artifact environment

| Command | Status | Result / reason |
|---|---|---|
| `python3 scripts/verify-static.py` | **passed** | `51 passed, 0 failed`; includes TOML/YAML parse, architectural markers, bounded queue/ring limits, new iteration-7 invariants, gross Rust delimiter scan and 100k SQLite summary smoke |
| `PYTHONPYCACHEPREFIX=/tmp/nekors-pycache python3 -m py_compile scripts/verify-static.py` | **passed** | verifier syntax valid; cache redirected outside repo |
| `sh -n scripts/install.sh` | **passed** | POSIX shell syntax valid |
| host Python parse of repository TOML + five workflow YAML files | **passed** | all parsed successfully |
| CP1251/CP1252 table cardinality sanity | **passed** | both decoder tables contain 128 high-byte mappings |
| artifact tree cache scan | **passed** | no `target`, `dist`, `node_modules` or repository `__pycache__` present |

The 100k SQLite smoke in the last verifier run completed in approximately **218 ms** in this artifact container. It is only a structural/performance smoke, not a release benchmark acceptance result.

### 5.2 Native Rust/product checks

This environment has **no `cargo`, `rustc`, `rustfmt`, `clippy-driver`, `just`, `sing-box` or `xray` executable**. Therefore the following are **not-run**, not passed:

| Command | Status | Exact reason |
|---|---|---|
| `cargo fmt --all -- --check` | **not-run** | `cargo`/`rustfmt` unavailable in artifact environment |
| `cargo check --workspace --all-targets --locked` | **not-run** | `cargo`/Rust toolchain unavailable |
| `cargo test --workspace --locked` | **not-run** | `cargo`/Rust toolchain unavailable |
| `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings` | **not-run** | Cargo/Clippy unavailable |
| `just verify-fast` | **not-run** | `just` and Rust toolchain unavailable |
| live sing-box test probes | **not-run** | `sing-box` unavailable |
| Linux/macOS privileged TUN smoke | **not-run** | requires native OS privilege boundary and sing-box |
| Xray live sidecar verification | **not-run / not applicable** | runtime implementation intentionally pending |

Compilation is therefore **not claimed** as evidence for this artifact. The first native compiler/test output from the resulting tree should be treated as the next evidence and fixed before broadening the next slice.

## 6. Exact build / run / manual verification commands

From the repository root on a machine with Rust 1.98.1 toolchain, `just`, and normal native prerequisites:

```sh
just setup
just verify-fast
just run-embedded
```

For the full repository verification after fast checks are green:

```sh
just verify
```

For daemon/remote mode:

```sh
just run-daemon
# second terminal
just run-remote
```

Manual iteration-7 acceptance after `just run-embedded`:

1. **Groups:** press `G`, select a group, press `e`; edit name, `Tab` to URL, `Alt+Space` to toggle manual/subscription, `Ctrl+Enter` to save. Reopen and verify kind/URL; reorder, switch and delete still work.
2. **Cursor tests:** put the cursor in the middle of a group and press `l`; confirm rows above it do not change to `testing…`. Repeat with `s`. Verify `L`/`S` still cover all groups.
3. **Cancel/highlight:** while `l`, `L`, `s` or `S` is running, verify that exact toolbar action is highlighted; press the same key again and verify cancellation without wiping already-completed results.
4. **Confidence colors:** verify permissive-only reachability displays blue and a strict success displays green. A relaxed speed-only result should show the measured download value in blue.
5. **Encoding:** import representative UTF-16LE/BE and Windows-1251 files (including a large file with a sparse bad control byte); verify textual import proceeds and warnings report normalization/sanitization instead of binary rejection.
6. **TUN:** press `t`. On Linux with `pkexec` + libcap, authorize the TUN-only copy once, toggle/reconfigure TUN several times and confirm no repeated authorization while the sing-box source binary is unchanged. On macOS, authorize once and repeat TUN toggles/settings changes in the same NekoTUI process; confirm the sudo lease is reused.
7. **Privilege separation:** on Linux, verify Primary/AUX process executable path is the normal resolved sing-box while TUN uses the private `.tun-capability/sing-box-tun` copy.
8. **Remote parity:** repeat group edit and cursor-down tests through `just run-daemon` + `just run-remote` to confirm wire-order/scope behavior matches embedded mode.

## 7. Known limitations

- **Xray fallback runtime is not implemented yet.** The correct canonical-model/classifier boundary is now fixed by ADR-0015; implementing a sidecar before preserving Xray-only semantics would be incorrect.
- Native Rust compile/fmt/clippy/tests were not executable in this artifact environment, so source-level changes still require the native rerun above.
- Linux one-time file capabilities depend on `getcap`/`setcap`/`pkexec`, filesystem capability support and local policy. The existing narrow elevated fallback remains for incompatible environments and requires native validation.
- macOS sudo-ticket behavior requires a real macOS session to validate password-prompt UX and sleep/wake/timeout behavior.
- Windows TUN helper hardening remains outside this iteration and still requires Windows-native work.
- The relaxed HTTP endpoints are external network probes; captive portals/interception can produce blue reachability, intentionally. Only the stricter tier becomes green.
- Full committed Ratatui golden coverage against the 185x46 reference screenshot and 80x24/modal variants remains incomplete; this iteration changed only the requested active-test visual state rather than performing a broad UI rewrite.
- The restored workflow files are scaffolding; they have not been executed by GitHub Actions from this artifact environment.

## 8. What matters for the next iteration

1. **Consume native `just verify-fast` output first** and fix any compile/rustfmt/Clippy fallout before adding more cross-cutting behavior.
2. **Implement the Xray migration in ordered slices:** canonical fields + parser fixtures -> `RequiredBackend` classifier -> persistence/dedupe semantics -> Xray resolver/config validation -> bounded loopback sidecar supervisor -> same backend path in tester -> TUN/runtime integration.
3. Port representative backend-classifier fixtures from `nekotui_go_v162` so XHTTP/FinalMask/vision-udp443/selected cipher/fingerprint cases have deterministic sing-box-vs-Xray expectations.
4. Perform Linux and macOS native TUN acceptance, including repeated toggles/reconfiguration, update/replacement of sing-box, denied authorization and filesystem-without-capabilities fallback.
5. Add Ratatui `TestBackend` goldens for active `l/L/s/S`, blue/green test result cells and group edit modal at the canonical 185x46 layout.
6. Continue handbook release hardening only after native correctness is green; do not trade huge-list performance for convenience allocations in projection/test paths.
