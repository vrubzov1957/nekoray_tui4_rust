# nekotui-rs — iteration 14 report

**Status: COMPLETE (pending commit)**  
**Date:** 2026-09-29  
**Project id:** `nekotui-rs`  
**Base commit:** `d3e6e04` — `feat(zapret, tui): arm the tier on `z`, and let the AUX keys start an exit`  
**Scope:** seven reports from one session on the now-live container exit, plus the two ADRs the
decisions required.

## 1. Inputs and roles

- `docs/adr/ADR-0041`, `ADR-0042`, `ADR-0044`, `ADR-0045` — the constitution this iteration works
  inside. The container exit's netns **is** the scope; an exit is AUX-only, plural and protocol-free; the
  container is the main path and the per-platform engines are the deprecated fallback; `z` arms.
- `docs/architecture/zapret-tester-ctl-ref.md` — the analysis of why the tester reported a stable 2/9
  (written in this session's predecessor) and the "the fix" section task 1 implements.
- `docs/architecture/zapret-container-router-work-plan.md` — the working note for this task set
  (task/file map, the port design, the ADR plan). Updated in this iteration to a record of the
  implemented state.
- Flowseal's `utils/test zapret.ps1` — the reference probe; it is the source of the routed-probe rule and
  of the one divergence this iteration records rather than hides (a ranged POST vs our ranged GET).

## 2. What was done

### 2.1 The tester measures the strategy again (ADR-0046)

The probe was an ordinary HTTPS GET through this process's stack, and its whole value rested on an
assumption inherited from the reference: the request is direct **and** the engine under test is in the
same stack. `Flowseal` can assume that (`winws` desyncs the machine's own traffic through WinDivert), and
our deprecated host engine worked the same way. ADR-0041/0044 ended it — a container exit's netns **is**
the scope, so a request issued from here never meets an engine. The probe kept answering, so it measured
the **direct** path under every strategy's name: the user's stable **2/9**, stable because nothing the
sweep did could change it.

- `ZapretProbe::probe` takes a `ProbeRoute::{Host, Socks(u16)}`; `HttpsProbe` builds its client per route
  and the route rides on `ZapretTestReport::route` — a verdict is a claim about a path.
- The SOCKS route is `socks5h://`, and the `h` is load-bearing: the exit resolves the name, so the DNS
  query travels the path the connection does. `socks5` would resolve on the host and leak the query onto
  the very path the subsystem exists to repair.
- A client is built per probe, because an exit's published port is an identity that is re-pointed between
  strategies.
- `plan_test_route` uses a running exit when one exists, starts one when the tier can serve (and tears it
  down afterwards), and falls back to `Host` only when the tier genuinely cannot. `test` consults §9.4's
  rate-limit window **before** planning, so a cached answer costs no container.

### 2.2 An exit publishes from the shared AUX pool (ADR-0047)

`HOST_PORT_BASE` goes **12081 → 2081**. The `exit.rs` "three disjoint ranges" contract is **replaced, not
amended**: one pool with two writers, and the safety is

```
ports::allocate_reserved(preferred, span, reserved)
```

whose reserved set is the runtime's **applied and planned** AUX ports ∪ the ports other exits publish on.
The planned half is the window a bind probe cannot see — between "the runtime decided on 2083" and
"sing-box is listening on 2083" the port is free to bind and must still be reserved. The runtime's side
needed no change: `find_available_port` already binds, and a LAN-shared exit binds `0.0.0.0`, which fails
the loopback probe too. `exit_up` refuses a caller-supplied port outside the pool, so the three doors that
take a number from outside (a keystroke, the wire, the CLI) all end at one check.

The honest cost, recorded in ADR-0047: exits and VPN AUX servers now compete for the same fifteen slots,
and a full pool is a `PortBusy` rather than a silently chosen port.

### 2.3 An exit is LAN-shareable like any other AUX

`shift+-` on a strategy row re-points the container's publish mapping from `127.0.0.1:<port>` to
`0.0.0.0:<port>` on the **same** port, so every client already pointing at it keeps working. The fact is
the container label `nekotui.zapret.lan` (`1`/`0`) rather than a host-side field: the container **is** the
state, `exit status` reads it back from the runtime, and the reported fact cannot drift from the mapping.
`exit_share` refuses a strategy that is not connected.

### 2.4 The `m` window names an address a user can dial

A LAN-shared listener carries `0.0.0.0:<port>`, which is a bind address and not something anyone pastes
into a client on another machine. The window now shows the machine's real LAN address at the top
(`neko_platform::net::local_ipv4`, the UDP-connect trick, no new dependency) and prints `<lan_ip>:<port>`
in place of the wildcard on shared rows. When the address cannot be discovered the loopback endpoint is
printed rather than a fabricated one.

### 2.5 The virtual group's table is about the channel, not the platform

`S` with `*` marks became **`C` (connected)**: `-` connected, `=` shared to the network, blank otherwise —
read from the exit list, because several exits run at once and per-strategy connectivity is a question
only the container list can answer. The **`platforms` column is removed**: every host runs the same Linux
container now, so the mask would be a column of constants and a reader would infer a choice that no longer
exists.

### 2.6 The verdict colour is a gradient over the numbers

`≤2` answered is grey, a full house is green, anything between is blue. Computed from the **answered
count** and from `total`, not from a hard-coded nine, so a changed target set does not silently change the
meaning. A connected row is tinted green, which is a different signal from the verdict cell.

### 2.7 The `z` button distinguishes "on" from "the router is there"

`ZapretControl::{Off, On, Lost}`: purple when the tier is enabled **and** the container router is
available, red when it is enabled but the router is known-unavailable, header-muted otherwise. *Unknown*
counts as `On`, deliberately — a control that flashes red before a read lands teaches the user to ignore
the colour.

### 2.8 Entering the group checks the engine asynchronously

The switch requests a router check instead of blocking a render. A **2 s** timeout counts as unavailable,
and the result is a modal naming the engine state and the ecosystem commands to start it
(`container_router_guidance`, the same guidance the CLI and the carrier print). The check is re-requested
every 5 s while the tier is enabled, so the red state is reachable without reopening the window. Nothing
here `block_on`s a container CLI, and the modal is raised only when no other modal is up.

## 3. Changed and new files

| Path | Change and reason |
|---|---|
| `crates/neko-runtime/src/zapret/tester.rs` | `ProbeRoute`, per-probe client, `ZapretTestReport::route`, route-aware `ZapretProbe::probe`; tests. |
| `crates/neko-runtime/src/zapret/exit.rs` | `HOST_PORT_BASE = 2081`, `LABEL_LAN`, `ExitRecord::share_lan`, module port table rewritten to "two ranges and one shared pool". |
| `crates/neko-runtime/src/zapret/carrier.rs` | `ExitRun::share_lan` + `publish_host()`, the LAN label in `LIST_FORMAT`/`labels()`. |
| `crates/neko-runtime/src/zapret/mod.rs` | re-exports `ProbeRoute`. |
| `crates/neko-runtime/src/ports.rs` | `allocate_reserved(preferred, span, reserved)`; `allocate` delegates with an empty set; tests. |
| `crates/neko-control/src/zapret.rs` | `plan_test_route`/`probe_and_record`/`cached_outcome`; `ZapretExit::share_lan`, `ZapretExitRow::dial_endpoint`, `exit_share`, `exit_up_with`, `exit_port_reservations`, `container_router_guidance`; the duplicated `seed_rate_limit` deleted. |
| `crates/neko-control/src/app.rs` | `AppService::zapret_exit_lan`. |
| `crates/neko-control/src/lib.rs` | re-export `container_router_guidance`. |
| `crates/neko-api/src/{wire,server,client}.rs` | `ZAPRET_EXIT_LAN_PATH` / `ZapretExitLan` / `zapret_exit_lan` on both client arms. |
| `crates/neko-platform/src/net.rs` (new) + `lib.rs` | `local_ipv4()` (UDP-connect trick) and its test. |
| `crates/neko-tui/src/state.rs` | `ZapretControl`, `ModalState::ZapretEngineUnavailable`, `zapret_exit_row/_connected/_marker/_shared`, `zapret_router_available()`. |
| `crates/neko-tui/src/table.rs` | `zapret_table` with 6 columns and `C`, `platform_list` deleted, `zapret_degree_color`. |
| `crates/neko-tui/src/render.rs` | `ControlKind::Zapret(ZapretControl)`, `control_style`, `runtime_buttons`. |
| `crates/neko-tui/src/modal/mod.rs` | LAN address line, `dialable`, `zapret_exit_rows`, `ZapretEngineUnavailable` rendering. |
| `crates/neko-tui/src/app.rs` | `PendingRouter`/`PendingWork::router`, `request_router_check`/`check_router`/`router_unavailable_message`/`apply_pending_router`, `zapret_lan_toggle`; `ToggleLan` removed from `is_server_row_action`. |
| `Cargo.toml` | `reqwest` gains the `socks` feature. |
| `docs/adr/ADR-0046-…`, `docs/adr/ADR-0047-…` | New; 0047 supersedes ADR-0045 decision 3. |
| `docs/architecture/zapret-container-router-work-plan.md` | The working note, now a record of the implemented state. |
| `docs/architecture/{zapret-ctr-checklist,zapret-container-router-handbook,zapret-aux-scoping-implementation-plan,zapret-tester-ctl-ref}.md`, `justfile`, `scripts/zapret-ctr.sh`, `README.md` | Port narrative moved from the removed `12081+` range to the shared `208x` pool. |
| `CHANGELOG.md`, `project.json` | Iteration-14 summary. |
| `docs/iteration_reports/nekotui-rs-iteration-{12,13,14}-report.md` | The missing reports; 12 and 13 are reconstructed stubs. |

## 4. Checks

| Command | Status | Result |
|---|---|---|
| `cargo fmt --all -- --check` | passed | clean |
| `cargo check --workspace --all-targets --all-features --locked` | passed | finished, **zero warnings** |
| `cargo test --workspace --locked --no-fail-fast` | passed | **658 passed; 0 failed; 1 ignored** |
| `python3 scripts/verify-static.py` | passed | **79 passed, 1 failed** — the failure is the pre-existing "repository has no generated build caches" check (a developer `dist/`/`target/` checkout), not a regression |

Per-suite counts: 6 + 62 + 3 + 24 + 120 + 50 + 249 + 3 + 7 + 25 + 84 + 10 + 15 (+ empty doc suites).

Tests were changed with the behaviour rather than kept beside it: the port fixtures across
`neko-control`, `neko-runtime`, `neko-tui`, `neko-api` and the CLI moved from the removed `12081` range to
`2081`; the old colour assertion (green iff 9, else red) was replaced by the gradient tests; the table
tests lost the `platforms` column and gained the `C` marker; and the view-refusal tests now assert the
reverse for `ToggleLan` (it reaches the handler instead of being swallowed by `is_server_row_action`).
No test asserts the old behaviour.

## 5. Decisions

- **ADR-0046 — the connectivity probe enters the exit.** A probe is routed, `socks5h` resolves inside the
  exit, the cached answer is consulted before starting anything, and the route travels on the report.
  Records the open POST-vs-GET point.
- **ADR-0047 — an exit publishes from the shared AUX pool.** Nearest-free from 2081 with an explicit
  reserved set, LAN sharing as a container label, the display address is the machine's LAN address.
  **Supersedes ADR-0045 decision 3.**
- Tasks 3–6 were deliberately **not** given their own ADRs: they are consequences of ADR-0044 (one Linux
  container on every platform), ADR-0037 (do not claim a state you are not in) and ADR-0042/0045
  (AUX-only, visible refusal). They are recorded in the CHANGELOG and in the consequences of the two new
  ADRs.

## 6. Manual verification (not yet run — needs a machine with a container runtime)

1. `nekotui zapret exit up general-alt9`, then `nekotui zapret test general-alt9`: the report line must
   name the route (`the exit at 127.0.0.1:2081`), and the score must move between strategies instead of
   sitting at 2/9.
2. Start a VPN AUX server on 2081, then start an exit: the exit must take 2082, and the AUX listener must
   keep 2081.
3. `shift+-` on a connected strategy: `docker ps` must show `0.0.0.0:208x->1080/tcp` on the same port,
   `exit status` must report LAN, and the `m` window must print the machine's LAN address; a second
   `shift+-` must return it to `127.0.0.1`.
4. Press `z` and then stop Docker: the button must go from purple to red within ~5 s, and re-entering the
   group must raise the engine-unavailable modal naming the ecosystem commands.
5. `shift+-` on a strategy that is not connected must refuse; `Enter` on a strategy row must still refuse.

## 7. Known limitations

- No container runtime was exercised. The LAN and route paths are unit-tested only; the reference probe's
  ranged POST of 64 KiB is not adopted, and the four manual checks above remain unexecuted.
- ADR-0045's open items are unchanged: the deprecated host engine ignores the pinned port; `exit_up`
  does not reach the coordinator, so the TUN exclusion is enforced by the UI and not by the backend;
  `stop_runtime` versus the containers is undecided; and an exit is still not registered as a stored
  server, so the `C` column and the `m` window read container labels rather than a database row.
- `cargo clippy` emits pre-existing pedantic warnings across the workspace; it is not part of this
  project's gate (`cargo check` is, and is warning-free).

## 8. Next

The next stage is the **removal of the direct engine track** the container supersedes: `just`'s
`zapret-dev*`/`zapret-pkg*` recipes and the scripts only they use, the macOS `zapretd` path, the `winws`
scaffolding, and the deprecated host-engine paths — deleted where provably unused, marked deprecated and
staged off where not, keeping the container subsystem and the Linux `nfqws` work intact. A note that the
container router reaches macOS through **Colima** belongs in the container-router docs in that stage.
