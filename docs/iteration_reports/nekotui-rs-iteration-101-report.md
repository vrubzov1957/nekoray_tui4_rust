# Iteration 101 report: the TUN excludes the endpoint the tunnel really dials

**Project:** NekoTUI (Rust/ratatui) · **Date:** 2026-11-26 · **Working document:** `docs/working/nekotui-rs-iteration-101-working.md`

## Status

**SUCCESS**

Two reported defects are fixed at their cause: enabling the TUN captured the WARP transport because
the route excluded the stored tunnel instead of the anycast endpoint the sidecar dialled, and a closed
terminal left the process alive at one core because the console reader could not be joined. The
subscription `valid_count` is now recorded on add and survives JSON export/restore, and the README
states the measured scale with its limit. The live toggle and the live terminal close are manual
checks on the next packaged build; the running packaged instance was left untouched.

## What was done

1. **TUN loses connectivity while a WARP node is Primary — done.** The live diagnosis compared
   `tun-25.json` (excluded `162.159.192.3/32`) with the sidecar config and the TUN's connection list
   (dialled `8.34.146.44:1074`). `LiveSidecar::wireguard_endpoint()` parses the live `via`
   (`wg:<ip>:<port>`), `wireguard_endpoints()` keeps only those records, and
   `AppService::load_runtime_specs` appends them to the route exclusions while `tun_enabled`. The
   stored tunnel stays excluded, and a busy actor logs a warning instead of failing the apply.
   `ADR-0256`. Tests: `only_a_wireguard_attempt_answers_a_live_endpoint`; the existing
   `the_tun_keeps_the_plans_tunnel_endpoints_out_of_its_route` still proves the list becomes
   `/32`/`/128` routes.
2. **Closing the terminal leaves `nekotui` at 100 % CPU — done.** `neko_platform::terminal::stdin_hung_up`
   polls stdin with a zero timeout through safe `rustix` (only when stdin is a tty, because crossterm
   reads `/dev/tty` otherwise); the render loop treats the answer as a termination request and takes
   the existing safe-point shutdown; `ConsoleInput::drop` joins the reader with a 250 ms bound and
   detaches a thread stuck inside crossterm on tty EOF. Test:
   `a_pipe_reads_as_hung_up_only_after_its_writer_is_dropped`. Live check on an isolated instance: the
   TUI stayed up for 4 s, and after its pty master was closed the process exited in 0.31 s with no
   leftover (exit code 1 is the write to the gone console; the point is that it left).
3. **Subscription `valid_count` on add — done.** `apply_source_import` records the offered count in
   the same transaction as the rows, for a new group (INSERT) and a re-import (UPDATE). The field is
   part of `ConfigBackupV1` (`serde(default)`), carried through `RestoreSubscription`, and written
   back by `restore_config`. Tests:
   `an_add_records_the_count_it_offered_and_a_restore_keeps_it`,
   `a_subscription_count_survives_export_and_an_old_document_still_loads`.
4. **README scale section — done.** «📈 Масштаб: измерено, а не обещано»: ~70 000-node group,
   ~100 000 nodes in the database, 3–4 s import, 1–2 s group switch, stable isolated test batches,
   and an explicit statement that 100 000+/group and a few hundred thousand total are a projection
   **not measured above**.
5. **Version — done.** The workspace version moved from `0.1.98` (stuck since iteration 98) to
   `0.1.101`, per the manifest's own `0.1.<iteration>` rule; `Cargo.lock` follows.

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-control/src/warp.rs` | modified | `LiveSidecar::wireguard_endpoint`, `wireguard_endpoints`, unit test |
| `crates/neko-control/src/app.rs` | modified | live sidecar keys + endpoint collection for the TUN; `valid_count` in export |
| `crates/neko-control/src/backup.rs` | modified | `BackupSubscription.valid_count`, serde default, round-trip test |
| `crates/neko-control/src/legacy_backup.rs` | modified | a legacy export restores `valid_count: None` |
| `crates/neko-store/src/backup.rs` | modified | `RestoreSubscription.valid_count` |
| `crates/neko-store/src/actor.rs` | modified | `valid_count` written by `apply_source_import` and `restore_config` |
| `crates/neko-store/src/actor/tests.rs` | modified | add/re-import/restore counter test |
| `crates/neko-platform/src/terminal.rs` | modified | `stdin_hung_up` (safe `poll`), pipe test |
| `crates/neko-platform/Cargo.toml` | modified | `rustix` (`event`) under `cfg(unix)`, with the reason |
| `crates/neko-tui/src/console.rs` | modified | `ConsoleInput::hung_up`, bounded `Drop` |
| `crates/neko-tui/src/app.rs` | modified | console hangup is a safe-point termination |
| `Cargo.toml` | modified | workspace version `0.1.98` → `0.1.101` |
| `Cargo.lock` | modified | the new direct `rustix` edge and the `0.1.101` workspace packages |
| `README.md` | modified | measured scale section |
| `CHANGELOG.md` | modified | iteration 101 entry |
| `docs/adr/ADR-0256-the-tun-excludes-the-endpoint-the-sidecar-dials.md` | new | the decision, why not the pool, residual limitation |
| `docs/working/nekotui-rs-iteration-101-working.md` | new | iteration memory and diagnosis |

## Key decisions

- **The live endpoint joins the stored tunnel in `route_exclude_address`** — `ADR-0256`:
  `docs/adr/ADR-0256-the-tun-excludes-the-endpoint-the-sidecar-dials.md`. The stored tunnel is the
  sweep's first attempt, so it stays.
- **The endpoint pool is not excluded wholesale.** Its 13 `/24`s include ordinary Cloudflare ranges;
  excluding them would send unrelated traffic outside the tunnel.
- **Console hangup is polled, not patched into crossterm.** The workspace forbids `unsafe`; `rustix`
  is already in the graph through crossterm, and the check runs in the loop that still wakes.
- **A busy sidecar actor does not fail the apply.** The stored tunnel remains excluded for that one
  apply, and the warning names why.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo check -p neko-control` | passed | after the endpoint collection |
