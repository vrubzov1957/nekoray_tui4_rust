# Changelog

## 0.1.2 — bootstrap iteration 1.2

- fixed the first real 1.1 compiler failure in `neko-import` (`Option::ok()` misuse) and removed the accompanying unused import;
- adopted the supplied formatted 1.1 archive as the baseline, kept its resolved `Cargo.lock`, and made setup/CI use it immutably with `--locked`;
- fixed daemon/TUI runtime paths to be per-user rather than per-PID, preserving shared discovery/token/owner-lock state;
- hardened runtime-owner lock creation and malformed-lock takeover behavior;
- fixed safe embedded mode so automatic runtime recovery is genuinely disabled there;
- added typed `/v1/runtime/apply` embedded/remote parity through the common `AppService` reconciler;
- fixed daemon SSE lifetime, replay/subscribe race, resync-close semantics and TUI bootstrap subscription ordering;
- made public log sequencing atomic inside the EventHub owner;
- hardened Unix daemon-token creation permissions;
- restored SHA-pinned CI workflows and added deny/doc/static gates;
- hardened `xtask` perf generation and package assembly;
- expanded static regression checks for the 1.2 fixes and handbook invariants.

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
