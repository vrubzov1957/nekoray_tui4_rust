# nekotui-rs

`nekotui-rs` is a Rust/Ratatui behavioral replacement for the current Go/Bubble Tea NekoTUI. The implementation follows the repository copy of `docs/architecture/implementation-foundation-handbook-v1.md`; the supplied Go project and `nekotui.png` screenshot are behavioral/UX references, not an architectural template.

Iteration **2** continues the working MVP/proof-of-concept from bootstrap 1.1. The current focus is startup correctness, parser compatibility/security regressions exposed by native testing, and restoring the handbook CI gates while preserving the large-list architecture. It is not advertised as a stable replacement release until the remaining native/runtime/release gates listed below have been completed.

## Architecture implemented through iteration 2

- Cargo MSRV `rust-version = 1.98.0` / edition 2024 for the current Homebrew developer baseline; the rustup/CI preferred toolchain remains pinned to Rust 1.98.1 per the handbook. Workspace boundaries remain domain, store, import, runtime, platform, control, local API and Ratatui TUI.
- Compact `ServerSummary` / lazy `ServerSpec` split. The list/status paths do not deserialize `spec_json`.
- Dedicated bounded SQLite `DbActor` thread, WAL/STRICT schema, structural group revisions, atomic imports/subscription replacement and O(1) active-catalog ID indexes.
- Visible-row-only Ratatui table virtualization. A 100k catalog still formats only the viewport rows on a draw.
- One `AppService` shared by embedded and daemon modes. `nekotui --auto` probes the daemon first and falls back to embedded ownership only when it can safely acquire the runtime-owner lock.
- Loopback bearer-authenticated Axum API with compact snapshots and bounded SSE replay rather than full-catalog status polling.
- External pinned sing-box data plane. Runtime compilation loads only the selected Primary/AUX specs, pre-validates changed generated configs with `sing-box check`, and keeps Primary / TUN / AUX as independently supervised planes.
- Linux/macOS TUN elevation paths, safe process identity/journaling/recovery, bounded local port allocation, system-proxy ownership snapshot/restore, runtime traffic collection and live connections.
- Group/subscription/profile/split-rule flows, two-step Primary selection semantics, AUX/pinned-port/LAN-sharing behavior, latency and connected-server speed tests.

## Flexible import and compatibility mapping

The importer is a deterministic compatibility pipeline over URL/Base64/JSON/YAML primitives. It accepts:

- VLESS, VMess, Shadowsocks, Trojan, Hysteria2/HY2, TUIC and SOCKS URIs;
- nested Base64 and mixed URI lists;
- Clash/Mihomo YAML;
- sing-box JSON;
- Xray JSON / `streamSettings`;
- Happ and Amnezia-compatible containers handled by the current compatibility layer;
- legacy NekoTUI-shaped JSON entries.

Before persistence/runtime compilation, entries go through a mapping/repair layer: transport aliases, missing protocol default ports, TLS inference, Reality inference/validation, `randomized -> random` fingerprint mapping, safe VLESS packet-encoding handling, Hysteria2/TUIC TLS enforcement, terminal-text sanitization, malformed-percent repair and the legacy opaque-Base64 VLESS form. Unsafe semantic guesses are rejected rather than silently coerced. Unsupported Shadowsocks SIP003 plugin metadata is retained for round-trip and marked runtime-incompatible.

Import stays two-phase in the product flow: preview reports detected format, valid/duplicate/invalid counts and repair warnings; apply is an atomic DB mutation against the expected group revision.

## TUI / reference behavior

The wide screen keeps the same hierarchy as the supplied reference:

1. status/header with runtime state and pseudo-graphic hotkey controls;
2. group/profile/subscription/traffic strip;
3. action toolbar;
4. virtualized server table;
5. bounded event log with optional traffic overlay;
6. bottom hotkey strip.

The header/toolbar/group bar render keycaps such as `┤t├ TUN`, `┤o├ System SOCKS`, `┤G├ groups`. Help and footer are generated from the same declarative hotkey registry as input handling.

Implemented modal flows include help, add/import, import preview, details/edit/delete, new/rename/manage group, profile manager/editor, split rules/editor, service/daemon control, active connections, runtime info, TUN authorization, safe embedded quit and errors.

`g` cycles the graph exactly `Off -> Primary -> All -> Off`. Traffic history is a bounded 600-sample ring and is rendered as dense Unicode Braille traces with separate upload/download autoscaling. Decorative star/meteor effects are isolated from catalog derivation and capped to the handbook budget.

## Quick start on a machine with Rust

The repository ships a committed resolved `Cargo.lock`, and developer/CI recipes treat it as immutable by default. The Cargo MSRV is `1.98.0` so the current Homebrew Rust 1.98.0 developer install can build the workspace; rustup/CI still prefers 1.98.1. The artifact-production environment used for iteration 2 does **not** contain Rust/Cargo, so native Rust validation must be run on a developer/CI machine:

```sh
just setup
just run-embedded
```

`just setup` checks the pinned Rust/Cargo toolchain, fetches/verifies the pinned host sing-box artifact through `xtask`, and verifies the workspace with `--locked`. Dependency/lockfile updates are intentional maintenance changes rather than a side effect of setup.

Daemon-backed TUI:

```sh
just run-daemon
# second terminal
just run-remote
```

Normal verification after setup:

```sh
just verify-fast
just test-parser
just test-store
just test-golden
just test-e2e
just sing-box-check
```

A non-Rust structural/SQLite verifier is also included for constrained artifact environments:

```sh
just static-check
# or
python3 scripts/verify-static.py
```

It checks TOML/workflows, bounded architecture constants, gross Rust delimiter balance, placeholder/shell-execution scans and an actual 100k-row SQLite compact-summary/query-plan smoke. It is supplemental and does not substitute for `cargo`.

## Current iteration-2 limitations / gates before stable release

- Rust compilation, rustfmt, Clippy, Rust tests, cargo-deny and real generated-config `sing-box check` are still not executable in the artifact environment. The iteration-2 source fixes the concrete native failures reported in `t4-v1-fail.md`, but those Rust commands must be rerun on a target developer/CI machine before treating the result as build-validated.
- The Windows native system-proxy and clipboard adapters are still fail-closed; the Windows TUN helper is a narrow proof boundary but does not yet implement the complete handbook SID-restricted named-pipe/challenge/watchdog design. Linux/macOS are substantially further along, but privileged/native paths still require native smoke tests.
- The one-way legacy Go SQLite migration command is still conservative/non-mutating rather than a completed released-schema converter. Normal import can already map legacy NekoTUI JSON, but stable migration with backup/report/ID-history preservation remains a release-hardening item.
- Signed updater switch/rollback, notarization/AuthentiCode, five-target packaging and the complete native installation matrix are not validated in this bootstrap.
- `doctor --bundle` currently produces a redacted metadata summary file rather than the final zip/tar diagnostic bundle.

See `docs/iteration_reports/nekotui-rs-iteration-2-report.md` for this iteration's exact changes/check status and `docs/iteration_reports/bootstrap-report-v1.1.md` for the broader pre-iteration parity audit.
