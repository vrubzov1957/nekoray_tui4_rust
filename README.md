# nekotui-rs

`nekotui-rs` is a Rust/Ratatui behavioral replacement for the current Go/Bubble Tea NekoTUI. The implementation follows the repository copy of `docs/architecture/implementation-foundation-handbook-v1.md`; the supplied Go project and `nekotui.png` screenshot are behavioral/UX references, not an architectural template.

Iteration **10** continues the working MVP/proof-of-concept from iteration 9. This slice brings the selected-server details/export/import UX closer to the Go reference, adds a versioned full-configuration backup/restore path, removes duplicated toolbar controls, restores field-tested GeoIP provider priority, makes malformed-source detection cheaper on the common path, and lands the first deterministic Xray sidecar runtime for canonical configurations that sing-box cannot represent losslessly. It is not advertised as a stable replacement release until the native/runtime/release gates listed below have been completed.

## Architecture implemented through iteration 11

- Cargo MSRV `rust-version = 1.98.0` / edition 2024 for the current Homebrew developer baseline; the rustup/CI preferred toolchain remains pinned to Rust 1.98.1 per the handbook. Workspace boundaries remain domain, store, import, runtime, platform, control, local API and Ratatui TUI.
- Compact `ServerSummary` / lazy `ServerSpec` split. The list/status paths do not deserialize `spec_json`.
- Dedicated bounded SQLite `DbActor` thread, WAL/STRICT schema, structural group revisions, atomic imports/subscription replacement and O(1) active-catalog ID indexes.
- Visible-row-only Ratatui table virtualization. A 100k catalog still formats only the viewport rows on a draw.
- One `AppService` shared by embedded and daemon modes. `nekotui --auto` probes the daemon first and falls back to embedded ownership only when it can safely acquire the runtime-owner lock.
- Loopback bearer-authenticated Axum API with compact snapshots and bounded SSE replay rather than full-catalog status polling.
- External pinned sing-box data plane. Runtime compilation loads only the selected Primary/AUX specs, pre-validates changed generated configs with `sing-box check`, and keeps Primary / TUN / AUX as independently supervised planes. Generated configs use the sing-box 1.12+ domain-resolver model explicitly for tests and all runtime planes. Xray 26.3.27 is a deterministic auxiliary side-backend: `RequiredBackend` is persisted in the compact list projection, Xray-only nodes get an `x` protocol suffix, tests and live Primary use the same prevalidated loopback-SOCKS sidecar path, and ordinary nodes stay on sing-box. XHTTP/FinalMask/mKCP canonical parity and Xray-backed AUX remain fail-closed per ADR-0015.
- Linux/macOS TUN elevation paths, safe process identity/journaling/recovery, bounded public SOCKS allocation, transactional system-proxy ownership/restore, runtime traffic collection and live connections. Primary process health is polled so an unexpected exit tears down dependent TUN/AUX state and triggers owned system-proxy restoration.
- Group/subscription/profile/split-rule flows, two-step Primary selection semantics, AUX/pinned-port/LAN-sharing behavior, and disposable per-server sing-box latency/speed probes that do not mutate the selected live runtime. Latency runs with bounded concurrency 32 and speed with bounded concurrency 3.
- Speed verdicts use two confidence levels in one current test path: a bounded real-payload quick download is blue `Reachable`, while the full download/upload probe is green `Available`; if neither speed tier proves a data path the current result becomes `Unavailable` even when an older latency test was blue. Speed tests also query exit GeoIP through the same disposable proxy and render successful country/city evidence as a non-destructive `[CC, City]` suffix without rewriting the stored server name.
- The TUN topology remains the handbook/reference two-process design: the privileged TUN sing-box forwards to a loopback SOCKS bridge exposed by the unprivileged Primary sing-box, so remote credentials are compiled only into Primary. On macOS, the TUN inbound intentionally omits a forced `nekotui0` interface so sing-box can allocate a valid `utun*` device, matching the Go and Throne references.
- File diagnostics use shared non-blocking platform logging: a reduced lite stream, an optional full/debug stream, and a private import-pipeline stream, each rotating at 10 MiB with five files total. Interactive Ratatui never mirrors tracing into the alternate screen.
- Service installation and engine selection are independent: the per-user daemon can be installed/autostart-enabled without starting it, while Temporary/Background switching is an explicit disconnect/reconnect ownership handoff. Development and Unix release installs expose a stable `nekotuid` entrypoint so service definitions do not depend on an accidental Cargo sibling or a version-pinned binary.
- The footer gives ordinary events a 10-second TTL, falls back to key help plus muted sing-box/Xray versions when idle, and keeps active latency/speed progress visible with structured `completed/total`, light and full success counts. Completed tests retain those counts in the success event; neutral/success/error notifications use muted/green/red severity instead of one warning color. `full-parallel-tests` remains disabled by default and only removes batch-tail idle time while preserving the 32/3 caps.
- Full configuration backup/restore is now a distinct versioned path (ADR-0019): `E` writes a secret-bearing JSON backup with stable IDs/settings/groups/subscriptions/servers/profiles/rules, and `I` restores it from clipboard JSON or a copied `.json` path only while runtime is stopped. Generic proxy-source import remains the separate preview/apply pipeline.
- Exit GeoIP probing follows the field-tested reference priority `Cloudflare -> ip-api.com -> ipapi.co -> ipwho.is` under one shared three-second budget instead of racing all public providers.

