# nekotui-rs bootstrap v1 — implementation report

**Artifact:** `nekotui-rs-bootstrap-v1.zip`  
**Project:** `nekotui-rs`  
**Architecture authority:** `nekotui-rs-implementation-foundation-handbook-v1.md`  
**Reference-only inputs:** `nekotui-rs-foundation-research-v1.md`, `nekotui.zip`, `nekotui.png`

## 1. What this artifact is

This repository is a **working-source MVP/proof-of-concept vertical slice** of the Rust/Ratatui replacement described by the handbook. It is intentionally a clean behavioral reimplementation: the Go source archive was inspected as a reference for behavior/mechanisms, but its architecture/source was not copied into the Rust implementation.

The vertical slice is centered on the user flows requested for bootstrap:

- Rust 1.98.1 / edition 2024 workspace with the handbook crate boundaries;
- compact `ServerSummary` list path and lazy `ServerSpec` details path;
- SQLite schema + bounded dedicated `DbActor` ownership;
- groups and subscription groups, current-group switching and catalog refresh;
- config import preview/apply from text/clipboard, protocol/container parsing and dedupe;
- subscription HTTP refresh with atomic replacement and stable-ID preservation for matched rows;
- selected-only sing-box configuration compilation, `sing-box check`, Primary/AUX supervisor path;
- pinned sing-box 1.13.21 acquisition in `xtask` with literal target SHA-256 pins;
- one `AppService` used by embedded and daemon clients;
- loopback bearer-auth HTTP API + SSE events/replay;
- Ratatui TUI with the reference hierarchy, virtual rows, hotkey registry, modal overlays, server/log focus, selected/runtime markers and event log;
- auto mode: probe daemon, otherwise acquire the single runtime-owner lock and use embedded backend;
- explicit `--embedded` and `--remote` modes;
- developer/build/test/package recipes and CI skeleton.

It is **not** represented as the handbook's first stable replacement release. Stable-release breadth (privileged TUN parity on all OSes, updater/signing, full native service/proxy matrix, exhaustive compatibility corpus, release performance gates, etc.) remains work after this PoC slice.

## 2. Repository structure

The workspace contains the canonical boundaries:

```text
crates/
  neko-domain/    IDs, summaries/specs, profiles/runtime/events/errors/DTOs
  neko-store/     SQLite schema, migrations, single DbActor, typed queries
  neko-import/    detector/container/parser/normalize/canonical/export
  neko-runtime/   sing-box capabilities/compiler/validator/supervisor/coordinator
  neko-platform/  paths/config/owner-lock/process/clipboard/service/system-proxy
  neko-control/   AppService, catalog owner, events, imports, subscriptions
  neko-api/       embedded/remote Client, Axum API, auth, SSE
  neko-tui/       Ratatui state/reducer/input/layout/table/render/modals
bins/
  nekotui/
  nekotuid/
  nekotui-win-helper/
tools/xtask/
upstream/sing-box.toml
packaging/{linux,macos,windows}/
scripts/
docs/{architecture,research,reference,adr}/
.github/workflows/
```

Artifact inventory at packaging time: 130+ source/document/config files, 77 Rust source files, about 4k Rust source lines. Generated `target/`, `dist/`, `.git/` and build caches are not included.

## 3. Important implementation details

### Large-list path

`ServerSummary` and `ServerSpec` are separate. The group-list SQL names compact columns explicitly. The summary query does **not** request `spec_json`, `raw_uri` or `source_meta_json`. Active catalog state maintains ID maps and the TUI uses stable `ServerId` identity.

The Ratatui table builds only the projection range visible in the current viewport. A source-level unit invariant covers 10k vs 100k catalogs and expects the same 80 formatted rows for an 82-row table area.

### Store

`catalog-v1.sqlite3` uses the handbook WAL/STRICT schema and pragmas. A single std-thread `DbActor` owns the SQLite connection, with a bounded Tokio MPSC queue of 128. Bulk import/subscription replacement is transactional and increments structural group revision once.

A fresh database seeds one `Default` manual group, one active `Default` global-proxy profile, app state, runtime state and system-proxy journal rows.

### Import compatibility slice

Implemented parser paths cover VLESS, VMess, Shadowsocks, Trojan, Hysteria2, TUIC and SOCKS URIs, nested Base64/mixed input, basic Clash/Mihomo YAML and sing-box JSON. Canonical identity uses SHA-256. Reality imports reject a missing public key and malformed non-empty short IDs.

The UI supports paste/manual text -> preview -> atomic apply. Subscription groups provide URL-backed refresh. Full production parity for every Xray stream setting and every historical Happ/Amnezia/Clash variant is not yet claimed.

### Runtime / sing-box

`upstream/sing-box.toml` pins 1.13.21 for all five handbook release targets and contains literal SHA-256 values. `xtask sing-box` downloads the exact target asset, validates SHA-256, extracts only the expected binary and runs `sing-box version`.

