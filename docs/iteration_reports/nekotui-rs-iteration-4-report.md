# nekotui-rs — iteration 4 report

**Date:** 2026-09-05  
**Status:** PARTIAL

`PARTIAL` is used because the requested source changes and constrained-environment checks are complete, but this artifact environment has no Rust/Cargo/Clippy/rustfmt/just or sing-box executable. Therefore the native Rust test suite, `--locked` build, Clippy, and real `sing-box check`/traffic/TUN/system-proxy smoke could not be executed here and are explicitly **not-run**, not passed.

## 1. Baseline / reference jurisdiction

- **Factual baseline:** `nekotui-rs-iteration-3-result.zip` — iteration 4 was developed from this archive.
- **Behavioral reference:** `nekotui_go_158.zip` — used to compare mapper, generated sing-box configuration, per-server test lifecycle and UI navigation behavior. It was not merged wholesale and does not override the Rust handbook architecture.
- **Architecture constitution:** `docs/architecture/implementation-foundation-handbook-v1.md` plus existing ADRs, especially runtime planes, import normalization, bounded tests, TUI virtualization/log behavior and system-proxy ownership.
- **Older Rust archive:** `nekors_v2.zip` was not used as the current baseline.

## 2. What was done

### 2.1 Cyclic navigation in server list and event log

- Server `Up`/`Down` wraps first ↔ last instead of stopping at the edge.
- Server `PageUp`/`PageDown` also wraps cyclically using the actual server-pane data-row count rather than an approximate terminal-height constant.
- Focused event-log `Up`/`Down`/`PageUp`/`PageDown` wraps through valid tail offsets.
- Log `Home` jumps to the oldest visible window; `End` returns to live tail and resumes follow.
- Page sizes now come from the same half-screen layout used by rendering, so navigation and visible rows use one geometry model.
- When log follow is paused, incoming events increase the tail offset so the same logical viewport stays on screen rather than drifting. The 5000-entry log ring remains bounded.

### 2.2 sing-box 1.12+/1.13 resolver migration

The reported error:

`missing route.default_domain_resolver or domain_resolver ...`

was a real generated-config defect. It also explains the observed “some servers are unavailable” pattern: a node whose remote endpoint is a domain name can be rejected by `sing-box check`, while a numerically addressed node may not exercise the missing resolver requirement.

Iteration 4 now emits the modern resolver model across every generated runtime surface:

- disposable per-server test config: local `direct` DNS server + `route.default_domain_resolver` + outbound `domain_resolver`;
- Primary: explicit route default resolver, proxy outbound resolver and the reference DNS role split;
- AUX: local resolver per auxiliary outbound and route default resolver;
- TUN sidecar: explicit route default resolver while preserving the two-sing-box Primary bridge topology.

Primary DNS is aligned with the Go reference:

- `local` — OS/local-name role;
- `direct` — direct pre-proxy resolver role;
- `remote` — DNS-over-HTTPS `1.1.1.1:443/dns-query`, TLS SNI `cloudflare-dns.com`, explicitly detoured through outbound `proxy`;
- `.local`, `.lan`, `.home`, `.home.arpa` and single-label names stay on the local resolver;
- profile/rule-directed proxied domains use the remote resolver.

Mutable upstream behavior was checked against current official sing-box documentation for Dial Fields, Route/DNS resolver configuration and the 1.12 migration. The repository remains pinned to the existing sing-box 1.13.x policy.

### 2.3 Go-reference compatibility mapper work

The Rust normalization/compiler boundary was extended conservatively rather than converting stored identity data in-place:

