# Chain spike results — v1

**Scope:** the gates of the chain implementation handbook, §3.1 (`G0`). Started in iteration 43,
extended in iteration 44.

**Result of this record:** the four gates that can be answered by a **binary** — S-CFG, S1, S3 and
S5 — have been run on the pinned engines and are `passed`, each with a control that shows the run
was not vacuous. The gates that need a **live remote peer** or a lossy link (S4, S8, S-R12, and the
live halves of S1 and S3) remain `not-run`, with the reason per row.

## Environment of iteration 44

- macOS arm64 (Darwin), workspace at `~/Dev/nekoray_tui4_rust`.
- Pinned engines present locally: `dist/darwin-arm64/bin/sing-box` → `sing-box version 1.14.3`
  (the `upstream/sing-box.toml` pin) and `dist/darwin-arm64/bin/xray` → `Xray 26.3.27` (the
  `upstream/xray.toml` pin). Both are the pins, not development snapshots.
- Network reachable, which S5's control leg needs.
- `curl` present, used as the SOCKS client in S5.
- Exact command for every row below:
  `cargo test -p neko-runtime --locked --features warp --test chain_live -- --ignored --test-threads=1`
  (the `just chain-spikes` recipe). The test file refuses to run quietly without a pinned binary: it
  panics naming every path it tried and the `NEKOTUI_SING_BOX` / `NEKOTUI_XRAY` overrides.

## Gates

| Gate | Question | Blocks | Status | Evidence | What is still open |
|---|---|---|---|---|---|
| S-CFG | `sing-box check` accepts `users` on socks-inbound and `username`/`password`/`version` on socks-outbound at 1.14.3 | PR A | **passed (config)** | 1.14.3 accepted both the Primary config built by `chain_in_inbound` + `chain_in_rule` and the AUX config built by `set_detour` + `chain_hop_socks`. The control — `users` renamed to `userz` — was refused with `json: unknown field "userz"`, so the decoder is strict and the pass is evidence about the names. | nothing: the field names in `neko-runtime/src/chain.rs` are confirmed on the pin |
| S1 | Aux without `domain_resolver`, with `detour`, passes `check` and sends zero `udp/53` queries | PR A | **passed (config) / not-run (DNS)** | 1.14.3 accepted the AUX config with the key removed, and also accepted the same config with `domain_resolver` present — which is what makes `CD-08` a policy choice rather than a schema requirement. | the second half: zero `udp/53` queries needs a live run with a packet capture |
| S3 | `finalmask.noise` and `sockopt.dialerProxy` together on Xray 26.3.27; a curl through the WGx aux shows UDP in the primary log | WGx in chain | **passed (config) / not-run (live)** | 26.3.27 accepted a real sidecar config rendered by `warp::xray_wg::render` with the hop merged in by `ensure_dialer_proxy` and `chain_hop_xray` appended; the merge left `finalmask` and other `sockopt` keys intact. The plain sidecar config was checked first as a control. **Weaker evidence than S-CFG**: Xray tolerates unknown fields, so this rules out a parse error and nothing more. | the live half: a curl through a real WGx AUX with UDP visible at the Primary |
| S5 | Remote primary unreachable with the process alive: aux request fails, nothing goes direct | PR A (blocker) | **passed** | Two runs of one config shape. **Leg A** (`proxy` is a working `direct` outbound): a request through `chain-in` with the session credentials **succeeded**, which proves the credentials are accepted and the route rule really sends `chain-in` traffic to the tag it names. **Leg B** (`proxy` points at a closed port, `direct` still declared): the same request **failed**, and the engine was still alive afterwards. A plain SOCKS inbound routed to `direct` succeeded in each leg as a harness control. | nothing at the engine level: sing-box 1.14.3 does **not** fall back to `direct` when the chain's proxy is dead. The application-level half (an AUX whose hop is dead) needs PR A to exist |
| S9 | Reproduce P0.1 and P0.2 before the fix | P0 | **passed** | `with_primary_keeps_every_aux_when_the_plan_has_no_primary` and `a_block_holding_the_default_port_moves_the_bridge_above_it` are compiled and green (`cargo test -p neko-control with_primary`, `cargo test -p neko-domain tun_bridge`). | nothing |
| S2 | `detour` onto a socks sidecar for WG | — | not-run | — | decision `CD-04` does not depend on it |
| S4 | Protocol matrix at 0, 1, 3 % loss | release | not-run | — | needs a lossy link and live servers; Hy2 and TUIC stay `Warned` until run |
| S-PORT | OS ephemeral range does not overlap `20000…32767` | — | **passed (by construction)** | `CHAIN_PORT_LAST = 32767` is below every desktop platform's ephemeral start (`32768` on Linux, `49152` on macOS and Windows); `ports::chain_port_tests::the_window_sits_below_the_smallest_ephemeral_range` asserts it. | a machine with a widened range can still collide; handbook §6 accepts the retry and `PortBusy` there |
| S-R12 | Whether a WGx sidecar must restart when the primary restarts | — | not-run | — | `CD-09` applies in either case |
| S6 | Upstream proxy option in usque 4.2.1 | Mu | not-run | — | `usque --help` on the pinned binary; Mu stays `Unsupported` (`CD-25`) |
| S8 | MTU through the chain | — | not-run | — | needs a live chain; MTU is not changed |
| S10 | Open Xray issues at release | Xray update | not-run | — | the pin is not changed |

## What this changes in the design

- **S3's config half removes the largest single risk to WGx in chain.** The handbook's fallback —
  `WGx` becomes `Unsupported(WgDisabled)` — is triggered by `finalmask` and `sockopt.dialerProxy`
  failing to coexist. On the pin they coexist, so the `WGx` row of `ChainSupport` stays `Supported`.
  The live half (does the tunnel actually carry traffic) is still unproven, and `CD-04`'s own gate
  sentence still stands.
- **S5 removes the release blocker at the engine level.** The handbook treats "does sing-box leak a
  chained request out of the local interface when the chain breaks" as a ship-stopper. Measured: it
  does not. That answer is a property of sing-box 1.14.3, so it is re-measured on every pin upgrade
  (`R13`, handbook §14.3) — the same command, no new work.
- **S-CFG confirms the field names the builders emit**, so the `S-CFG` fallback ("fix the names,
  change no architecture") is not needed.

## Rule

A gate row changes to `passed` only with the command output attached, on the pinned binary, in the
iteration that ran it. A `not-run` row is never converted to `passed` by reading source. A `passed`
row with a `not-run` half names that half explicitly, because "the config parses" and "the tunnel
carries traffic" are different claims.
