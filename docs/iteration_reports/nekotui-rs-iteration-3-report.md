# nekotui-rs — iteration 3 report

**Status: PARTIAL**

**Project:** `nekotui-rs`  
**Iteration:** 3  
**Primary baseline:** `nekors_v2.zip`  
**Architecture authority:** `docs/architecture/implementation-foundation-handbook-v1.md` + accepted ADRs  
**Behavioral reference:** `nekotui_go_158.zip`  
**UX references:** `nekotui.png`, `nekors-2-screen.png`

## 1. Input roles and baseline audit

- `nekors_v2.zip` — **primary baseline**. All source changes in this iteration are based on this archive.
- `nekotui_go_158.zip` — **behavioral reference only**. It was used to verify observable TUN/test/system-proxy/effects behavior, not copied as architecture.
- `nekotui.png` — **Go visual reference**.
- `nekors-2-screen.png` — **current Rust visual evidence**.
- Repository handbook + ADRs — **normative architecture constitution**.

The baseline audit corrected an important assumption in the task: the Rust tree was not purely mocked at the runtime boundary. It already contained a real external sing-box coordinator, generated configs, Primary/AUX/TUN supervisors, bounded public SOCKS allocation, config preflight, runtime journals and Linux/macOS system-proxy snapshot/restore. It also already had the intended two-sing-box TUN shape: the unprivileged Primary exposes an internal loopback SOCKS bridge and the privileged TUN sing-box forwards through that bridge.

Iteration 3 therefore does not replace that architecture. It closes the missing data-plane/test/safety/UI behavior around it and keeps the live-runtime ownership model intact.

## 2. What was done

### 2.1 Real isolated sing-box latency and speed tests

Added a runtime-owned `ServerTester` that launches a disposable sing-box for each runtime-compatible `ServerSpec` rather than probing the remote endpoint directly or forcing the user's selected runtime to change.

For each tested server it now:

- creates a private temporary test directory/config;
- reserves an ephemeral loopback port, compiles a sing-box `mixed` inbound, and runs `sing-box check` before start;
- starts a disposable sing-box and waits for local readiness with bounded retries;
- sends HTTP(S) probes through that local sing-box, so the imported protocol/TLS/transport actually participates in the test;
- kills/reaps the disposable process and removes its test config afterward;
- propagates cancellation without changing the selected Primary/TUN/AUX runtime.

Latency mode uses the reference-style `generate_204` targets (Google/Cloudflare), an 8-second per-request bound, and operation concurrency 32.

Speed mode now follows the Go reference shape much more closely: short best-effort latency metadata, Cloudflare 8 MiB + 16 MiB download attempts, 8 MiB streaming upload, 256 KiB warmup, 512 KiB minimum measured sample and a 2 MiB tail measurement window. The whole per-server speed session is bounded to 12 seconds; speed succeeds when either download or upload produces a usable measurement. Operation concurrency is 3.

`l`/`L` and `s`/`S` now cover current/all-group scopes through the same isolated test backend. Unsupported imported protocols fail explicitly instead of being misclassified by raw TCP reachability.

### 2.2 Test operation semantics

`OperationRegistry` now has a test scope key. A second latency/speed operation for the same scope returns `test_busy` with the existing operation id while unrelated scopes may proceed concurrently. Cancellation is propagated into per-server probes; if cancellation arrives while a row is being tested, its previous test status/measurements are restored instead of leaving a misleading `running` state.

The API now supports speed tests for `AllGroups`, and the TUI `S` action uses it. The compatibility path for active connected servers is retained.

### 2.3 Runtime child crash detection and dependent teardown

The runtime coordinator now polls child liveness every 500 ms.

- Unexpected **Primary** exit marks Primary/runtime failed, clears applied connections, stops TUN and AUX dependents, and publishes the updated runtime/journal snapshot.
- Unexpected **TUN/AUX** exit marks that plane failed and degrades the overall runtime while leaving a healthy Primary alive.
- Finished child state also cleans supervisor log/privilege-refresh tasks and stale config files.