- 32-hex compact VLESS/VMess/TUIC UUIDs are accepted by import identity as before but canonicalized to hyphenated UUIDs only when rendering sing-box runtime config;
- `security=xtls` maps to TLS with a stable repair diagnostic;
- VLESS `packetEncoding=none` renders an explicit empty `packet_encoding` (disabled), `xudp` becomes omission/default, and `packetaddr` is preserved;
- Xray `tcp/raw` with `headerType=http` maps to sing-box HTTP transport while preserving host/path, for URI and structured Xray JSON inputs;
- malformed hierarchical credentials such as real-world Hysteria2/Trojan passwords containing unescaped `/` are repaired before URL parsing, following the Go parser’s last-`@` compatibility rule;
- malformed percent escapes remain repaired before hierarchical credential processing;
- uTLS fingerprints are normalized/validated; `randomized` continues to map to `random`;
- Reality public key/short-ID/fingerprint validation remains fail-closed, with default fingerprint where appropriate;
- TLS SNI with a numeric port is stripped only at runtime render; URL/path-like SNI is retained but warned;
- `allowInsecure` is surfaced as a warning;
- Hysteria2 `pinSHA256` is preserved for round-trip but is no longer silently reinterpreted as sing-box `certificate_public_key_sha256` (different semantics in the reference mapper). Pin + insecure TLS is rejected rather than silently dropping the pin;
- Shadowsocks password and SOCKS credential control/replacement characters fail closed;
- unsupported share `FinalMask`/`fm` is explicitly diagnosed rather than silently suggesting stock sing-box support.

No new broad parser heuristic was added for unknown transports/protocols; unsupported semantics continue to fail closed.

### 2.4 Nested Base64 compatibility fixture

The failing `nested-base64` corpus case was traced to the container decoder accepting decoded text only when the *first* decode already looked like URI/JSON/YAML/multiline text. In the fixture, decode level 1 is itself another Base64 token, so recursion stopped early.

`decoded_container_text` now also accepts a probable Base64 token as a nested container. Existing `SourceLimits.max_depth = 4`, entry limits, line limits and byte limits remain authoritative, so this does not create unbounded decoder expansion.

A constrained-environment decode sanity check confirms the supplied fixture is exactly two levels:

1. outer Base64 → another Base64 token;
2. inner Base64 → `vless://...@nested.example.com:443?security=tls#nested`.

The existing Rust corpus assertion remains in place and should now exercise the repaired path when native `cargo test` is run.

### 2.5 Latency/speed test diagnostics and lifecycle

The isolated per-server tester continues to follow the handbook/reference lifecycle:

1. allocate a loopback port;
2. compile a selected-server-only disposable config;
3. write it privately;
4. run `sing-box check` **before** starting the process;
5. start disposable sing-box;
6. wait for the mixed local proxy to bind;
7. issue concurrent strict HTTPS latency probes to the same gstatic/Cloudflare 204 targets used by the Go reference, or the bounded speed session;
8. stop the test process and delete the test directory.

Iteration 4 improves failure evidence:

- child stdout/stderr are drained concurrently so a noisy/failing sing-box cannot block on full pipes;
- process diagnostics are redacted and bounded to 16 KiB, with individual lines capped before retention;
- config/start/readiness/probe errors include captured sing-box diagnostics;
- latency errors retain the exact target URL and HTTP/transport error for each failed target instead of collapsing directly to `unavailable`;
- the first successful strict target still wins, matching reference behavior;
- speed remains independent of strict-latency success, preserving iteration-3 behavior.

The data plane still uses the sing-box `mixed` test inbound. The Rust HTTP client connects to its HTTP-proxy surface; this is intentional and avoids adding a new reqwest SOCKS dependency solely for the disposable probe.

### 2.6 Reported warning

Removed the unused `neko-control::app::io_error` helper that produced the reported `dead_code` warning.

### 2.7 Native Ratatui compile hotfix from field feedback

The first macOS build of the iteration-4 artifact exposed a compile-time API mismatch in the new navigation geometry call:

- `Terminal::size()` on the pinned Ratatui 0.30.2 stack returns `Size`;
- `layout::navigation_rows` intentionally accepts `Rect`, because it reuses the same rectangle-based split model as rendering;
- passing the `Size` through `?` therefore produced `E0308` (`expected Rect, found Size`).

The call now converts the successful terminal size with the existing `Into<Rect>` conversion before passing it to `navigation_rows`. This keeps one geometry model and fixes the type boundary rather than changing `navigation_rows` to a second size-only API. No architecture or dependency change was required.

### 2.8 Continued handbook work without widening the architecture

This iteration deliberately keeps:

