# nekotui-rs — iteration 10 report

**Status: PARTIAL**

Baseline for this follow-up: the previously delivered `nekotui-rs-iteration-10-result.zip`.
This is a continuation of iteration 10, not a new iteration number.

Reference roles:

- `docs/architecture/implementation-foundation-handbook-v1.md` — architectural constitution.
- `nekotui_go_v162.zip` — behavioral/compatibility reference, especially backend classification, Xray sidecar intent, details UI and field cases. It was not copied wholesale.
- `it10_test.md` — native macOS test evidence supplied after the first iteration-10 artifact.
- Xray Project X transport/outbound documentation — current upstream contract check for the auxiliary renderer.

The requested source changes are implemented. Status remains **PARTIAL** because this artifact environment has no Rust toolchain (`cargo`, `rustc`, `rustfmt`, `clippy`, `just` are absent), so native Rust gates could not be rerun after the fixes. Focused structural checks, installer/release smoke tests and all non-workflow repository static invariants pass. The authoritative baseline still has no `.github/workflows`, leaving two unrelated workflow-only verifier failures.

## What was done

### Native test regressions from `it10_test.md`

The supplied native run exposed one warning and two real importer regressions:

- `crates/neko-tui/src/server_details.rs`: `format` was unnecessarily public and triggered `unreachable_pub`; it is now `pub(crate)`.
- BOM-less short UTF-16LE and UTF-16BE were incorrectly rejected as binary. ASCII UTF-16 can be byte-valid UTF-8 because NUL is legal, so the alternating-NUL UTF-16 heuristic now runs **before** the UTF-8 fast path.
- The short-sample UTF-16 ratio heuristic no longer uses floor division (`pairs / 10`), which became zero on five-code-unit samples. Ratio products are used instead, with the sample already bounded to 4096 bytes.

Both failing regression tests remain in the Rust suite. Native post-fix execution is still required on the user's Rust machine because the artifact container has no toolchain.

### Two-column selected-server details

The `e` / `v` server-details modal keeps the richer iteration-10 content but now formats every non-empty row as two visibly aligned columns:

- left column: field label, left-aligned;
- stable separator;
- right column: value, also left-aligned from one common visual edge.

A focused regression assertion verifies that all detail rows use the same separator offset. `Y` copy, `E` edit and `D` delete behavior remains unchanged.

### Semantic footer colors, dual core versions and final test summary

The footer event model now carries `FlashSeverity` instead of rendering every event in the same warning color:

- **Neutral** → muted/grey;
- **Success** → green;
- **Error** → red.

Operation-finished severity is derived from the operation state rather than from string matching. Error modal paths also feed a red footer event. Informational start/cancel/switch notifications use neutral grey; completed user actions continue to use success green.

When no event is active and no test is running, the right side of the help footer now shows both core versions in muted grey:

`sing-box <version> · xray <version>`

Latency and speed completion messages now preserve the useful terminal counters instead of collapsing to “complete”:

`<kind> complete · completed/total · light N · full M`

`light` is the weaker discovery/reachable class (blue while progress is active); `full` is the stricter available class (green while progress is active). During an active test the progress footer remains persistent and still prevents the idle help/version footer from returning.

### Deterministic auxiliary Xray backend

Iteration 10 now contains a coherent first Xray runtime slice instead of merely packaging an unused binary.

`RequiredBackend { SingBox, Xray }` is derived from canonical server semantics before runtime startup. It is not selected because a sing-box attempt happened to fail. This preserves the handbook/Go invariant that backend selection is deterministic and that tests and live connections take the same engine path.

Currently represented Xray-required semantics include:

- VLESS `flow=xtls-rprx-vision-udp443`;
- Shadowsocks `chacha20-poly1305` and `xchacha20-poly1305`, which Xray accepts while the current sing-box mapping does not treat those aliases as native methods;
- Xray-only TLS fingerprint forms (`unsafe`, `randomizednoalpn`, `hello*`) on canonical protocols where those semantics are preserved.

