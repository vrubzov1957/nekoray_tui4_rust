# Changelog

## Unreleased — iteration 6

- aligned latency/speed hotkeys with the Go reference: `l`/`s` test the current group and `L`/`S` test all groups; the TUI no longer routes lowercase speed testing through the selected server;
- made URL and file imports carry source provenance into an atomic subscription-backed group, reuse the same normalized name+source identity on re-import, refresh file-backed subscriptions locally, and preserve Finder-copied files as `file://` URLs on macOS;
- made source re-import update the imported server shape for an existing dedupe key while preserving stable identity and observed latency/speed/traffic/geo state, without deleting source rows that are absent from a one-off re-import;
- normalized terminal-unstable names like the Go UI: country flags become `[CC]`, unstable emoji/pictographs and RTL/bidi runs are removed, with the same guard applied at render time for rows stored by older builds;
- split test-result styling from row styling so available latency/speed values render green while unavailable results remain muted gray;
- added bounded sing-box Clash `/connections` process attribution for Primary/TUN/AUX, including process/path fallback, target/chain/rule projection, TUN bridge de-duplication, and a once-per-flow semantic `conn:` event;
- reused the existing AUX traffic snapshot for AUX process attribution instead of adding a second high-frequency `/connections` request, and recorded the bounded background-observer exception in ADR-0013;
- extended static regression checks for group/all testing, source-backed import groups, source re-import, Finder clipboard files, stable-width names, result palette and process attribution.

## Unreleased — iteration 5

- stopped interactive tracing from writing over Ratatui's alternate screen; normal TUI tracing now goes to the platform log directory while sing-box stdout/stderr is bridged into the bounded public event log;
- rebuilt the event-log presentation around one event per visual row, Go-style severity markers/timestamps, paused unseen-line counts and robust ANSI/runtime-prefix sanitization;
- made runtime connection markers, quit guards, graph activation, system-proxy eligibility and header state require both Applied state and an Observed `ready=true` runtime plane; persisted selection remains a separate `+` marker;
- made system-proxy status re-observe the native OS state against the exact journaled applied snapshot before reporting it active, and tightened recovery to require an observed-ready Primary;
- aligned the full server-header surface with the Go reference: idle gray, SOCKS green, system-proxy blue and TUN red, with TUN > system proxy > SOCKS > idle priority;
- changed embedded startup recovery so stale remembered Desired runtime is not silently reconnected after crash cleanup; daemon mode retains continuity recovery. ADR-0012 records the policy;
- fixed EventHub log sequence allocation to happen inside the single event owner, restored the handbook 5000-line public ring, and added runtime-log lag diagnostics;
- added regression/static checks for observed runtime truth, terminal-safe tracing, header palette state and public runtime logging.

## Unreleased — iteration 4

- fixed generated sing-box 1.12+/1.13 configs to use explicit `domain_resolver` / `route.default_domain_resolver` across disposable tests, Primary, AUX and TUN, and aligned Primary DNS roles with the Go reference so proxied DNS goes through the Primary outbound;
- extended compatibility mapping with runtime-only compact UUID canonicalization, Xray TCP HTTP-header mapping, VLESS packet-encoding parity, malformed hierarchical credential repair, strict uTLS/Reality/Hysteria2/SOCKS validation and additional stable repair diagnostics;
- fixed bounded nested-Base64 recursion so the existing `nested-base64` compatibility fixture reaches its inner URI instead of being rejected after the first decode;
- made latency-test failures retain bounded redacted stdout/stderr from the disposable sing-box and report individual probe target errors, making config/start/probe failures distinguishable instead of collapsing to `unavailable`;
- added cyclic server-list and event-log navigation, correct per-pane page sizes, `Home`/`End` log semantics and paused-log viewport stability while new events arrive;
- removed the reported dead `neko-control::app::io_error` helper and expanded regression tests/static architecture checks for the resolver, mapper, nested-import and navigation fixes;
- fixed the iteration-4 native Ratatui compile regression where `Terminal::size()` returns `Size` but navigation geometry requires `Rect`; the call now uses Ratatui's `Size -> Rect` conversion before `navigation_rows`.

## Unreleased — iteration 3

- added disposable per-server sing-box test processes so latency and speed checks exercise the actual imported protocol without changing the selected Primary/TUN/AUX runtime;
- added bounded all-groups latency/speed operations with cancellation, same-scope `test_busy` protection, and 32/3 concurrency limits;
- added a 500 ms runtime child-health poll; unexpected Primary exit now marks the runtime failed, tears down TUN/AUX dependents and allows owned system-proxy state to be restored;
- made system-proxy enable transactional and added administrator-authorized macOS `networksetup` writes while refusing states that cannot be restored exactly;
- aligned the wide TUI split and decorative timing with the Go reference: half server/half log content, slow star-cohort changes and a periodic upper-right meteor under the 12 FPS handbook cap;
- updated generated sing-box routing for 1.13 ICMP matching and fail closed on enabled legacy GeoIP/Geosite rules pending the ADR-0011 rule-set migration;
- bounded `sing-box check`, strengthened config-error redaction, and restored the five handbook workflow skeletons.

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
