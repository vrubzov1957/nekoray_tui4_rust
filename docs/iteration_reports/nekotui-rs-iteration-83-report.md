# Iteration 83 report: the resolver's port is diagnosed, a group row names its tester, and `Shift+C` never holds the keys

**Project:** NekoTUI Rust · **Date:** 2026-11-22 · **Working document:** `docs/working/nekotui-rs-iteration-83-working.md`

## Status

**SUCCESS**

All six intake points are implemented. The DNS port conflict is diagnosed and explained in the error
modal with a reversible repair; groups carry the last tester and mark a running one; the number column
fits five digits; the chain toggle no longer runs on the event thread; the README WARP flow is
described.

## What was done

1. **AdGuard/DoH on macOS/Colima — done.** A refused `docker run` is translated to `PortBusy`. On
   macOS the engine asks the runtime (`colima ssh -- sudo ss -lntup`) who holds `:53`, then the error
   modal names the holder (Lima's `dnsmasq` on `0.0.0.0:53`), explains why no container can publish
   port 53 in that VM, and gives the `bind-interfaces`/`listen-address=127.0.0.1` command plus the
   undo. A loopback endpoint is handled as the discovery fallback instead: the modal sends the user
   to `colima status/list --json` and `docker context show`, and the address discovery itself now
   falls back to `colima list --json` before choosing loopback. Evidence:
   `crates/neko-runtime/src/dns/engine.rs::publish_failure`,
   `crates/neko-runtime/src/dns/endpoint.rs::parse_colima_list`,
   `crates/neko-control/src/dns.rs` (records `PortLost`), tests
   `dns::engine::tests::a_refused_port_53_names_the_port_and_the_repair`,
   `a_loopback_refusal_points_at_colima_discovery`,
   `dns::endpoint::tests::the_list_fallback_finds_a_running_profile_and_skips_a_stopped_one` and
   `another_runtime_failure_is_not_relabelled`. Live read-only reproduction:
   `docker run -p 192.168.64.2:53:53` → `address already in use`; `colima ssh -- sudo ss -lntup` →
   `dnsmasq`.
2. **Group list tester marks — done.** Migration `0030` adds `groups.last_test_at/last_test_kind`;
   the latency and speed writes update them in the same transaction and skip `Running`. The running
   mark comes from the in-memory operation list (`scope = group:<id>`/`all-groups`), so it disappears
   with the operation. The follow-up restyled the viewer: the icon (`⏱`/`⇅`) is always drawn and is
   followed by yellow `testing...`, the local absolute `YYYY-MM-DD HH:MM` of the last run, or
   `never`; only the name is white, the server count is yellow, the rest is muted, and the cursor is
   a full-width highlight. Evidence:
   `crates/neko-store/src/actor.rs::touch_group_test`,
   `crates/neko-tui/src/modal/mod.rs::group_manager_rows`,
   `crates/neko-tui/src/local_time.rs::format_local_datetime`, tests
   `a_group_records_the_last_tester_and_its_kind`,
   `a_running_tester_marks_its_group_and_is_not_persisted`,
   `a_group_row_says_when_its_last_tester_ran_and_which_one`,
   `a_group_row_colours_only_its_name_and_its_server_count`,
   `the_cursor_is_a_full_width_background`,
   `a_datetime_is_the_local_wall_clock_at_that_instant`.
3. **Five-cell row number — done.** `{:>5}` and `Constraint::Length(5)` in both tables. Evidence:
   `crates/neko-tui/src/table.rs`; test `the_row_number_column_fits_five_digits`.
4. **`Shift+C` freeze — done.** The confirmation spawns `PendingChain`, sets a notice and returns;
   the event loop polls it like the plane/connect/WARP slots. A second move is refused while it is in
   flight. On an embedded exit the chain task is aborted and `stop_runtime` is bounded at ten seconds.
   Evidence: `crates/neko-tui/src/app.rs` (`PendingChain`, `apply_pending_chain`,
   `refuse_while_switching`); tests
   `the_chain_confirmation_returns_before_the_backend_answers`,
   `a_chain_change_in_flight_refuses_another_move`.
5. **Network work vs. the interface — done, same change as 4.** The chain toggle was the last
   `rt.block_on` on the confirm path; sidecars and applies now run in the spawned move. The bounded
   shutdown keeps `q`/`Ctrl+C` from waiting indefinitely on a backend busy with a sweep.
6. **README WARP section — done.** It now describes the WARP node as device + endpoint, the `a` panel
   flow (`Get device` → `n Scan` → `s Select node` → `y Create`), the detected and marked colo, and
   the two-account rule with reusable/combinable devices and endpoints. Evidence: `README.md`, WARP
   section.

## Follow-up: group viewer styling and tester re-check

Within the same iteration the maintainer asked for the viewer's final shape and for a check that the
tester had not slowed down.

- **Viewer.** The name is the only white value; the position, kind, `srv`, `rev` and tester state are
  muted; the server **count** itself is yellow. The cursor is a full-width `SELECTION` background
  like the WARP panel, not `>`, padded to whole viewport lines so a wrapped name stays highlighted.
  The tester icon is always drawn: yellow `testing...` while an operation holds the group, otherwise
  the last run's local `YYYY-MM-DD HH:MM`, or `never` (clock as the neutral default when the kind
  predates `0030`).
