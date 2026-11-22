# Iteration 83 — The resolver says what holds its port, a group row says what tested it, and a move never holds the keys

Status: **DONE** (2026-11-22)

## Intake

Six points from the maintainer, measured on macOS 27 (Colima) and on the live 0.1.82 build:

1. AdGuard/DoH does not start: `docker: failed to bind host port 127.0.0.1:53/tcp: address already
   in use`. Find what holds the port; repair in place when possible, otherwise show a modal that says
   what is blocked and what to do.
2. The group list must show which groups have a latency or speed tester running, and when the last
   test ran / how many days ago, and which kind it was — without a new per-frame database read, a
   render cost, or a blocking call.
3. The row number column is four cells, so 10 000 truncates. Give it five.
4. After `l` (WARP tester) and `l` again (mark), `Shift+C` freezes the whole interface for at least a
   minute, including `Ctrl+C` and `q`.
5. The same freeze, stated as an architecture request: network work (especially Xray and
   sing-box-lx sidecars) must be on its own thread/task and never on the render/event thread.
6. The central README's WARP section must say that colo is detected and marked, describe the `a`
   acquire flow (create/select a device, scan/select an endpoint, combine them into a WARP node),
   and note that WireGuard and MASQUE need two different devices but are otherwise reusable and
   can be combined with any endpoint/colo.

## Recon

| Point | Current behaviour | Evidence |
|---|---|---|
| 1 | `DnsService::run` asks Colima for its VM address (ADR-0071), but the Colima VM's Ubuntu `dnsmasq` listens on `0.0.0.0:53`; Docker cannot publish either `127.0.0.1:53` or `192.168.64.2:53`. The raw Docker stderr is recorded as an `engine_down` incident and shown verbatim. | reproduced on the live machine: `docker run -p 192.168.64.2:53:53` → `address already in use`; `colima ssh -- ss -lntup` → `dnsmasq` on `0.0.0.0:53` |
| 2 | `GroupSummary` has no test metadata; `group_manager_rows` prints name, kind, `server_count`, `revision`. Operations already carry `scope = group:<id>` / `all-groups` and `kind = LatencyTest`/`SpeedTest`. | `crates/neko-domain/src/group.rs`, `crates/neko-tui/src/modal/mod.rs`, `crates/neko-tui/src/app.rs::operation_matches_action` |
| 3 | `{:>4}` and `Constraint::Length(4)` for the `#` column in both server and zapret tables. | `crates/neko-tui/src/table.rs:90,179,215,224,233,645,660,675,690,704,831` |
| 4/5 | `ModalState::Chain` confirm calls `rt.block_on(client.set_chain(...))` on the event thread. Every other long move (plane, connect, WARP, exit, layer) already spawns a task and polls `is_finished()`; the chain is the last inline call. | `crates/neko-tui/src/app.rs:6090`; `PendingWork` and the poll loop at `app.rs:714-820` |
| 6 | README already documents per-row `colo`, live colo and the `w`→`a` panel, but not as one flow with the account/endpoint reconbination rule. | `README.md:200-231` |

## Design

### 1. Port 53 is a *runtime* port, and the refusal names its holder

* Duplicate publishes are still refused, but the `docker run` failure is translated before it leaves
  the engine: `PortBusy` + the holder observed (`dnsmasq` on the Colima VM, or whatever the runtime
  reports), plus the exact remediation.
* macOS/Colima remediation: move Lima's resolver off the VM address so Docker can publish AdGuard
  there:
  `colima ssh -- sudo sh -c 'printf "listen-address=127.0.0.1\nbind-interfaces\n" > /etc/dnsmasq.d/nekotui-zapret.conf && systemctl restart dnsmasq'`.
  This keeps the guest's DNS (it resolves through the gateway, not through this listener) and frees
  `192.168.64.2:53`; removing the file and restarting `dnsmasq` reverts it.
* The TUI already turns every `PublicError` into an `Error` modal; this iteration makes that modal
  contain a diagnosis instead of the Docker daemon's sentence.

### 2. A group row carries the last tester, and the active testers come from operations

* `groups.last_test_at` and `groups.last_test_kind` (`latency`/`speed`) are written next to the
  existing server measurement, only for a terminal verdict (`Running` is not a test).
* `GroupSummary` carries both; `GROUP_SELECT` reads two columns, no join, no scan.
* Active testers are **not** persisted: they are read from `UiState.status.operations` with the same
  `scope`/`kind` predicate the cancel keys already use, so a running sweep costs one existing Vec
  scan per draw and disappears with the operation.