Ordinary VLESS/VMess/Trojan/SS/HY2/TUIC/SOCKS remain sing-box by default. In particular, plain Hysteria2 deliberately remains sing-box, matching the Go reference: the Go implementation routes HY2 through Xray only when an Xray-only semantic such as a valid FinalMask is actually present. The Rust canonical model does not yet preserve FinalMask, so inventing `HY2x` from unrelated fields would be incorrect.

The compact server projection now persists `runtime_backend` through SQLite migration `0003_runtime_backend.sql`. Existing rows are backfilled once from canonical `spec_json`. Large-list rendering therefore does not deserialize every full spec merely to decide whether to append an `x` badge.

The TUI protocol badge appends `x` whenever the persisted backend is Xray, for example `VLESSx` or `SSx`. The logic is generic, so `HY2x` will appear automatically once a future typed FinalMask/Xray-HY2 canonical migration can classify it honestly.

### Xray sidecar topology and lifecycle

For an Xray-required **Primary** or server test:

1. resolve the configured/bundled development Xray executable;
2. generate an owner-private Xray config;
3. validate it with bounded `xray run -test -config`;
4. start Xray and require its loopback SOCKS listener within a bounded deadline;
5. feed that local SOCKS endpoint into the existing sing-box compiler/runtime;
6. keep sing-box as the sole owner of user-facing SOCKS, TUN, routing, process rules and accounting;
7. stop/replace the Xray child on runtime stop, backend replacement or child failure.

This is intentionally an **indirect** fallback: Xray is only an auxiliary egress sidecar. It does not become a second routing/control plane.

Latency/speed testing uses the same sidecar bridge as a live Xray-backed Primary, eliminating “tests on one backend, connect on another” drift. Xray config files/directories use owner-only permissions on Unix, process output is bounded/redacted, validation/readiness are bounded, and an unexpected Xray child exit tears down dependent runtime planes rather than leaving a misleading half-live state.

Xray-backed AUX connections remain fail-closed in this follow-up. Supporting multiple independent Xray sidecars inside the current single AUX aggregate is a separate topology/lifecycle change and was not hidden behind a local workaround.

### Xray renderer and current upstream contract check

The renderer covers the subset already represented losslessly by the Rust canonical model: VLESS, VMess, Trojan, Shadowsocks and the future-ready Hysteria2 renderer path, with RAW, WebSocket, gRPC and HTTPUpgrade, plus TLS/REALITY where compatible.

The current official Project X documentation was rechecked on 2026-09-08. It documents transport methods `raw`, `xhttp`, `mkcp`, `grpc`, `websocket`, `httpupgrade`, and `hysteria`; TLS/REALITY as transport security; and FinalMask as additional transport configuration. It also documents current flattened outbound settings for VLESS, VMess and Shadowsocks. The Rust renderer therefore does not pretend that legacy HTTP/H2, XHTTP, mKCP or FinalMask are covered by the existing `Transport` model.

No Xray version pin was silently changed in this UX/runtime follow-up. Upstream currently also publishes newer pre-releases; changing the pinned/supply-chain version and reviewed hashes belongs to the release dependency process, not to this UI/backend patch.

### Development/release Xray availability

`just run` / `just dev` paths now require both pinned upstream tools and export both `NEKOTUI_SING_BOX` and `NEKOTUI_XRAY`. The stable development daemon launcher inherits both paths, so Temporary and Background owners resolve the same tool set.

The existing Unix/PowerShell release installers already require and stage `bin/xray` alongside `bin/sing-box`, and the installed launcher exports the versioned Xray path. This follow-up wires the runtime to that packaged binary instead of leaving it inert.

### Previous iteration-10 work retained

