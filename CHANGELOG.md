# Changelog

## Unreleased — iteration 2

- fixed the Tokio runtime-event bridge so a `watch::Ref` is not held across an async send, restoring `Send` safety for `tokio::spawn`;
- fixed mixed-text VLESS extraction where the `ss://` suffix inside `vless://` was incorrectly treated as a second URI;
- restored explicit TLS/Reality repair warnings while keeping safe default-port inference for malformed legacy inputs;
- hardened terminal text normalization to remove CSI/OSC/string escape sequences and bidi controls instead of leaking escape payload text;
- reused the shared Base64 container decoder, surfaced WireGuard URIs as explicitly unsupported, and removed the reported dead-code warnings;
- restored handbook CI workflow skeletons and made developer/run/xtask recipes consistently use the committed lockfile with `--locked`;
- fixed the iteration-2 native follow-up compile error in `finish_draft`: `canonical_uri` already returns `Option<String>`, so the invalid `Option::ok()` call was removed;
- removed the now-unused `parse_vmess_object` import that was surfaced by the same native build;
- set the workspace/clippy MSRV to Rust 1.98.0 for the current Homebrew baseline while keeping the preferred rustup/CI toolchain at 1.98.1.

## 0.1.1 — bootstrap iteration 1.1

- expanded compatibility importer and repair/mapping pipeline;
- completed selected-only sing-box compiler for Primary/AUX/TUN profile routing;
- wired TUN/system-proxy/runtime actions through embedded and daemon clients;
- expanded SQLite actor operations for reorder/dedupe/drop-unavailable/profile rules/telemetry;
- rebuilt Ratatui interaction layer around declarative hotkeys, modal states, visible-row virtualization and braille traffic history;
- hardened daemon/embedded ownership and bootstrap recovery flow;
- added deterministic parser/store/TUI fixtures and iteration report.

## 0.1.0 — bootstrap iteration 1

Initial architecture bootstrap and vertical proof of concept.