This closes the previous stale-state failure where the UI/control layer could continue to believe a dead sing-box was running.

### 2.4 System proxy: transactional enable, crash rollback, macOS authorization

System-proxy enable is now a transaction around the existing exact snapshot/applied-state ownership journal:

1. capture `before`;
2. apply SOCKS;
3. serialize/store both `before` and the exact applied state;
4. if apply/serialization/journal commit fails, restore `before` when ownership can still be proven.

The runtime event bridge checks ownership after Primary stops/fails and calls the normal conditional restore path. This means an owned system proxy is no longer left pointing at a dead local SOCKS listener after an unexpected Primary exit.

On macOS, writes now follow the Go reference's administrator-authorized `osascript -> do shell script -> /usr/sbin/networksetup` path instead of assuming unprivileged `networksetup` mutation. Existing authenticated SOCKS proxy states are rejected before mutation because `networksetup` cannot provide the password required for an exact rollback; silently destroying such a configuration would violate the ownership/restore contract.

Windows native system-proxy remains fail-closed and is not claimed implemented by this iteration.

### 2.5 TUN / sing-box compatibility

The existing two-sing-box TUN topology was retained and verified in source:

- Primary owns the imported remote credentials and the public SOCKS listener;
- when TUN is enabled, Primary also exposes `127.0.0.1:2208` as an internal SOCKS bridge;
- the privileged TUN sing-box owns the TUN interface/routing only and uses a SOCKS outbound to that Primary bridge;
- apply order remains Primary -> AUX -> TUN, so TUN never starts before its dependency.

Generated TUN routing was updated for pinned sing-box 1.13.x ICMP semantics: ICMP is matched by `network: "icmp"`, not by the sniffed `protocol` field.

The persisted rule model still has `GeoIp`/`Geosite`, but sing-box removed the legacy config fields. Emitting them would create a delayed runtime failure. ADR-0011 therefore keeps stored/imported data round-trippable but makes enabled legacy geo rules fail closed during runtime compilation until a trusted rule-set source/cache/integrity/offline lifecycle is implemented.

### 2.6 TUI visual parity fixes

The Go reference was inspected rather than using the screenshot as a timing guess:

- server/log content is split exactly in half before the one-line footer (`server = available/2`, log receives the remainder);
- starfield mutation is no longer tied to every animation frame: only one cohort shifts every 10 seconds, so individual stars are much more stable;
- first meteor starts after about 600 ms, then repeats every 16 seconds for about 1.2 seconds, beginning around 91-98% of the width near the upper-right and travelling diagonally down-left;
- Rust still respects the handbook's stricter <=12 FPS effects cap; during idle periods the TUI only requests an effects redraw about every 500 ms;
- decoration is painted only into blank buffer cells after normal panels, and before modals, so it does not overwrite server/log text.

### 2.7 Upstream-sensitive checks

Current official sing-box documentation was rechecked because the generated config depends on versioned upstream behavior:

- `mixed` inbound is documented as SOCKS4/SOCKS4a/SOCKS5 + HTTP;
- route `network` supports `icmp` from sing-box 1.13;
- legacy `geoip`/`geosite` fields were deprecated in 1.8 and removed for the 1.12 migration path;
- repository pin remains sing-box `1.13.21`.

Primary references:

- <https://sing-box.sagernet.org/configuration/inbound/mixed/>
- <https://sing-box.sagernet.org/configuration/route/rule/>
- <https://sing-box.sagernet.org/configuration/rule-set/source-format/>

### 2.8 CI scaffold restored from the actual supplied baseline

The supplied `nekors_v2.zip` had no `.github/workflows` directory although the repository handbook/static verifier expects it. Restored five no-floating-third-party-action workflow skeletons for source CI, native matrix, nightly, fuzz-smoke and release preflight. This is baseline repair, not evidence that hosted CI ran in this artifact environment.