- selected-only Primary compilation;
- Primary / privileged TUN sidecar / AUX separation;
- two-sing-box TUN loopback bridge so remote credentials stay in unprivileged Primary;
- `sing-box check` before live/test process activation;
- latency max concurrency 32 / speed max concurrency 3;
- bounded event/log/catalog architecture and visible-row rendering.

Broader known follow-ups (internal +64 collision shifting, 32-results/100ms mass-test batching, ADR-0011 rule-set lifecycle, complete Windows native boundary, migration/update/release hardening) are not hidden by local workarounds and remain listed below.

## 3. Changed / new files

| Path | What / why |
|---|---|
| `crates/neko-tui/src/layout.rs` | Added `NavigationRows` derived from the real half-screen layout; regression test for server/log row budgets. |
| `crates/neko-tui/src/reducer.rs` | Cyclic server and log navigation, page wrapping, log `Home`/`End`, bounded scroll helpers and tests. |
| `crates/neko-tui/src/app.rs` | Input now uses actual pane geometry; paused log viewport remains anchored when new batches arrive; field-build hotfix converts Ratatui `Terminal::size()` from `Size` into the `Rect` expected by navigation geometry. |
| `crates/neko-tui/src/render.rs` | Clamp log offset to the current rendered maximum before slicing. |
| `crates/neko-runtime/src/singbox/compiler.rs` | Modern `domain_resolver`/`default_domain_resolver`, reference DNS roles, runtime UUID/SNI mapper repairs, Hysteria2 pin policy and generated-config regression tests. |
| `crates/neko-runtime/src/singbox/validator.rs` | Exposed existing redaction helper within the runtime crate for safe test-process diagnostics. |
| `crates/neko-runtime/src/tester.rs` | Bounded/redacted child log capture, pipe draining and target-specific latency diagnostics while preserving disposable test isolation. |
| `crates/neko-runtime/Cargo.toml` | Added existing workspace `uuid` dependency for runtime-only canonical UUID rendering. |
| `Cargo.lock` | Updated local `neko-runtime` dependency list for the manifest changes; no new external package version introduced. |
| `crates/neko-import/src/normalize.rs` | Extended conservative Go-like mapper validation/repairs: VLESS packet encoding, compact UUID diagnostics, TLS/SNI/uTLS, HY2 pin behavior and credentials. |
| `crates/neko-import/src/protocols/uri.rs` | Hierarchical credential repair, Xray TCP HTTP-header mapping, XTLS/FinalMask diagnostics and tests. |
| `crates/neko-import/src/structured.rs` | Xray JSON TCP HTTP-header transport mapping and regression test. |
| `crates/neko-import/src/lib.rs` | Allow bounded recursive Base64 tokens so the `nested-base64` fixture reaches the inner URI. |
| `crates/neko-control/src/app.rs` | Removed the reported unused `io_error` helper. |
| `scripts/verify-static.py` | Added source invariants for explicit sing-box resolvers, proxied remote DNS, bounded tester logs, cyclic navigation and nested Base64. |
| `README.md` | Iteration-4 runtime/import/navigation status and explicit remaining gates. |
| `CHANGELOG.md` | Iteration-4 summary. |
| `docs/iteration_reports/nekotui-rs-iteration-4-report.md` | This iteration report. |

## 4. Important architectural decisions

1. **Fix resolver ownership in generated config, not by setting the deprecation environment variable.** `ENABLE_DEPRECATED_MISSING_DOMAIN_RESOLVER=true` would only hide a migration defect and would break again at sing-box 1.14. Generated configs now use the supported resolver fields.
2. **Keep import identity separate from runtime compatibility repair.** Compact UUID/SNI rendering fixes are applied at the compiler boundary where sing-box needs them; stored identity/dedupe data is not silently rewritten merely to satisfy a backend.
3. **Keep latency probes disposable and selected-server-only.** Testing arbitrary catalog servers must not mutate live Primary/TUN/AUX state.
4. **Treat `unavailable` as an observable failure state.** The tester now carries bounded/redacted sing-box and per-target evidence so field failures can be diagnosed instead of guessed.
5. **Do not reinterpret ambiguous certificate pin formats.** Hysteria2 share-link `pinSHA256` is retained but not emitted as a different sing-box SPKI pin field; insecure+pin fails closed.
6. **Navigation geometry comes from rendering geometry.** Page-step constants are no longer independently guessed from terminal height, avoiding drift as the reference layout evolves.