The earlier iteration-10 changes remain intact: detailed server view/copy actions, versioned full-config JSON backup/restore, deduplicated toolbar rows, staged malformed-config import recovery, deterministic GeoIP provider priority and associated ADR/handbook updates.

## Changed / new files in this follow-up

| Path | Change and reason |
|---|---|
| `CHANGELOG.md` | Records native-test fixes, two-column details, footer semantics and initial Xray runtime slice. |
| `README.md` | Documents current footer/backend behavior and known Xray canonical gaps. |
| `bins/nekotui/src/main.rs` | Resolves optional Xray, passes it to runtime and reports version. |
| `bins/nekotuid/src/main.rs` | Same Xray lifecycle/version wiring for Background engine. |
| `crates/neko-control/src/app.rs` | Final test summaries include completed/light/full counts. |
| `crates/neko-control/src/catalog.rs` | Compact-summary compatibility with persisted backend field. |
| `crates/neko-domain/src/dto.rs` | `InfoSnapshot` carries optional Xray version. |
| `crates/neko-domain/src/server.rs` | `RequiredBackend`, semantic classifier and source accessor; classifier regression tests. |
| `crates/neko-import/src/lib.rs` | End-to-end Xray-required VLESS classification regression. |
| `crates/neko-import/src/normalize.rs` | Preserves represented Xray-only flows/fingerprints/SS methods instead of rejecting before classification. |
| `crates/neko-import/src/source.rs` | Fixes BOM-less short UTF-16LE/BE ordering and ratio heuristic. |
| `crates/neko-platform/src/config.rs` | Optional `xray_path` with serde-default backward compatibility. |
| `crates/neko-runtime/src/lib.rs` | Private Xray module with narrow resolver/info exports. |
| `crates/neko-runtime/src/xray/mod.rs` | New Xray resolver, private config renderer, validation, sidecar lifecycle and loopback bridge. |
| `crates/neko-runtime/src/tester.rs` | Xray-required tests use the same sidecar + sing-box bridge path. |
| `crates/neko-runtime/src/coordinator.rs` | Xray-backed Primary lifecycle, fail-closed AUX, process bypass and child-failure handling. |
| `crates/neko-store/migrations/0003_runtime_backend.sql` | Persists compact backend projection. |
| `crates/neko-store/src/migrations.rs` | Schema v3 registration/backfill. |
| `crates/neko-store/src/catalog.rs` | Computes backend on draft persistence. |
| `crates/neko-store/src/actor.rs` | Reads/writes `runtime_backend` in compact summaries. |
| `crates/neko-tui/src/server_details.rs` | `pub(crate)` warning fix and aligned two-column details. |
| `crates/neko-tui/src/state.rs` | Semantic footer severity state/TTL. |
| `crates/neko-tui/src/app.rs` | Maps operation/error/informational events to semantic severity; carries Xray version. |
| `crates/neko-tui/src/render.rs` | Grey dual-core version footer and severity colors. |
| `crates/neko-tui/src/table.rs` | Generic `x` backend suffix on protocol badges. |
| `scripts/run-dev.sh` | Dev owner/daemon launcher receives pinned Xray alongside sing-box. |
| `justfile` | Dev/run recipes depend on both upstream cores. |
| `scripts/verify-static.py` | Follow-up invariants for Xray, footer, UTF-16 and dev provisioning. |
| `docs/adr/ADR-0015-xray-indirect-fallback.md` | Records implemented classifier/sidecar boundaries and remaining canonical gaps. |
| `docs/architecture/implementation-foundation-handbook-v1.md` | Clarifies developer/packaged Xray override semantics. |
| `docs/release.md` | Documents Xray as deterministic auxiliary sidecar rather than inert packaged tool. |
| `docs/iteration_reports/nekotui-rs-iteration-10-report.md` | This updated report. |

The original iteration-10 backup/import/GeoIP/parser files not listed above remain part of the full result archive and are still described by the previous sections of this report.

## Important architectural decisions

### Backend selection is semantic, not error-driven