## 3. Changed / new files

| Path | Change / reason |
|---|---|
| `crates/neko-runtime/src/tester.rs` | new disposable per-server sing-box test backend; latency/speed probes, cancellation, cleanup, bounded timing |
| `crates/neko-runtime/Cargo.toml` | use existing workspace `reqwest`/`futures-util` in runtime crate; no new dependency family/version added |
| `crates/neko-runtime/src/lib.rs` | export server-test mode/result/backend |
| `crates/neko-runtime/src/coordinator.rs` | attach tester to runtime handle; 500 ms child health loop; Primary/TUN/AUX crash state transitions |
| `crates/neko-runtime/src/supervisor.rs` | nonblocking child exit polling and cleanup |
| `crates/neko-runtime/src/singbox/compiler.rs` | isolated test config; current ICMP matcher; fail-closed legacy GeoIP/Geosite capability validation + tests |
| `crates/neko-runtime/src/singbox/validator.rs` | 5 s `sing-box check` timeout, kill-on-drop, stronger secret redaction |
| `crates/neko-control/src/operation_registry.rs` | same-scope `test_busy` semantics + unit tests |
| `crates/neko-control/src/app.rs` | isolated latency/speed orchestration, all-group speed, cancellation restoration, transactional system proxy, Primary-crash restore bridge |
| `crates/neko-platform/src/system_proxy.rs` | administrator-authorized macOS writes; exact-rollback guard for authenticated existing SOCKS state |
| `crates/neko-api/src/server.rs` | accept `Speed + AllGroups` test request |
| `crates/neko-api/src/client.rs` | embedded/remote `start_speed_all` client path |
| `crates/neko-tui/src/app.rs` | elapsed-time effects clock, idle/high-rate cadence, `S` -> all-groups speed |
| `crates/neko-tui/src/layout.rs` | reference half server / half log split + regression test |
| `crates/neko-tui/src/effects.rs` | stable star cohorts + periodic upper-right meteor under 12 FPS cap + timing tests |
| `crates/neko-tui/src/render.rs` | render decoration after normal panels and before modals, only into blank cells |
| `docs/adr/ADR-0011-singbox-geo-rule-set-migration.md` | accepted fail-closed migration decision for removed sing-box GeoIP/Geosite fields |
| `.github/workflows/ci.yml` | source validation workflow skeleton |
| `.github/workflows/native.yml` | Linux/macOS/Windows native smoke matrix skeleton |
| `.github/workflows/nightly.yml` | nightly parser/store/100k/release smoke skeleton |
| `.github/workflows/fuzz.yml` | parser robustness/fuzz-smoke workflow skeleton |
| `.github/workflows/release.yml` | tag/manual release-build preflight skeleton |
| `README.md` | iteration-3 runtime/test/UI state and remaining gates |
| `CHANGELOG.md` | iteration-3 unreleased summary |
| `docs/iteration_reports/nekotui-rs-iteration-3-report.md` | this report, also shipped in the result archive |

## 4. Important architectural decisions

1. **Do not test arbitrary servers by mutating the selected live runtime.** Tests use disposable sing-box sidecars. This preserves the handbook's runtime ownership model and prevents a mass latency/speed operation from disrupting current traffic.
2. **Keep the existing two-sing-box TUN boundary.** Remote credentials remain in unprivileged Primary; privileged TUN is a routing sidecar that talks to Primary over a loopback SOCKS bridge.
3. **System proxy is ownership-sensitive state, not a boolean toggle.** Enable must commit a before/applied journal, and restore is conditional on current OS state still matching what this instance applied.
4. **Unexpected Primary death is a data-plane ownership event.** Dependents are stopped and owned system proxy is restored instead of leaving stale OS routing.
5. **Do not emit removed sing-box fields.** Legacy GeoIP/Geosite data stays stored, but enabled rules fail closed until the rule-set lifecycle is designed. See ADR-0011.
6. **Effects are presentation state only.** Timing changes do not enter catalog/runtime state, and Rust retains the handbook <=12 FPS budget even where the Go implementation redraws faster.

