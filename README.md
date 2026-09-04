# nekotui-rs

`nekotui-rs` is a Rust/Ratatui behavioral replacement for the current Go/Bubble Tea NekoTUI. The normative architecture is `docs/architecture/implementation-foundation-handbook-v1.md`; the supplied Go project and `nekotui.png` are behavioral/UX references, not an architectural template.

Bootstrap **1.2** is the next compilation/hardening iteration after the first real developer-machine build attempt of 1.1. The supplied 1.1 archive is the baseline for this iteration. The first reported Rust compiler blocker is fixed here, and several backend/API/recovery issues found during the handbook audit were corrected at the same time. This source tree is still a bootstrap/MVP rather than a claimed stable replacement release: native Rust verification must continue on the developer machine and the remaining release-platform gaps are listed below.

## What changed in 1.2

### Build and repository correctness

- Fixed the reported `neko-import` `E0599`: `canonical_uri(...)` already returns `Option<String>`, so the invalid `.ok()` call was removed.
- Removed the reported unused `parse_vmess_object` import from `structured.rs`.
- Bumped the workspace to `0.1.2` and kept all local workspace package entries in the committed `Cargo.lock` aligned with it.
- The supplied 1.1 lockfile is treated as a real committed resolved input. `just setup` now validates it with `cargo metadata --locked`; it does **not** regenerate the lockfile.
- Restored `.github/workflows/` to the deliverable and kept third-party action references pinned to full commit SHAs.
- Extended `scripts/verify-static.py` with iteration-regression checks for the exact compiler failure, lockfile policy, SSE lifetime/replay behavior, safe-mode recovery, runtime apply transport and clean-checkout perf generation.

The workspace MSRV remains `rust-version = "1.98.0"`, matching the developer compiler seen in the supplied log. The release/development toolchain file remains pinned to **Rust 1.98.1** as required by the handbook. Code should therefore avoid relying on 1.98.1-only language features, while official verification/release uses the fixed 1.98.1 toolchain.

### Daemon / embedded / event correctness

- Fixed a critical daemon/embedded path bug: Linux fallback and macOS runtime directories are now stable **per user**, not per PID, so daemon discovery, token and runtime-owner lock are shared by all NekoTUI processes for that user.
- Runtime-owner lock files are private from creation on Unix, and a malformed owner lock now fails safe instead of being auto-quarantined without runtime-journal evidence.
- `--safe` no longer performs automatic runtime recovery before the TUI starts. Normal embedded mode still performs recovery as required.
- Added the canonical typed `POST /v1/runtime/apply` path and `Client::set_runtime_desired`, backed by the same `AppService` reconciler in embedded and daemon modes.
- Removed the shared Reqwest 15-second whole-request timeout from the daemon client, because it could terminate a healthy long-lived SSE stream. Normal JSON requests keep their explicit 15-second timeout.
- Event replay and live subscription are now created in one `EventHub` owner turn, eliminating the replay/subscribe race.
- Replay gap, backend-instance change and broadcast lag now emit `ResyncRequired` and close the stale SSE stream instead of continuing with an invalid snapshot base.
- The TUI establishes event delivery before fetching the bootstrap snapshot, so changes racing with bootstrap remain queued for reduction.
- Public log entry sequence numbers are now allocated inside the `EventHub` owner at the same transition as their event envelope; concurrent events can no longer make `LogBatch` sequence metadata disagree with its envelope.

### Runtime / packaging hardening

- Daemon token creation uses owner-only permissions at file creation time on Unix, in addition to the existing post-create permission check.
- The sing-box pin remains 1.13.21 with literal SHA-256 values for all five release targets.
- `xtask generate-perf` creates `fixtures/perf/` on a clean checkout.
- `xtask package` includes README/license/notices, a package manifest and the Windows helper from the target-specific release directory when cross-target packaging is used.

## Architecture retained from 1.1

The 1.2 fixes do not change the handbook architecture:

- compact `ServerSummary` / lazy `ServerSpec` split; table/status paths do not deserialize `spec_json`;
- one bounded SQLite `DbActor` thread, WAL/STRICT schema, revisioned atomic structural mutations;
- O(1) ID lookup in active catalogs and visible-row-only Ratatui virtualization;
- one `AppService` shared by embedded and daemon modes;
- loopback bearer-authenticated HTTP/JSON commands plus bounded SSE events/replay;
- external selected-only sing-box data plane with independently planned Primary / TUN / AUX slots;
- typed IDs rather than row indexes at backend boundaries;
- bounded channels, parser work, event/log/graph rings and telemetry coalescing;
- declarative hotkey registry driving input/help/footer;
- separate cursor / selected / Primary / AUX / LAN-shared visual states;
- bounded 600-sample Primary/All Braille traffic history with autoscaling.

## Import compatibility surface

The compatibility pipeline accepts the implemented MVP sources from 1.1:

- VLESS, VMess, Shadowsocks, Trojan, Hysteria2/HY2, TUIC and SOCKS URIs;
- nested Base64 and mixed URI lists;
- Clash/Mihomo YAML;
- sing-box JSON;
- Xray JSON / `streamSettings`;
- Happ/Amnezia-shaped inputs handled by the compatibility layer;
- legacy NekoTUI-shaped JSON entries.

The normalizer performs conservative repairs/mapping for transport aliases, default ports, TLS/Reality inference, fingerprints, selected legacy field names and malformed-percent inputs. Repairs are reported; mappings that would change protocol semantics unsafely are rejected rather than silently coerced. Unsupported Shadowsocks SIP003 plugin metadata remains preserved and runtime-incompatible instead of being dropped.

## TUI / reference behavior

The current wide layout keeps the supplied reference hierarchy: runtime header/keycaps, group/profile/subscription strip, action toolbar, virtual server table, bounded event log plus traffic overlay, and bottom hotkey strip. Pseudo-graphic controls such as `┤t├ TUN`, `┤o├ System SOCKS` and `┤G├ groups` are generated from the same action model used by input/help/footer.

Implemented modal states include help, add/import, import preview, server details/edit/delete, group management, profiles/split rules, service control, active connections, runtime information, TUN authorization, safe embedded quit and errors. `g` cycles `Off -> Primary -> All -> Off`; graph data is fixed-size and does not cause full-catalog frame work.

## Continue the build on the developer machine

The artifact environment used to prepare this archive has no Rust toolchain, so the 1.2 source changes could not be recompiled here. The supplied 1.1 log confirms that `cargo fmt` completed and that compilation then reached `neko-import`; the exact reported `E0599` and warning are fixed in this tree. Run the following incrementally so the next compiler error, if any, is easy to isolate:

```sh
rustc --version
cargo --version
cargo fmt --all -- --check
cargo test -p neko-domain -p neko-import -p neko-store --locked
cargo check --workspace --all-targets --locked
cargo test --workspace --locked
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
```

Then verify the external engine and modes:

```sh
just setup
just sing-box-check
just run-embedded

# second stage, in separate terminals:
just run-daemon
just run-remote
```

`just dev` remains the short path once the incremental compile/test commands above are clean.

A supplemental non-Rust checker is included for constrained environments:

```sh
python3 scripts/verify-static.py
```

It validates the locked/toolchain policy, architecture caps, API/event regressions, clean repository hygiene, SQLite schema/query shape and a real 100k compact-summary smoke. It is not a substitute for Cargo/Rust/native tests.

## Known bootstrap gaps after 1.2

These are intentionally **not** reported as complete:

- Windows native system-proxy and clipboard parity, and the full SID-restricted named-pipe/challenge/watchdog implementation of the Windows TUN helper.
- Exact legacy latency/speed-test semantics for arbitrary non-connected nodes (`l/L`, `s/S`) through temporary sing-box test runtimes. Current test functionality is not yet full behavioral parity with the Go reference.
- One-way migration from released Go SQLite schemas with backup, old→new ID mapping, history preservation and final migration report. Legacy-shaped JSON import is already available, but that is not the same feature.
- Final `doctor --bundle` zip/tar diagnostic bundle.
- Signed updater switching/rollback, public signing/notarization and five-target native package/install smoke.
- Native privileged TUN/system-proxy verification and full Ratatui golden/performance gates still need actual target machines.

See `docs/iteration_reports/bootstrap-report-v1.2.md` for the detailed source audit, changes, passed / failed / not-run verification matrix and the exact next commands.