Primary config is compiled from the selected server only; catalog size does not determine sing-box config size. AUX uses a separate process plan with at most 15 AUX connections. Normal/pinned AUX port semantics and LAN-sharing state are represented in desired/applied runtime state. Candidate config is validated with `sing-box check` before process start.

TUN config/three-plane planning exists, but privileged start is **fail-closed** in this bootstrap; it returns a typed authorization error rather than silently elevating or pretending parity.

### Embedded / daemon

`nekotui` default mode probes `daemon.json` + token, with a 750 ms info probe. A live daemon that cannot be safely contacted prevents a second runtime owner. Otherwise embedded mode acquires `runtime-owner.json`, opens/migrates the Rust DB and starts the same `AppService` in-process.

`nekotuid run` acquires the daemon owner lock, opens the same backend stack, binds loopback only, creates a 256-bit random bearer token, writes discovery after the listener is live, and exposes snapshots/commands plus SSE.

### TUI

The UI follows the supplied screenshot hierarchy:

1. runtime header;
2. group/profile/source summary row;
3. action toolbar;
4. virtual server table;
5. bounded event/log panel with optional traffic area;
6. footer hotkey strip.

Markers are separate: cursor `>`, persisted selection `+`, Primary `*`, AUX `-`, LAN-shared runtime `=`. Two-step Primary selection/connect semantics are implemented. Help, add/import, details, delete confirmation, group/profile/service/connections/import-preview/error modals are present. Modal state is a single enum.

The traffic area is currently presentation scaffolding rather than a controller-backed rate graph.

## 4. sing-box pins

Pinned version: **1.13.21**.

```text
x86_64-unknown-linux-gnu   ab8c8b38665612a62856ac52f2393098c4b78ba8c91a055a722e849c681c745a
aarch64-unknown-linux-gnu a27cbfa37a5644ac430a5b00c0c5fa49e7a42cc4e4832ebc6d8ef1a695b83b88
x86_64-apple-darwin       61093d79211a6ae7b707d30f07be35b1167ca8366bf0dbc06ee5fb35c90dc9e8
aarch64-apple-darwin      62bca85bf08b9145288729cf010c98ea9877b8086f7369cde9e127012d509424
x86_64-pc-windows-msvc    a03291793d3a3c6e266447a58140657ac099ff278abf3b8ff678932356a62ced
```

The runtime binary itself is not bundled inside the source ZIP; `just sing-box` / `just setup` is the acquisition path, matching the repository's supply-chain separation.

## 5. Developer commands

First-time setup:

```sh
rustup toolchain install 1.98.1 --profile minimal --component rustfmt,clippy
rustup default 1.98.1
just setup
```

`just setup` performs `cargo generate-lockfile` and then fetches/verifies the host sing-box artifact.

Run embedded:

```sh
just run-embedded
```

Run daemon + remote TUI:

```sh
just run-daemon
# second terminal
just run-remote
```

Main verification interface:

```sh
just verify-fast
just test
just test-parser
just test-store
just test-golden
just test-e2e
just bench-large
just sing-box-check
```

Packaging entry point:

```sh
just build-release
just package
```

## 6. Verification performed in the producing environment

The producing sandbox did **not** have `rustc`, `cargo`, `rustfmt` or `just`, and outbound shell/toolchain downloads were unavailable. Therefore native Rust compilation must not be inferred from the static checks below.

### PASSED

| Check | Result |
|---|---|
| Parse all project TOML | PASS — 18 TOML files parsed with Python `tomllib` |
| Parse GitHub workflow YAML | PASS — 5 workflows parsed |
| Linux installer shell syntax | PASS — `sh -n scripts/install.sh` |
| SQLite migration syntax/shape | PASS — migration applied with host SQLite |
| 100k schema/query smoke | PASS — inserted/read 100,000 synthetic rows with host SQLite |
| Summary query invariant | PASS — source query excludes `spec_json`, `raw_uri`, `source_meta_json` |
| SQLite plan for summary path | PASS — host SQLite used `idx_servers_group_order` |
| Host 100k compact-query smoke timing | PASS as smoke evidence only — ~203.5 ms in this sandbox; **not** a Rust/bundled-SQLite benchmark |
| No implementation TODO/unimplemented placeholders | PASS — placeholder scan over implementation paths |
| Rust delimiter lexical scan | PASS — 77 `.rs` files; lexical brace/bracket/paren balance only, **not a compiler** |
| Generated cache exclusion | PASS — no `target/` or `dist/` before packaging |

### FAILED

No check that was actually executed above failed.

### NOT RUN / NOT VERIFIED