## 5. Checks

### Executed in this artifact environment

| Command | Status | Result / reason |
|---|---|---|
| `python3 scripts/verify-static.py` | **passed** | 20 passed, 0 failed; TOML/workflow parse, bounded queues/rings, placeholder/shell scan, delimiter scan, SQL invariants and 100k compact-catalog smoke |
| 100k compact SQLite smoke inside verifier | **passed / informational** | ~457 ms in this container; not a release performance acceptance result |
| `python3 -m py_compile scripts/verify-static.py` | **passed** | verifier syntax valid; generated `__pycache__` removed before packaging |
| `sh -n scripts/install.sh` | **passed** | POSIX shell syntax valid |
| artifact hygiene scan | **passed** | no `target`, `build`, `dist`, `node_modules`, `__pycache__`, `.pyc` or `.log` payload left in result tree |

### Native Rust / sing-box / OS checks

The artifact environment has **no `rustc`, `cargo`, `rustup`, `just`, `cargo-deny` or `sing-box` executable**. Therefore the following are **not-run**, not passed:

| Command | Status | Reason |
|---|---|---|
| `cargo fmt --all -- --check` | **not-run** | Rust toolchain unavailable |
| `cargo check --workspace --all-targets --locked` | **not-run** | Cargo unavailable |
| `cargo test --workspace --locked` | **not-run** | Cargo unavailable |
| `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings` | **not-run** | Cargo/Clippy unavailable |
| `cargo deny check` | **not-run** | cargo-deny unavailable |
| `RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked` | **not-run** | Cargo unavailable |
| `cargo run -p xtask --locked -- upstream-check` | **not-run** | Cargo unavailable |
| real generated-config `sing-box check` | **not-run** | pinned sing-box cannot be built/fetched by repository tooling here |
| disposable latency/speed probe against a real imported server | **not-run** | requires built Rust product + sing-box + network |
| macOS/Linux TUN + system-proxy rollback smoke | **not-run** | target OS/elevation/data-plane environment unavailable |
| Ratatui screenshot/manual visual acceptance | **not-run** | Rust product cannot be launched interactively here |

`PARTIAL` status is used specifically because the source-level implementation cannot be honestly promoted to native/build-validated without those checks.

## 6. Exact build / run commands

From the repository root on the developer machine:

```sh
just setup
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo test --workspace --locked
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo deny check
RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked
cargo run -p xtask --locked -- upstream-check
python3 scripts/verify-static.py
```

Interactive embedded mode with the pinned sing-box:

```sh
just run-embedded
```

Daemon/remote parity:

```sh
just run-daemon
# second terminal
just run-remote
```

Large-catalog smoke after normal tests are green:

```sh
just bench-large
```

## 7. Manual verification checklist

### 7.1 Primary SOCKS and real traffic

1. Start `just run-embedded` and import a known-good supported server.
2. Select/connect it with `Enter`.
3. Read the assigned Primary SOCKS port from the header/runtime-info view. The preferred port is 2080, but a free port in the bounded range is expected when 2080 is occupied.
4. From another terminal verify actual traffic through that local SOCKS endpoint:

```sh
curl --socks5-hostname 127.0.0.1:<PORT> \
  -o /dev/null -sS -w '%{http_code}\n' \
  https://www.gstatic.com/generate_204
```

Expected HTTP status: `204`. Verify Primary traffic counters increase.

### 7.2 Isolated latency/speed tests

- `l` — current group latency.
- `L` — all groups latency; verify at most 32 concurrent test sidecars and cancellation with `Esc`/operation cancel path.
- `s` — selected server speed even if that server is not the current Primary.
- `S` — all groups speed; verify bounded concurrency 3 and download/upload columns update.
- While a test runs, start another test for the same scope and verify `test_busy`; unrelated scope should remain allowed.
- Verify the currently connected Primary does not change during any test.

