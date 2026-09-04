# nekotui-rs

Rust/Ratatui behavioral replacement bootstrap for NekoTUI, designed around compact server summaries, lazy full specs, O(1) ID lookup, visible-row-only rendering, a single SQLite owner thread, and one application service shared by embedded and daemon clients.

The normative architecture is `docs/architecture/implementation-foundation-handbook-v1.md`. The Go archive is a behavioral/reference implementation only and is not copied into this repository.

## Implemented vertical slice

- Rust workspace with the handbook crate boundaries: domain/store/import/runtime/platform/control/API/TUI plus `nekotui`, `nekotuid`, Windows TUN helper boundary and `xtask`.
- Versioned config and SQLite schema (`catalog-v1.sqlite3`) with WAL/STRICT tables and a bounded dedicated `DbActor` queue.
- `ServerSummary`/`ServerSpec` split, UUIDv7 IDs, structural group revisions, compact summary query, atomic import/subscription replacement.
- URI import for VLESS, VMess, Shadowsocks, Trojan, Hysteria2, TUIC and SOCKS; mixed/nested Base64, basic Clash/Mihomo YAML and sing-box JSON containers; deterministic dedupe v1.
- Primary and AUX sing-box plan compilation with selected specs only, `sing-box check` before start, bounded local port allocation, process readiness and stop handling. TUN plan generation is present but elevation is deliberately fail-closed in this bootstrap.
- Embedded backend and authenticated loopback daemon API with SSE event stream/replay semantics.
- Ratatui UI matching the reference hierarchy: header/group bar/toolbar/virtual server table/log pane/traffic overlay/footer, marker separation, hotkey registry and modals.
- Group creation/switching, subscription refresh, import preview/apply, server details, two-step selection/connect, AUX toggle, latency probe, event log and daemon auto-probe/fallback.
- `xtask sing-box` downloads pinned sing-box 1.13.21 and verifies the target-specific literal SHA-256 pin before extraction.

## Quick start

Requirements: Rust 1.98.1, `just`, a normal interactive terminal, and network access for the initial dependency/sing-box fetch. `just setup` resolves this bootstrap lock seed into a real `Cargo.lock` before any `--locked` recipe is used.

```sh
just setup
just run-embedded
```

Daemon mode:

```sh
just run-daemon
# another terminal
just run-remote
```

The dev recipes set `NEKOTUI_SING_BOX=target/nekotui-tools/bin/sing-box` after `just sing-box`.

## Verification

```sh
just verify-fast
just test
just test-parser
just test-store
just test-golden
just sing-box-check
```

The bootstrap report shipped next to the source archive states exactly which of these were actually run in the producing environment.

## Performance contract

The table renderer materializes only the viewport slice. The store summary query explicitly excludes `spec_json`, `raw_uri` and source metadata. The active catalog uses `HashMap<ServerId, usize>` for patches and cursor identity is a stable server ID rather than a row number.

## Known bootstrap limitations

This is an implementation bootstrap/PoC vertical product slice, not the first stable replacement release. The current bootstrap intentionally fails closed for privileged TUN start, does not yet wire system-proxy mutation into a TUI hotkey, has no speed-test data plane, and does not perform legacy Go DB conversion without representative schema fixtures/provenance. Those limitations are explicit runtime errors or disabled actions rather than placeholder code.