No new ADR was required: these changes implement existing handbook/reference contracts rather than changing a durable architecture boundary.

## 5. Checks

### 5.1 Executed in the artifact environment

| Command | Status | Result / reason |
|---|---|---|
| `python3 scripts/verify-static.py` | **passed** | **25 passed, 0 failed**; includes TOML/workflow parse, bounded queues/rings, placeholder/shell scan, gross Rust delimiter scan, explicit resolver invariants, DNS detour invariant, tester-log bounds, cyclic navigation, nested Base64 and SQLite invariants. |
| 100k compact SQLite smoke inside verifier | **passed / informational** | ~294 ms in this container on the final source pass; not a release performance acceptance result. |
| `python3 -m py_compile scripts/verify-static.py` | **passed** | Python verifier syntax valid; generated cache removed. |
| `sh -n scripts/install.sh` | **passed** | POSIX installer syntax valid. |
| nested-Base64 fixture decode sanity | **passed / supplemental** | two bounded decodes lead to the expected VLESS URI; supplemental only, not a substitute for the Rust test. |
| `GOTOOLCHAIN=local go test ./internal/proxy ./internal/singbox` in supplied Go reference | **not-run** | Go test execution did not start: reference `go.mod` requires Go >= 1.27.0, artifact has Go 1.23.2. Automatic toolchain/network fetch is unavailable here. |

### 5.2 Native Rust / sing-box / OS checks

The artifact environment has no `cargo`, `rustc`, `rustfmt`, `clippy`, `just`, `cargo-deny` or `sing-box` executable. Exact attempted commands returned command-not-found before product code/tests could run.

| Command | Status | Reason |
|---|---|---|
| `cargo fmt --all -- --check` | **not-run** | `cargo` unavailable. |
| `cargo check --workspace --all-targets --locked` | **not-run after hotfix** | The user's macOS build of the pre-hotfix artifact reached `neko-tui` and failed with `E0308` at `Terminal::size()` (`Size` passed where `Rect` was required). That source mismatch is fixed in this refreshed artifact; this container still has no `cargo`, so the post-fix command must be rerun on macOS/CI. |
| `cargo test --workspace --locked` | **not-run** | `cargo` unavailable; therefore the user-reported `nested-base64` Rust test cannot be honestly marked passed in this environment. |
| `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings` | **not-run** | Cargo/Clippy unavailable. |
| `cargo deny check` | **not-run** | `cargo`/cargo-deny unavailable. |
| `RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked` | **not-run** | Cargo unavailable. |
| `cargo run -p xtask --locked -- upstream-check` | **not-run** | Cargo unavailable. |
| real generated-config `sing-box check` | **not-run** | sing-box executable unavailable. |
| real latency/speed against imported servers | **not-run** | requires built product + sing-box + network. |
| macOS TUN / system-proxy ownership/rollback smoke | **not-run** | target macOS/elevation/data-plane environment unavailable. |
| interactive Ratatui navigation visual smoke | **not-run** | Rust product cannot be launched here. |

This is why the iteration status remains `PARTIAL` despite the source/static work being complete.

## 6. Exact build / test / run commands

From the repository root on the macOS developer machine. Because this artifact is a same-iteration refresh after the `Size -> Rect` compile fix, rerun the native chain from the beginning rather than resuming after the previous failure:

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

If `j` is the local alias/wrapper for `just`, the reported test path is equivalently:

```sh
j test
# repository-native spelling:
just test
```

Embedded field run:

```sh
just run-embedded
```

Daemon/remote parity:

```sh
just run-daemon
# second terminal
just run-remote
```

Large-catalog smoke after native correctness is green:

```sh
just bench-large
```

## 7. Manual verification for this iteration

### 7.1 Resolver regression / “some servers unavailable”