* Row suffix: ` · ⏱ latency` / ` · ⇅ speed` while running, otherwise ` · lat 2h ago` /
  ` · spd 3d ago` (or ` · test 2h ago` for a pre-migration measurement with no kind).

### 3. Five cells for the row number

`{:>5}` and `Constraint::Length(5)` in both tables.

### 4/5. `Shift+C` becomes a task, like every other move

A `PendingChain` slot, spawned on the Tokio runtime, polled with `is_finished()` in the same loop as
the plane/connect/WARP slots. The confirmation returns immediately with a notice; `Esc`, `q` and
`Ctrl+C` keep working while `set_chain` waits on the runtime lock. A second chain press is refused
like any other move in flight.

### 6. README

Add a short "how a WARP node is born" flow with the two-account rule and the reuse/combination note.

## Verification plan

* Unit: group aggregate write is skipped for `Running`; `GroupSummary` carries the fields; row suffix
  for active/last/none; five-cell width; chain slot is `None` by default.
* `cargo fmt --all`, `cargo check --workspace --all-targets`, affected crate tests, `scripts/verify-static.py`.
* Read-only live probe of the port-53 diagnosis on the running Colima machine (no container start).
* README read-through; no live 0.1.83 instance.

## Progress

1. **Resolver port conflict — diagnosed.** `ContainerDnsEngine::start` now maps a busy publish to
   `PortBusy`, probes the runtime for the holder (`colima ssh -- sudo ss -lntup`) and returns the
   macOS/Colima repair in the detail. A loopback endpoint gets a discovery-first message instead of
   the dnsmasq command, and `publish_address` now falls back to `colima list --json` before loopback.
   `neko-control` records it as `PortLost` so a later status/doctor reads the right code. Tests:
   `a_refused_port_53_names_the_port_and_the_repair`, `a_loopback_refusal_points_at_colima_discovery`,
   `the_list_fallback_finds_a_running_profile_and_skips_a_stopped_one`,
   `another_runtime_failure_is_not_relabelled`.
2. **Group test metadata — done.** `0030` adds `groups.last_test_at/last_test_kind`; `patch_latency`
   and `patch_speed` update them in the same transaction for terminal verdicts only; `GroupSummary`
   carries both; `group_manager_rows` adds `⏱ latency`/`⇅ speed` for a running operation and
   `lat/spd/test <age>` for the last one. Tests: `a_group_records_the_last_tester_and_its_kind`,
   `a_running_tester_marks_its_group_and_is_not_persisted`,
   `a_group_row_says_when_its_last_tester_ran_and_which_one`.
3. **Five-cell numbering — done.** Both tables and their width functions; test
   `the_row_number_column_fits_five_digits`.
4/5. **`Shift+C` no longer blocks — done.** `PendingChain` + `apply_pending_chain`, refusal while in
   flight, chain task aborted on exit and `stop_runtime` bounded at 10 s. Tests:
   `the_chain_confirmation_returns_before_the_backend_answers`,
   `a_chain_change_in_flight_refuses_another_move`.
6. **README — done.** WARP section now has the node-birth flow and the two-account reuse rule.

## Verification

* `cargo fmt --all --check` — passed.
* `cargo check --workspace --all-targets` — passed (only the workspace's pre-existing manifest
  warnings).
* `cargo test -p neko-domain -p neko-store -p neko-tui` — passed (169 + 57 + 399 tests).
* `cargo test -p neko-control --lib` — passed (192 tests, 1 ignored).
* `cargo test -p neko-runtime dns::` — passed (all DNS tests).
* `cargo test -p neko-runtime --lib` — 4 pre-existing `zapret::lan_relay` failures: the test binds a
  LAN address this machine does not have (`AddrNotAvailable`); unrelated to this iteration.
* `python3 scripts/verify-static.py` — 280 passed, 0 failed, 1 known warning about build caches.
* Live read-only check: `colima ssh -- sudo ss -lntup` names `dnsmasq` on `0.0.0.0:53`;
  `docker run -p 192.168.64.2:53:53` reproduces `address already in use` without changing anything.

## Result

Implemented as designed; ADR-0220, ADR-0221 and ADR-0222 record the decisions.

- **Port 53:** the failure is now a `PortBusy` modal with the real holder and the reversible repair;
  the product does not edit the VM's system resolver on its own.
- **Groups:** one aggregate update per terminal measurement, no list-time scan; running testers come
  from the operation list and vanish with it.
- **Freeze:** the chain toggle is a task like every other move; the keys, `q` and `Ctrl+C` stay live,
  and the embedded stop is bounded.
- No live 0.1.83 instance was started; the running application and its database stayed read-only.