| `cargo test -p neko-platform terminal::` | 2 passed | includes the new pipe/hangup test |
| `cargo test -p neko-store an_add_records`, `source_import_creates` | passed | add, re-import, restore counters |
| `cargo test -p neko-control --lib a_subscription_count_survives`, `only_a_wireguard_attempt` | passed | export field and `via` parser |
| `cargo test --workspace --no-fail-fast` | 2 129 passed, 4 failed | the 4 are the pre-existing `zapret::lan_relay` set below |
| `cargo clippy -p neko-platform -p neko-store -p neko-control -p neko-tui --all-targets` | passed (warnings only) | no new warnings in the touched code |
| `cargo fmt --all` | passed | |
| `python3 scripts/verify-static.py` | 308 passed, 0 failed, 1 warned | |
| `python3 scripts/check_structure.py` | 0 errors, 50 warnings | all pre-existing |
| isolated pty: `target/debug/nekotui --embedded --no-effects --safe` with `NEKOTUI_HOME`, engines from `dist` | left in 0.31 s | alive for 4 s; pty master closed (no `SIGHUP`), exit code 1, no leftover process; the running packaged instance was not touched |

**Pre-existing errors** (existed before the iteration, verified on the base commit by the previous
reports):
- Four `zapret::lan_relay` tests bind `127.0.0.2`, which this machine refuses with `os error 49`
  (`Can't assign requested address`): `a_port_published_by_someone_else_is_recognised_not_rebound`,
  `a_shared_exit_is_reachable_on_the_address_the_endpoint_names`,
  `a_forwarder_carries_a_connection_to_the_loopback_port`, `dropping_a_forwarder_frees_the_port`.
  Recorded for iterations 97–99 with the same four names and the same error.

**Fixed errors and their regression tests** (test failed before the fix):
- The TUN captured the live WARP endpoint — `only_a_wireguard_attempt_answers_a_live_endpoint`
  (`crates/neko-control/src/warp.rs`): on the base commit the parser and the helper do not exist, so
  the test cannot compile; the route behaviour is the one `ADR-0120`'s runtime test already pins.
- The console reader could not be joined on tty EOF — `a_pipe_reads_as_hung_up_only_after_its_writer_is_dropped`
  (`crates/neko-platform/src/terminal.rs`): the primitive did not exist on the base commit.
- `valid_count` was missing on add and in the backup —
  `an_add_records_the_count_it_offered_and_a_restore_keeps_it`,
  `a_subscription_count_survives_export_and_an_old_document_still_loads`: both fail against the base
  code (no field, no counter on add).

## Commands

```bash
# build
cargo build --workspace

# tests
cargo test --workspace --no-fail-fast

# checks
cargo fmt --all -- --check
cargo clippy -p neko-platform -p neko-store -p neko-control -p neko-tui --all-targets
python3 scripts/verify-static.py
python3 scripts/check_structure.py
```

**Manual verification:**
1. Install/replace the packaged build, start `nekotui`, connect a WireGuard WARP node as **Primary**.
2. Turn the TUN on with <kbd>t</kbd>. The sidecar must not restart, `curl https://api.ipify.org`
   must answer a WARP exit address (e.g. `104.28.x.x`), and the SOCKS ports 2080/2085 must keep
   working; no minute of silence on the traffic graph.
3. Inspect the new TUN config: `route_exclude_address` must contain both the stored tunnel
   (`162.159.192.3/32` here) and the live endpoint from the sidecar's `via`.
4. Close the terminal window while the TUI is embedded; the process must exit, `ps` must show no
   `nekotui` and no core pinned. (Already checked on an isolated pty: exit in 0.31 s, no leftover.)
5. Add a multi-node subscription (`p` → URL/file). The group row must show the surviving count
   immediately, without pressing <kbd>U</kbd>; export the config and restore it on a scratch
   installation — the number must be the same.

## Not done and limitations

| Item | Reason | Evidence |
|---|---|---|
| Live toggle on this machine with the fixed binary | The packaged instance is the running old build and must not be disturbed; the check is manual after packaging | `ADR-0256` §Verification |
| A sidecar restarted later in the same apply (chain epoch) can draw an endpoint absent from that apply's list | With the TUN up that attempt fails its probe and the sweep falls through to an excluded address — a slow start, not a dead tunnel; the next apply re-excludes the winner | `ADR-0256` §Residual limitation |
| Pinning a winning endpoint in the node's stored spec | A product decision about user data, not a route fix | same |

## Notes for the next iteration

- If the residual chain-epoch case is worth closing, the clean shape is to persist the admitted
  endpoint beside the sidecar record and prefer it on restart — not to widen the route exclusion.
- The console fix makes a hung-up tty an ordinary safe-point exit; if daemon mode ever needs to
  survive a console it does not own, the signal path (not the poll) is the place to decide that.