## Flexible import and compatibility mapping

The importer is a deterministic compatibility pipeline over URL/Base64/JSON/YAML primitives. It accepts:

- VLESS, VMess, Shadowsocks, Trojan, Hysteria2/HY2, TUIC and SOCKS URIs;
- nested Base64 and mixed URI lists;
- Clash/Mihomo YAML;
- sing-box JSON;
- Xray JSON / `streamSettings`;
- Happ and Amnezia-compatible containers handled by the current compatibility layer;
- legacy NekoTUI-shaped JSON entries.

Before persistence/runtime compilation, entries go through a mapping/repair layer: transport aliases (including Xray TCP HTTP-header mapping), missing protocol default ports, TLS inference, Reality inference/validation, strict uTLS fingerprints, `randomized -> random`, safe VLESS packet-encoding semantics, runtime-only compact UUID canonicalization, Hysteria2/TUIC TLS enforcement, terminal-text sanitization, malformed-percent and malformed hierarchical credential repair, bounded nested Base64, and the legacy opaque-Base64 VLESS form. Unsafe semantic guesses are rejected rather than silently coerced. Unsupported Shadowsocks SIP003 plugin metadata is retained for round-trip and marked runtime-incompatible.

Import stays two-phase in the ordinary product flow: preview reports detected format, valid/duplicate/invalid counts and repair warnings; apply is an atomic DB mutation against the expected group revision. Detection keeps explicit schemes/structured markers on cheap allocation-light paths and reaches JSON/YAML/Base64/mixed recovery only when indicated, including bounded recovery from malformed structured containers. A separate typed JSON-v1 restore path replaces complete application configuration and is not used as a heuristic parser fallback.

## TUI / reference behavior

The wide screen keeps the same hierarchy as the supplied reference:

1. status/header with runtime state and pseudo-graphic hotkey controls;
2. group/profile/subscription/traffic strip;
3. action toolbar;
4. virtualized server table;
5. bounded event log with optional traffic overlay;
6. bottom hotkey strip.

The header/toolbar/group bar render keycaps such as `┤t├ TUN`, `┤o├ System SOCKS`, `┤G├ groups`. Help and footer are generated from the same declarative hotkey registry as input handling.

Implemented modal flows include help, add/import, import preview, detailed selected-server inspection/edit/delete, full-config restore confirmation, new/rename/manage group, profile manager/editor, split rules/editor, service/daemon control, active connections, runtime info, TUN authorization, safe embedded quit and errors. `e`/`v` opens the selected server detail view; inside it `Y` copies the canonical URI, `E` edits the raw URI and `D` deletes. Global `E` saves the versioned full JSON backup (and best-effort copies it), while global `I` accepts backup JSON or a copied `.json`/`file://` path and asks for destructive confirmation.

`g` cycles the graph exactly `Off -> Primary -> All -> Off`. Traffic history is a bounded 600-sample ring of immutable committed one-second buckets and is rendered as dense Unicode Braille traces from the recent `width * 2` window; wide-graph labels show the raw visible upload/download peaks rather than the instantaneous rate, Primary and All keep independent scopes, and the top-right header caches the connected Primary endpoint plus `[CC, City] (group…)` without frame-time catalog lookup. Decorative star/meteor effects are isolated from catalog derivation and capped to the handbook budget. The normal server/log content is split evenly before the one-line footer. Iteration 4 adds cyclic Up/Down/Page navigation for the server list and focused event log; log scrolling pauses follow, `End` resumes it, and a paused viewport remains anchored while new events arrive.

## Quick start on a machine with Rust

The repository ships a committed resolved `Cargo.lock`, and developer/CI recipes treat it as immutable by default. The Cargo MSRV is `1.98.0` so the current Homebrew Rust 1.98.0 developer install can build the workspace; rustup/CI still prefers 1.98.1. The current artifact-production environment does **not** contain Rust/Cargo or sing-box, so native Rust and generated-config validation must be run on a developer/CI machine:

```sh
just setup
just dev
```