- **Tester speed.** `SPEED_TEST_PARALLELISM = 3` is unchanged, so a three-row batch is all *Running*
  until each probe returns; `SPEED_TIMEOUT = 12 s` bounds one attempt. Iteration 83 added one indexed
  group `UPDATE` per terminal verdict inside the serialized store actor — microseconds beside the
  process start and transfers, and skipped for `Running`. `tester.rs`, the Xray/sing-box-lx start and
  the timeouts are unchanged. Three chained Xray probes each start their own sidecar and run an
  8–16 MiB down / 8 MiB up sample through the chain, so tens of seconds is expected; no global lock
  serializes them. No regression attributable to iteration 83.

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-runtime/src/dns/engine.rs` | modified | Translate a busy publish into `PortBusy` with the runtime holder and the platform repair |
| `crates/neko-runtime/src/dns/endpoint.rs` | modified | Fall back to `colima list --json` before choosing loopback |
| `crates/neko-control/src/dns.rs` | modified | Record a busy publish as `PortLost`, not `EngineDown` |
| `crates/neko-domain/src/group.rs` | modified | `GroupTestKind`; `GroupSummary.last_test_at_ms/last_test_kind` |
| `crates/neko-store/migrations/0030_group_last_test.sql` | new | Two additive group columns and the time backfill |
| `crates/neko-store/src/migrations.rs` | modified | Register `0030`, bump the schema version, update the rewind tests |
| `crates/neko-store/src/actor.rs` | modified | Read the two group columns; keep the aggregate in `patch_latency`/`patch_speed` |
| `crates/neko-store/src/layer.rs` | modified | Rewind `0030` in the additivity tests; allow `groups` as a later-changed table |
| `crates/neko-tui/src/app.rs` | modified | `PendingChain`, polling, refusal, bounded shutdown, tests; five-cell literal |
| `crates/neko-tui/src/table.rs` | modified | Five-cell number column in server and zapret tables; test |
| `crates/neko-tui/src/modal/mod.rs` | modified | Styled group rows, full-width cursor, always-present tester icon and absolute time; tests |
| `crates/neko-tui/src/local_time.rs` | modified | `format_local_datetime` for the absolute group-row time |
| `crates/neko-tui/src/{state,render,reducer}.rs`, `crates/neko-control/src/{app,groups}.rs` | modified | New `GroupSummary` fields in fixtures/literals |
| `scripts/verify-static.py` | modified | The group-row invariant follows the split-span `srv`/`rev` shape |
| `README.md` | modified | WARP node flow, colo marking, two-account rule |
| `CHANGELOG.md` | modified | Iteration 83 entry |
| `docs/adr/ADR-0220-…`, `ADR-0221-…`, `ADR-0222-…` | new | Move is a task; group tester aggregate; port-conflict diagnosis |

## Key decisions

- Every long move is a spawned task; a future move adds a slot rather than calling `block_on` —
  `ADR-0220`.
- The group tester aggregate is two columns on `groups`, not a `MAX(servers…)` per list read; a
  running tester is never persisted — `ADR-0221`.
- A busy resolver port is diagnosed as a port, with the holder and a command, and is not repaired
  behind the user's back — `ADR-0222`.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo fmt --all --check` | passed | — |