### 7.3 TUN two-sing-box topology

1. Keep a working Primary connected, press `t`, complete the administrator prompt.
2. Runtime info/log must show **Primary Running + TUN Running**. With no AUX, OS process inspection should show the unprivileged Primary sing-box plus the privileged TUN sing-box.
3. Generate ordinary system traffic without a per-app SOCKS setting and verify the TUN/Primary traffic counters move.
4. Disable `t`; Primary SOCKS should remain usable.

### 7.4 System proxy and rollback

On macOS:

1. Press `o`; approve the administrator prompt.
2. Use `networksetup -listallnetworkservices` and `networksetup -getsocksfirewallproxy <service>` to verify the active SOCKS endpoint equals the app's Primary port.
3. Disable with `o`; verify the exact prior service states are restored.
4. Re-enable, then terminate the Primary sing-box PID externally. Within the 500 ms health-poll interval plus scheduling latency, the runtime should become failed, TUN/AUX should be torn down, and the owned system proxy should be restored rather than left pointing at the dead port.

### 7.5 Visual parity

- Use a wide terminal close to 185x46.
- Verify the area above the one-line footer is split half/remainder between server list and log.
- Observe for at least 20 seconds: stars must not reshuffle several times per second; one cohort changes around every 10 seconds.
- A meteor should appear near the upper-right shortly after startup and then approximately every 16 seconds, moving diagonally down-left for about 1.2 seconds.
- Verify effects never overwrite server/log text or modal content.

## 8. Known limitations / not completed in iteration 3

- **Native validation is still required.** Rust compile/rustfmt/tests/Clippy and real sing-box/TUN/system-proxy runs were not possible in this artifact environment.
- **Internal TUN bridge/controller collision shifting is not complete.** Public Primary/AUX SOCKS ports are bounded/allocated, but bridge/controller defaults still need the handbook's coordinated bounded `+64` shift. Traffic collection currently assumes configured controller ports, so this must be migrated through runtime-plan/observed state rather than patched locally.
- **Mass-test result batching is not yet handbook-optimal.** Probe concurrency is bounded correctly, but DB/catalog/SSE result writes are still per-server. The `32 results or 100 ms` batching requirement should be implemented before calling 100k-server all-tests optimized.
- **Legacy GeoIP/Geosite rule-set migration is intentionally incomplete.** Enabled legacy geo rules fail closed; trusted rule-set sources, cache/update/integrity/offline behavior remain a follow-up.
- **Windows native system proxy remains unsupported/fail-closed**, and the complete Windows TUN helper security boundary is still unfinished.
- Linux system-proxy support remains the existing GNOME `gsettings` backend rather than a desktop-agnostic implementation.
- Speed probes intentionally depend on the same public Cloudflare throughput service family as the Go reference; networks blocking that endpoint can still produce an unavailable speed result even when ordinary proxy traffic works.
- The one-way released Go SQLite migration, complete `doctor --bundle`, signed updater/rollback, signing/notarization and five-target release proof remain broader release-hardening gaps.

## 9. What matters for the next iteration

1. **Consume native evidence first:** run the exact commands above on the macOS developer host and keep the first compiler/test/runtime failure log rather than assuming source review equals validation.
2. **Do a focused field run of the data plane:** one SS/VLESS/HY2 class server, isolated `l/s`, TUN, system proxy, deliberate Primary kill and rollback.
3. **Implement coordinated internal port collision shifting** for TUN bridge/controller ports and expose observed ports to traffic collection/runtime info.
4. **Batch all-server test result persistence/events** at the handbook boundary (up to 32 results or 100 ms) before doing 100k-scale mass-test performance acceptance.
5. **Implement ADR-0011 rule-set lifecycle** only after choosing trusted artifacts/update/integrity/offline semantics; do not reintroduce legacy sing-box fields.