1. Import at least one known-good supported node whose remote endpoint is a **domain name** and one whose endpoint is a numeric IP.
2. Run `l` on each and `L` for the group/all groups as appropriate.
3. Confirm there is no `missing route.default_domain_resolver or domain_resolver` from `sing-box check`.
4. On a failed node, inspect the event-log error. It should now distinguish config rejection/start/readiness from individual HTTP target failures and append bounded `sing-box:` diagnostics where available.
5. Compare the same URI with the supplied Go build. If Go succeeds and Rust still fails, preserve the **first full Rust failure line plus its `sing-box:` suffix**; this should now identify the next mapper/config incompatibility directly.

### 7.2 Importer regression

Run the native suite and specifically verify:

```sh
cargo test -p neko-import --lib --locked tests::compatibility_fixture_corpus_maps_supported_shapes -- --exact --nocapture
cargo test -p neko-import --lib --locked
```

Expected: the `nested-base64` case reports one valid entry and zero invalid entries; no `io_error` dead-code warning from `neko-control` should remain in workspace tests.

### 7.3 Cyclic navigation

- In the server table, `Up` on the first row must wrap to the last; `Down` on the last must wrap to the first.
- `PageUp`/`PageDown` must wrap using the number of visible server rows in the current terminal size.
- Focus the event log with `Tab`; `Up`/`Down` and page keys must cycle rather than pin at an edge.
- `Home` shows the oldest available window; `End` returns to the live tail and resumes follow.
- Pause log follow, generate new runtime events, and verify the viewport stays on the same logical lines until manual movement/`End`.

### 7.4 Data-plane chain

After a known-good Primary passes isolated latency:

1. connect it with `Enter` and verify SOCKS traffic through the advertised local port;
2. run `s` and `S` and verify speed does not replace/mutate the selected Primary;
3. enable TUN with `t` and confirm Primary + privileged TUN sidecar are both running; system traffic must traverse the TUN → loopback Primary bridge path;
4. enable system SOCKS with `o`, verify OS settings point to the current Primary endpoint, disable and confirm exact prior state restoration;
5. re-enable system proxy, terminate the Primary sing-box externally, and verify dependent TUN/AUX teardown plus owned system-proxy rollback.

SOCKS manual probe example:

```sh
curl --socks5-hostname 127.0.0.1:<PORT> \
  -o /dev/null -sS -w '%{http_code}\n' \
  https://www.gstatic.com/generate_204
```

Expected status: `204`.

## 8. Known limitations / not completed in iteration 4

- Native build/test/Clippy/rustfmt and real sing-box validation remain required because the artifact environment lacks those executables.
- Internal TUN bridge/controller collision shifting still does not implement the handbook coordinated bounded `+64` search. This must migrate controller ports through runtime plan/observed state and traffic collection as one coherent change.
- Large all-server test result persistence/events are still per server; handbook batching of up to **32 results or 100 ms** remains a high-value performance follow-up for huge lists.
- Legacy GeoIP/Geosite fields remain fail-closed under ADR-0011; trusted rule-set source/cache/update/integrity/offline behavior is not implemented.
- Windows native system proxy/clipboard and the complete SID-restricted TUN-helper security protocol remain incomplete/fail-closed.
- Released Go SQLite one-way migration, final `doctor --bundle`, signed updater/rollback, notarization/AuthentiCode and five-target packaging remain release-hardening work.
- Speed probes still depend on the public Cloudflare throughput service family used by the Go reference; a network may block those endpoints while ordinary proxy traffic works.

## 9. What matters for iteration 5

1. Consume the first native macOS evidence before widening scope: `just test`/`cargo test`, then one domain-host and one IP-host latency run.
2. If native tests are green, implement coordinated internal bridge/controller bounded collision shifting and expose the observed controller ports to traffic collection/runtime info.
3. Then implement the handbook’s 32-results/100ms mass-test result batching before 100k-scale `L`/`S` performance acceptance.
4. Continue mapper parity only from concrete Go-vs-Rust failing fixtures/logs; avoid broad guessing that could damage dedupe or stored identity.
