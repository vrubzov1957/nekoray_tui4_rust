# Iteration 98 — the fourth engine, and a group that cannot be closed by accident

**Status:** success (bundle not rebuilt on purpose — live instance)
**Opened:** 2026-11-25
**Predecessor:** iteration 97 (`fed1b4f`, the footer test strip)

---

## 1. The task, item by item

The maintainer asked for two things in this iteration:

1. **Implement the `mieru` protocol.** The design brief is
   `tmp/mieru-integration-design-ru.md`; the upstream sources are in `/Users/user/Dev/mieru`
   (`v3.40.0`, commit `9812207`). The brief's verdict: add `mieru` as a **fourth sidecar engine**
   (loopback SOCKS5 + a process this product owns), not as a native Rust protocol.
2. **Make `w`/`z` stop ending a live group silently.** When the `WARP` group is active (or the
   zapret tier is up), pressing the key asked to "close" the group must ask first, with three
   answers: close the group and disconnect every node in it (plus every dependent node in other
   groups), hide the group and touch nothing, or cancel. The incident that prompted this: `w`
   hid the group while WARP stayed connected, the group could not be found, and afterwards TUN
   would not start with `server not found`.

The maintainer then added a live-diagnosis request: the packaged build is running (started with
`just run-package`); do not disturb it, but inspect its state to understand why TUN cannot be
enabled on any attempt and prints `server not found`.

## 2. State of the repository at the start

* `main` at `fed1b4f`, clean.
* Workspace green except four known `zapret::lan_relay` environment failures
  (`127.0.0.2`, `os error 49`).
* Version `0.1.97`, bundle staged in `dist/darwin-arm64`.
* The running packaged instance: PID 51754, database
  `~/Library/Application Support/NekoTUI/catalog-v1.sqlite3`, logs
  `~/Library/Logs/NekoTUI/nekotui.log`.

## 3. The live diagnosis (read-only)

The persisted plan in `runtime_state.desired_json` held **four** connections and a
`profile_id` that no longer exists in `profiles` (the only profile is `router1`,
`01a20a9d…`; the plan named `01a0ad57-121b-72e3-95db-a1498cd1b471`). Three of the four
server ids exist; `01a12ce8-21f6-7da1-b1d6-916e37e3ea95` (group `verified_configs.txt`) was
deleted from `servers` by a later import.

`AppService::toggle_tun` reads `DesiredRuntime` from the runtime, flips `tun_enabled`, and calls
`apply_runtime`. `load_runtime_specs` calls `load_compatible_server` for **every** connection, and
the missing row answers `ErrorCode::NotFound`, `"server not found"`. That refusal happens before
anything is applied, so **every** TUN move — `t`, `shift+t` from any group — fails with the same
sentence. The plan is otherwise live: the WARP sidecar and the two AUX `sing-box` processes are
running.

The fix is plan hygiene, not a TUN special case: a plan that names a server the catalogue no
longer holds is not a plan, and every runtime move must converge it. `apply_runtime` will prune
missing connections (with a `warn`), rewrite `profile_id` to the active profile, and resolve a
Primary for TUN when pruning removed it. `ensure_primary` will treat a remembered selection that
no longer exists as "no selection" rather than as a hard error.

## 4. Item map

| # | Item | State at start | Plan |
|---|---|---|---|
| 1 | `mieru` domain model, `ProtocolKind`, `RequiredBackend`, specs | not started (refused by name) | add types and accessors |
| 2 | `mieru` config renderer (JSON + env) | not started | `sidecar::mieru::render` with golden tests |
| 3 | Process owner: `env`, stdout capture | missing | extend `SidecarLaunch`/`RunningSidecar` |
| 4 | Engine/resolver/config for `mieru` | missing | `SidecarEngineKind::Mieru`, `mieru_path`, `NEKOTUI_MIERU` |
| 5 | Actor/admission and plan wiring | missing | `SidecarJob::Mieru`, `sidecar_job_for`, `up_single` |
| 6 | TUN: `process_path`, bypass endpoints, name forwarding | missing | compiler input split; `tun_bypass_endpoints` |
| 7 | Store: protocol/backend columns and CHECK | `sing_box_lx` is the last value | migration `0036` |
| 8 | Import/export `mierus://` and `mieru://` | refused by name | native parser + minimal protobuf |
| 9 | TUI badge, details, add-servers hint | none | badge `MIERU`, field list |
| 10 | Packaging: pin manifest, licenses, bundle | none | pin + notices; local bundle |
| 11 | `w`/`z` group-close modal | hides/stops immediately | three-answer modal |
| 12 | "Close group" backend operation | none | `close_group(group_id)` with dependents |
| 13 | TUN broken by a stale plan | live bug reproduced | prune in `apply_runtime`, resilient `ensure_primary` |