A failed sing-box connection is not evidence that Xray is the correct engine. Credentials, DNS, censorship, server downtime and local configuration can all produce the same runtime symptom. `RequiredBackend` is therefore derived before execution from typed canonical semantics and persisted as a compact projection.

### Xray stays behind sing-box

The Xray sidecar exposes only a loopback SOCKS egress. sing-box remains the common routing/TUN/accounting/process-policy plane, which keeps Temporary/Background behavior and observability coherent and avoids duplicating the whole runtime coordinator.

### Do not classify semantics the Rust model does not preserve

The Go reference can classify XHTTP/splitHTTP, FinalMask and mKCP because its canonical server object preserves those fields. The Rust model currently does not. This iteration explicitly leaves those cases unsupported instead of classifying from opaque raw JSON/URI text and risking a badge/runtime mismatch.

### Large-list backend badges must not require full-spec decoding

The Xray decision is persisted in `servers.runtime_backend`, and `ServerSummary` carries it directly. Migration cost is paid once; every frame/list refresh uses the compact projection.

### Tests and live Primary share the same backend path

An Xray-required server is tested by Xray sidecar → local SOCKS → sing-box test proxy, matching the live Primary topology. This prevents false-positive tests caused by a different runtime mapper.

## Checks

| Command / check | Status | Result / reason |
|---|---|---|
| User native `cargo check --workspace --all-targets --locked` on pre-fix artifact | **passed with warning** | Exposed `unreachable_pub` in `server_details.rs`; source fixed to `pub(crate)`. |
| User native `cargo test --workspace --locked` on pre-fix artifact | **failed** | `neko-import`: 35 passed / 2 failed; both BOM-less short UTF-16 regressions fixed in source/tests. This is pre-fix evidence, not a post-fix pass. |
| `python3 /tmp/verify_iter10_followup.py` | **passed** | **32/32** focused follow-up assertions. |
| `TERM=xterm python3 scripts/verify-static.py` | **failed overall** | Completed: **67 passed, 2 failed**. Only failures are the pre-existing absence of workflow YAML and therefore the release-workflow invariant. All non-workflow follow-up invariants passed. |
| `sh -n scripts/install.sh scripts/run-dev.sh scripts/test-install-sh.sh scripts/test-release-packaging.sh` | **passed** | Shell syntax. |
| `sh scripts/test-install-sh.sh` | **passed** | `install.sh smoke: PASS`. |
| `sh scripts/test-release-packaging.sh` | **passed** | `release packaging smoke: PASS`; package still requires both sing-box and Xray. |
| static 100k compact SQLite summary inside verifier | **passed** | 100,000 rows; ~235.7 ms in this artifact container. Informational only, not a controlled benchmark. |
| `git diff --no-index --check <baseline> <worktree>` | **passed for whitespace errors** | No trailing-whitespace/error diagnostics after cleanup; command returns nonzero because the trees intentionally differ. |
| `cargo fmt --all -- --check` | **not-run** | `cargo` / `rustfmt` are absent in this environment. |
| `cargo check --workspace --all-targets --locked` | **not-run post-fix** | `cargo` / `rustc` are absent. |
| `cargo test --workspace --locked` | **not-run post-fix** | `cargo` / `rustc` are absent. |
| `cargo test --workspace --locked --all-features` | **not-run post-fix** | Toolchain absent; required to cover default-off `full-parallel-tests`. |
| `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings` | **not-run** | `cargo` / `clippy` are absent. |
| `cargo deny check` | **not-run** | `cargo-deny` is absent. |
| `just dev` | **not-run** | `just` and Rust toolchain are absent. |
| `shellcheck scripts/*.sh` | **not-run** | `shellcheck` absent; shell syntax and project smoke scripts passed instead. |

The workflow-only static failures were not “fixed” by copying CI from another archive; the user-defined baseline remains authoritative.