| Check | Status / reason |
|---|---|
| `cargo generate-lockfile` | NOT RUN — no Cargo in sandbox |
| `cargo build --workspace --locked` | NOT RUN — no Rust/Cargo toolchain |
| `cargo fmt --check` | NOT RUN |
| `cargo clippy ... -D warnings` | NOT RUN |
| `cargo test --workspace --locked` | NOT RUN |
| `cargo deny check` | NOT RUN |
| `cargo doc --workspace --no-deps` | NOT RUN |
| Ratatui TestBackend/golden execution | NOT RUN |
| `xtask sing-box` actual network fetch/check | NOT RUN — literal pins are present, but acquisition was not executed here |
| Real `sing-box check` generated-config corpus | NOT RUN |
| Primary SOCKS live connect/readiness | NOT RUN |
| Embedded-vs-daemon API E2E | NOT RUN |
| Manual TUI screenshot acceptance | NOT RUN in an interactive terminal |
| Linux/macOS/Windows native smoke | NOT RUN |
| Privileged TUN/elevation flows | NOT RUN and not fully implemented in bootstrap |
| System-proxy mutation smoke | NOT RUN and TUI wiring incomplete |
| Controlled 10k/50k navigation latency benchmark | NOT RUN |
| 100k RSS benchmark | NOT RUN |
| Release signing/notarization/update signature | NOT RUN / post-PoC work |

## 7. Cargo.lock caveat / first required action

Because Cargo is unavailable in the producing sandbox, the archive contains an **explicit bootstrap lock seed**, not a resolved transitive Cargo lockfile. It is deliberately marked:

```text
# BOOTSTRAP LOCK SEED - NOT A RESOLVED CARGO LOCKFILE.
```

Run:

```sh
just setup
```

or at minimum:

```sh
cargo generate-lockfile
```

with Rust 1.98.1, then commit the resulting real `Cargo.lock` before treating `--locked` CI/release gates as valid. This is the main environment-caused bootstrap blocker and is intentionally not hidden.

## 8. Known product/architecture limitations after this PoC

These are concrete remaining gaps, not silently-successful stubs:

- **Privileged TUN:** three-plane plan/compiler boundary exists, but actual Linux pkexec/sudo, macOS askpass lifecycle and Windows authenticated named-pipe helper supervision are not complete. TUN start fails closed.
- **Windows helper:** current binary validates an owned runtime config path and only runs the TUN shape, but does not yet implement the handbook SID-restricted named pipe/challenge/supervisor lifecycle.
- **System proxy:** platform snapshot/apply foundations exist (strongest on Linux GNOME), but full ownership journal/recovery and TUI command path are not complete across all three OSes.
- **Traffic:** no real Clash-controller traffic collector/rate rings yet; the graph area is visual scaffolding.
- **Speed tests:** not implemented as a data-plane operation; latency is a bounded-product PoC and is not yet the handbook 32-concurrency OperationRegistry implementation.
- **Parser breadth:** core protocols and basic structured containers work by design, but exhaustive Xray/Happ/Amnezia/Clash compatibility corpus is still required before parity claims.
- **Profiles/split rules:** schema/domain exist; full ordered split-rule compilation into sing-box is not complete.
- **Group management:** creation/switching/subscription refresh are wired; rename/delete/reorder manager interactions are not complete in the TUI slice.
- **Import sources:** manual/clipboard and subscription URL flows are wired; a dedicated file-picker/path and arbitrary one-shot URL import UI is not complete.
- **Legacy migration:** command is intentionally read-only/fail-safe until representative legacy schema fixtures/provenance are supplied; it does not mutate the Go DB.
- **Crash recovery/runtime journal:** schema/owner-lock foundation exists; complete process identity journal reconciliation and rollback are not finished.
- **Service management:** systemd/LaunchAgent packaging foundations exist; full Windows Task Scheduler and symmetric install/start/stop/autostart adapters need native implementation/tests.
- **Update/release:** manifest/signature/self-update/rollback and public signing/notarization are not complete.
- **Test depth:** test hooks exist, but the handbook's full parser corpus, store migration matrix, process fakes, API parity suite, TUI goldens, fuzz and controlled perf suite are not yet implemented/executed.
- **Decorative effects:** not implemented; the UI focuses on reference geometry/density/state markers first.

These gaps are why this artifact is labeled `bootstrap-v1` / PoC rather than “stable v1”.

## 9. Immediate next verification sequence on a real development host

Run in this order and do not skip failures:

```sh
just setup
just verify-fast
just test-parser
just test-store
just test-golden
just sing-box
just run-embedded
```

Then, in a second terminal/session:

```sh
just run-daemon
just run-remote
```

After functionality is confirmed, run:

```sh
just bench-large
just test-e2e
just deny
```

For any compiler/clippy/test failure, fix source first and regenerate the artifact; do not treat the static checks in this report as a substitute for Rust-native verification.

## 10. Packaging notes

The source archive excludes generated build caches. The Go reference source itself is not included. The handbook/research documents and UI screenshot are included under `docs/` so later maintainers can preserve source-of-truth ordering.