| `cargo check --workspace --all-targets` | passed | Only pre-existing manifest warnings (`tokio-stream`, `authors`, `repository`, unused deps) |
| `cargo test -p neko-domain -p neko-store -p neko-tui` | passed | 169 + 57 + 403 tests, 0 failures |
| `cargo test -p neko-control --lib` | passed | 192 tests, 1 ignored, 0 failures |
| `cargo test -p neko-runtime dns::` | passed | 46 DNS tests, including the diagnostics and the `colima list` fallback |
| `cargo test -p neko-runtime --lib` | failed (pre-existing) | 4 `zapret::lan_relay` tests bind a LAN address this machine does not have (`AddrNotAvailable`) |
| `python3 scripts/verify-static.py` | passed | 280 passed, 0 failed, 1 known warning about build caches |
| Live DNS probe | passed (read-only) | `colima ssh -- sudo ss -lntup` shows `dnsmasq` on `0.0.0.0:53`; a temporary `docker run -p 192.168.64.2:53:53` reproduced the exact `address already in use` and was removed |
| `cargo run` / live 0.1.83 | not run | The user's running instance and database stayed read-only |

**Pre-existing errors** (existed before the iteration):
- `crates/neko-runtime` `zapret::lan_relay` tests: `AddrNotAvailable` when binding the machine's LAN
  address. Not touched by this iteration; the DNS subset passes.

**Fixed errors and their regression tests**:
- Busy port 53 was reported as a raw Docker failure — test
  `a_refused_port_53_names_the_port_and_the_repair`.
- A group list had no tester metadata — tests
  `a_group_records_the_last_tester_and_its_kind`,
  `a_running_tester_marks_its_group_and_is_not_persisted`,
  `a_group_row_says_when_its_last_tester_ran_and_which_one`,
  `a_group_row_colours_only_its_name_and_its_server_count`,
  `the_cursor_is_a_full_width_background`,
  `the_selected_row_is_a_full_width_highlight_with_a_white_name_and_yellow_count`,
  `a_datetime_is_the_local_wall_clock_at_that_instant`.
- `Shift+C` blocked the event thread — tests
  `the_chain_confirmation_returns_before_the_backend_answers`,
  `a_chain_change_in_flight_refuses_another_move`.
- Four-cell numbering truncated 10 000 — test `the_row_number_column_fits_five_digits`.

## Commands

```bash
# build
cargo check --workspace --all-targets

# tests
cargo test -p neko-domain -p neko-store -p neko-tui
cargo test -p neko-control --lib
cargo test -p neko-runtime dns::

# static
python3 scripts/verify-static.py
```

**Manual verification:**
1. On macOS/Colima, press `Shift+H` with `dnsmasq` still on `0.0.0.0:53`. The error modal must name
   the holder and the `colima ssh …` command instead of only Docker's sentence.
2. Run the printed command, press `Shift+H` again. The resolver should start and the system resolver
   point at the VM address; `nekotui dns status` should show `on`.
3. Open `G`. A group with `l` running must show `⏱ latency`; after it finishes, `lat just now`; the
   speed tester must show `⇅ speed` / `spd …`.
4. With a WARP speed test running, press `Shift+C` and then `q`. The interface must answer immediately
   and leave within the ten-second stop budget, not after a minute.

## Not done and limitations

none

## Notes for the next iteration

- The macOS repair is guided, not automatic, because it edits the VM's system resolver. If a later
  iteration wants a one-key fix, it should be a separately confirmed `dns port-fix` transaction with
  its own journal and undo.
- `GroupSummary` grew two fields; any external API client built before this snapshot still decodes
  them thanks to `serde(default)`.
- The `lan_relay` failures are environmental and should be checked on a machine with a non-loopback
  LAN address before treating them as regressions.