## Exact build / run / native verification commands

On the normal development Mac/Linux machine:

```sh
rustc --version
cargo --version
just upstreams
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo test --workspace --locked
cargo test --workspace --locked --all-features
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo deny check
TERM=xterm python3 scripts/verify-static.py
just dev
```

Release-oriented gate:

```sh
just release-check
```

## Manual verification

1. `just dev`, select a server, press `e`: labels must share one left edge; values must share a second left edge after the separator. Verify `Y`, `E`, `D` still work.
2. Wait more than 10 seconds without a new event and without a test. Footer must return to key help and show **both** `sing-box` and `xray` versions in muted grey.
3. Trigger a neutral action/start notification, a successful operation and a real error. Footer text should be grey, green and red respectively; each transient event should still expire after the existing TTL.
4. Run latency and speed tests. While active, verify `completed/total`, blue `light` and green `full` counters. On completion, the event must retain `completed/total · light N · full M` for the normal event TTL.
5. Import/connect a normal VLESS node: badge stays `VLESS`, details backend is sing-box.
6. Import a represented Xray-required VLESS with `flow=xtls-rprx-vision-udp443`: badge becomes `VLESSx`, details backend is Xray. Run latency/speed and then connect it as **Primary**; both paths must work through the Xray sidecar while the user-facing runtime remains sing-box-owned.
7. Repeat with an Xray-only Shadowsocks alias (`chacha20-poly1305` or `xchacha20-poly1305`) and verify `SSx` plus test/live parity.
8. Verify ordinary HY2 remains `HY2`, not `HY2x`. A future FinalMask fixture should only become `HY2x` after FinalMask is represented as typed canonical data.
9. Repeat Primary connection in `Engine: Temporary` and `Engine: Background` to confirm both owners resolve the packaged/dev Xray path and expose the same footer version.
10. Stop/replace an Xray-backed Primary and verify the sidecar exits. If the Xray child is killed externally, the dependent runtime must fail/stop rather than continue reporting a healthy Primary.

## Known limitations

- Native Rust post-fix compile/test/fmt/clippy was not possible in this artifact environment. The supplied pre-fix native failures have been addressed structurally, but they must be rerun on the user's Rust machine.
- The authoritative baseline still has no `.github/workflows`, so the full static verifier remains red on two workflow-only invariants.
- Xray support is intentionally **not complete Go parity** yet. The Rust canonical model still lacks typed XHTTP/splitHTTP, FinalMask and mKCP semantics; these cannot be classified/rendered safely until preserved through parser, dedupe, persistence and export.
- Because FinalMask is not yet canonical, ordinary Hysteria2 stays sing-box. The generic badge machinery is ready for `HY2x`, but this iteration refuses to fake that decision.
- Xray-backed AUX is fail-closed. Supporting independent sidecars for arbitrary AUX composition requires explicit topology, lifecycle and accounting work.
- The runtime journal does not yet have a distinct Xray-sidecar record. Owner startup recovery still treats process-local Xray state as non-recoverable and should be expanded before claiming crash-recovery parity with the primary sing-box slots.
- The Xray version probe follows the existing sing-box synchronous startup-inspection pattern; sidecar config validation and readiness are bounded.
- No dependency pin was changed here. Xray upstream currently publishes newer pre-releases, but updating pinned version/hashes should go through the release supply-chain review instead of being silently folded into this behavioral patch.

## What matters for the next iteration

First close the native macOS gate on this exact archive and smoke one `VLESSx` and one `SSx` in both Temporary and Background engines. If that is clean, the next coherent Xray step is not “route more things to Xray” heuristically; it is to extend the canonical model/import/export path for XHTTP/splitHTTP and FinalMask (then mKCP where lossless), add Go-derived field fixtures, and only then enable the corresponding classifier branches and `HY2x` cases. Xray-backed AUX and explicit sidecar journaling should follow as separate runtime-lifecycle work.