## 5. Decisions

* **D1. `mieru` is a sidecar, not a protocol implementation.** The brief's §0 verdict is followed:
  one more engine variant, one renderer, one resolver entry; the process is a loopback SOCKS5
  proxy, exactly the contract WARP/AWG/lx already use.
* **D2. The plan is pruned at the apply boundary.** A missing server cannot be a connection. The
  prune is in `apply_runtime` because that is the single funnel every runtime move passes, so no
  key can forget it and the persisted plan heals once.
* **D3. Closing a group is a backend operation, not a TUI loop.** The TUI cannot know which other
  connections depend on the group's nodes (third-level children point at a parent **port**, and a
  chain's Primary is the root); asking the service keeps that knowledge in the one place that owns
  the plan.
* **D4. Hiding stays local and cheap.** Hiding touches no process, no port and no accounting; it
  is a session fact, exactly as `warp_hidden` already was.
* **D5. The `mieru` link parsers do not run the binary.** `mieru://` is a protobuf `ClientConfig`
  and `mierus://` may carry a protobuf `TrafficPattern`; a small wire-format reader handles both.
  This avoids the design brief's residual risk (a password in `ps` during `mieru explain`).

## 6. Step log

| Date | Step | Result |
|---|---|---|
| 2026-11-25 | Recon: brief read, live DB/logs inspected | `server not found` traced to a deleted server in the persisted plan |
| 2026-11-25 | Working document opened | this file |
| 2026-11-25 | Domain, store, import, runtime, packaging, TUI fields | `mieru` accepted end to end; `cargo check` clean |
| 2026-11-25 | Plan pruning in `apply_runtime`; resilient `ensure_primary` | live `server not found` path converges |
| 2026-11-25 | `close_group` + `GROUP_CLOSE_PATH` + client method | dependency walk by parent port |
| 2026-11-25 | `GroupClose` modal, `zapret_hidden`, `w`/`z` routing | three answers; hide is reversible |
| 2026-11-25 | Tests: compiler name forwarding, process env/stdout, migration `0036`, group reduction, modal, hide | all green |
| 2026-11-25 | `xtask mieru` | 3.40.0 fetched, pin verified; root member spelling fixed |
| 2026-11-25 | `cargo test --workspace` | only the four known `zapret::lan_relay` environment failures |
| 2026-11-25 | `cargo clippy --workspace --all-targets` | exit 0; iteration warnings removed |
| 2026-11-25 | ADR-0251, ADR-0252, CHANGELOG, iteration report, version `0.1.98` | documentation complete |

## 7. Closing notes

* **The bundle is the one unfinished step.** `dist/darwin-arm64` belongs to the packaged instance
  the maintainer asked not to disturb, so `just package-macos` was not run. Everything it needs is
  in place, and `just mieru` already put the pinned binary in `target/nekotui-tools/bin/mieru`.
* **The stale-plan diagnosis is closed.** The pruning is in `apply_runtime`, which every runtime
  move passes, so a deleted server can no longer turn every TUN key into `server not found`.
* **A hidden live group is findable.** `w` reveals a hidden WARP group and `z` reveals a hidden live
  zapret tier without stopping it. The reported incident is the test for both halves.
* **What a live `mieru` still needs.** A real `mita` server to confirm the handshake end to end; the
  iteration covers the renderer, the plan, the process owner and the link parsers.