`just setup` checks the pinned Rust/Cargo toolchain, fetches/verifies the pinned host sing-box and Xray artifacts through `xtask`, and verifies the workspace with `--locked`. `just dev` is intentionally a run recipe only; it does not prepend the full test suite. It does, however, incrementally build `nekotuid` and prepare the isolated dev service launcher before starting the TUI, so the Service/Engine controls work from a clean `cargo run` tree; `just run-daemon` uses the same dev service context. Dependency/lockfile updates are intentional maintenance changes rather than a side effect of setup.

On local Intel macOS 10.15/11, the sing-box bootstrap automatically selects the upstream `darwin-amd64-legacy-macos-10.13` compatibility artifact; macOS 12+ and explicit release/cross-target packaging continue to use the normal Darwin amd64 artifact. The cache stamp includes the concrete selected asset, so switching to the compatibility path does not require manually clearing `target/nekotui-tools`. The compatibility entry is kept as one quoted TOML target key (the `10.13` dot must not become a nested table), and static/xtask regressions validate both upstream manifests before release work.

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
just upstream-check
```

A non-Rust structural/SQLite verifier is also included for constrained artifact environments:

```sh
just static-check
# or
python3 scripts/verify-static.py
```

It checks TOML/workflows, bounded architecture constants, gross Rust delimiter balance, placeholder/shell-execution scans and an actual 100k-row SQLite compact-summary/query-plan smoke. It is supplemental and does not substitute for `cargo`.


## Manual pre-stable release / GitHub installer

The release design in `docs/release.md` is now backed by committed manual-only GitHub Actions workflows: primary CI, a five-platform native matrix, extended upstream/performance/package checks, and a five-platform release-bundle workflow. Every workflow requires `workflow_dispatch`; push/PR/tag/schedule triggers remain deliberately absent during the pre-stable phase. Release publication is also opt-in: `release.yml` creates only artifacts by default and can create a draft release only when its explicit manual `publish_draft` input is enabled.

After a maintainer manually uploads a generated bundle to a GitHub Release, Unix users can install from the baked repository script asset, for example `curl -fsSL https://github.com/OWNER/REPO/releases/latest/download/install | bash` (`sh` is also supported). Windows ships `install.ps1`. The scripts verify the platform archive SHA-256 and install versioned files under the user account; the release bundle already contains both `nekotui` and `nekotuid`, so end users do not need Rust/Cargo. Unix launchers keep the daemon service on a stable entrypoint that follows the installed `current` version, and reinstall/upgrade refreshes an already-installed service definition. Normal install does not require administrator privileges. See `docs/release.md` for the exact workflow.

## Current iteration-11 limitations / gates before stable release

- Rust compilation, rustfmt, Clippy, Rust tests, cargo-deny and real generated-config `sing-box check` are not executable in the artifact-production environment when the Rust/Just toolchain is absent. The committed manual CI/native/release workflows are the intended place to run those native gates before treating a source artifact as build-validated; the Python static verifier remains supplemental rather than a substitute for Rust compilation.
- The public Primary SOCKS and ordinary AUX ports are bounded/auto-allocated, but the internal TUN bridge/controller ports still use configured defaults rather than the handbook's bounded +64 collision shift. Traffic collection also assumes those configured controller ports, so this needs a coordinated runtime-plan/observed-state migration rather than a local allocator patch.
- Legacy GeoIP/Geosite split-rule fields are no longer emitted to pinned sing-box 1.13. Enabled legacy geo rules now fail closed before live replacement; the trusted rule-set source/cache/integrity lifecycle is still to be implemented (ADR-0011).
- Large all-server tests now coalesce structured progress publication at 32 completions / 100 ms, but per-result DB persistence/server patch publication is still individual. The remaining handbook §11.9 DB-write batching is important before treating 100k-scale mass testing as fully optimized.
- The Windows native system-proxy and clipboard adapters are still fail-closed; the Windows TUN helper is a narrow proof boundary but does not yet implement the complete handbook SID-restricted named-pipe/challenge/watchdog design. Linux/macOS are substantially further along, but privileged/native paths still require native smoke tests.
- The one-way legacy Go SQLite migration command is still conservative/non-mutating rather than a completed released-schema converter. Normal import can already map legacy NekoTUI JSON, but stable migration with backup/report/ID-history preservation remains a release-hardening item.
- Five-target manual packaging and Unix installer smoke are now staged, but the GitHub-native matrix has not been executed from this artifact environment. Signed updater switch/rollback, notarization/AuthentiCode, SBOM/provenance and release publication remain stable-release work.
- `doctor --bundle` currently produces a redacted metadata summary file rather than the final zip/tar diagnostic bundle.

See `docs/iteration_reports/nekotui-rs-iteration-11-report.md` for this iteration's exact changes/check status, `docs/iteration_reports/nekotui-rs-iteration-10-report.md` for the previous slice, and `docs/iteration_reports/bootstrap-report-v1.1.md` for the broader parity audit.
