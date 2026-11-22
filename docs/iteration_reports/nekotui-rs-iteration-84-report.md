# Iteration 84 report: the WARP service suite is compiled out, and every WARP registration keeps its live colo

**Project:** NekoTUI Rust · **Date:** 2026-11-22 · **Working document:** `docs/working/nekotui-rs-iteration-84-working.md`

## Status

**SUCCESS**

The WARP group no longer displays or measures the per-service `svc` suite, and a WARP registration
pinned to one endpoint now gets a bold live `colo` that the 20 s supervisor refreshes and persists.
The liveness question for a plain `wireguard://` link is unchanged.

## What was done

1. **The `svc` column and the service suite are compiled out by default — done.** The switch is
   `neko_domain::WARP_SERVICE_SUITE_ENABLED: bool = false`. `server_table` derives `in_warp` (the
   `colo` column) separately from `show_svc = in_warp && WARP_SERVICE_SUITE_ENABLED`, so the WARP
   group keeps `colo` and loses the badge. `responsive_widths(width, show_colo, show_svc)` inserts
   `colo` at index 7 when the suite is compiled out and keeps the old `svc`/`colo` order when it is
   enabled. `probe_speed_server` always runs `record_warp_colo` and calls `record_service_suite`
   only inside `if WARP_SERVICE_SUITE_ENABLED`. Evidence:
   `crates/neko-domain/src/warp.rs`, `crates/neko-tui/src/table.rs`,
   `crates/neko-control/src/app.rs`, test
   `the_service_and_colo_columns_exist_only_when_the_group_asks_for_them`.
2. **A one-port WARP registration is still observed for its colo — done.** The real database showed
   the difference: `162.159.192.10` stores four endpoint ports, while `188.114.97.196` stores
   `[854]` with a non-empty Cloudflare device id and access token. `requires_warp_probe` is
   unchanged (port 854 measured `warp=off` in `ADR-0108`, so asking it `warp=on` would restart a
   working tunnel). A new `WarpSecrets::is_warp_registration` recognises the stored account identity,
   and `Live`/`LiveSidecar` carry `observe_colo = requires_warp_probe || is_warp_registration`. For
   a one-port registration the `cdn-cgi/trace` runs beside the generic liveness probe
   (`tokio::join!`) and only its `colo` is used. Evidence:
   `crates/neko-runtime/src/warp/profile.rs`, `crates/neko-control/src/warp.rs`, tests
   `a_one_port_registration_is_still_observed_for_its_colo` and
   `a_pinned_plain_wireguard_profile_does_not_require_a_warp_trace`.
3. **The supervisor records the code its trace observed — done.** `probe_live_sidecars` previously
   dropped `report.colo` and then republished the admission value. A new batch command `SetColos`
   writes the observed codes to the live records before `sync_live_sidecars` reads them, so the next
   republish carries the fresh code. For a WARP-probed sidecar only a tunnelled trace counts; for
   the auxiliary one-port branch the trace's `colo` is used whenever the body carried one. Evidence:
   `Command::SetColos` and `WarpEngineHandle::set_colos` in `crates/neko-control/src/warp.rs`,
   `probe_live_sidecars` in `crates/neko-control/src/app.rs`, test
   `only_a_tunnelled_trace_names_the_tunnels_colo`.
4. **A live code replaces a tester's code in the database — done and tested.** `persist_live_colo`
   gates on the in-process `live_colos` map; a successful `store_warp_colo` inserts the code, so a
   failed write is retried and an unchanged 20 s pass costs nothing. The new store test
   `a_live_colo_replaces_the_code_a_tester_measured` writes `ARN`, then a live `DME`, and asserts
   that the summary reads `DME` and the revision increased. Evidence:
   `crates/neko-store/src/actor.rs`.
5. **Documentation, invariants and user-facing notes — done.** `ADR-0223` (compile-time service
   suite), `ADR-0224` (liveness unchanged, separate colo observation, supervisor keeps the code);
   `ADR-0215`, `ADR-0219` and `ADR-0154` amended. `verify-static.py` pins the constant, both gates,
   `is_warp_registration`, `observe_colo` and `SetColos` (`282` checks). README and CHANGELOG
   updated.

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-domain/src/warp.rs` | modified | Adds `WARP_SERVICE_SUITE_ENABLED: bool = false` with the reason and the future-mode contract. |
| `crates/neko-tui/src/table.rs` | modified | Separates `in_warp` from `show_svc`; `svc` header/cell/width only under the constant; `responsive_widths` takes both flags; tests cover both shapes. |
| `crates/neko-control/src/app.rs` | modified | Gates `record_service_suite` on the constant; keeps `record_warp_colo`; `probe_live_sidecars` runs the auxiliary trace and sends `SetColos` before `sync_live_sidecars`; adds `observed_colo` and its test. |
| `crates/neko-control/src/warp.rs` | modified | `Live`/`LiveSidecar` gain `observe_colo`; admission runs the auxiliary trace for a one-port registration; `Command::SetColos` and `WarpEngineHandle::set_colos` record the observed code. |
| `crates/neko-runtime/src/warp/profile.rs` | modified | Adds `is_warp_registration`; `requires_warp_probe` stays the link's own question; tests cover a plain link, an imported `.conf`, a one-port registration and MASQUE. |
| `crates/neko-store/src/actor.rs` | modified | Adds `a_live_colo_replaces_the_code_a_tester_measured`, proving the live code overwrites a persisted tester code and bumps the revision. |
| `scripts/verify-static.py` | modified | Adds the ADR-0223 compile-out invariant and the ADR-0224 colo-observation invariant; updates the ADR-0215 column check. |
| `docs/adr/ADR-0223-the-warp-service-suite-is-compiled-out.md` | new | The compile-time decision, what stays, consequences and alternatives. |
| `docs/adr/ADR-0224-a-one-port-warp-registration-still-shows-its-live-colo.md` | new | Why liveness stays generic and the colo is observed separately; the `SetColos` path. |
| `docs/adr/ADR-0215-a-warp-row-shows-what-its-tunnel-carries.md` | modified | Status amended by ADR-0223. |
| `docs/adr/ADR-0219-a-warp-row-shows-the-live-sessions-colo.md` | modified | Status amended by ADR-0224. |
| `docs/adr/ADR-0154-a-wgx-sidecar-is-asked-the-question-its-own-link-can-answer.md` | modified | Status and "Accepted limit" amended: the one-port case is answered without changing the liveness discriminator. |
| `README.md` | modified | Replaces the `svc` description with the compile-out note; states that live colo works for a one-port registration. |
| `CHANGELOG.md` | modified | Iteration 84 entry: compiled-out suite, one-port colo, supervisor refresh. |
| `docs/working/nekotui-rs-iteration-84-working.md` | new | Iteration memory: tasks, hypotheses, decisions, verification log. |
| `docs/iteration_reports/nekotui-rs-iteration-84-report.md` | new | This report. |

## Key decisions

- The switch is a `pub const bool` in `neko-domain`, default `false`, not a Cargo feature or a runtime
  key — ADR-0223: `docs/adr/ADR-0223-the-warp-service-suite-is-compiled-out.md`.
- Only the display and the network request are gated; the schema, `ServerSummary::test_degree`,
  `patch_test_degree` and the classifier remain, so a future `true` needs no migration.
- The liveness discriminator is **not** changed for a one-port registration. `ADR-0108` measured port
  854 at `0 of 1` for `warp=on`; asking it would condemn a working tunnel. Instead a new
  `is_warp_registration` selects a separate colo observation — ADR-0224:
  `docs/adr/ADR-0224-a-one-port-warp-registration-still-shows-its-live-colo.md`.
- The supervisor writes the observed code to the actor before republishing; republishing from the
  probe reports alone would let the next pass revert the row to the admission value.
- Persistence keeps the existing one-writer gate (`store_warp_colo` → `persist_live_colo`), so a
  healthy session costs zero database writes and a changed code is written once.

**Deviation from the project guideline:** none.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo fmt --all --check` | passed | Formatting clean. |
| `cargo check --workspace --all-targets` | passed | No errors. |
| `cargo test -p neko-tui --lib` | passed | 403 tests, 0 failures. |
| `cargo test -p neko-control --lib` | passed | 193 tests, 0 failures, 1 ignored. |
| `cargo test -p neko-domain -p neko-store --lib` | passed | 58 tests, 0 failures. |
| `cargo test -p neko-runtime --lib warp::profile` | passed | 20 tests, 0 failures. |
| `cargo test -p neko-store --lib a_live_colo_replaces_the_code_a_tester_measured` | passed | Persisted `ARN` is replaced by live `DME`; the revision increases. |
| `cargo test -p neko-control --lib only_a_tunnelled_trace_names_the_tunnels_colo` | passed | `warp=off` and `unreachable` never name the tunnel. |
| `cargo test -p neko-runtime --lib` | failed | 504 passed; 4 pre-existing `zapret::lan_relay` tests fail with `AddrNotAvailable` (they bind a routable LAN address this machine does not have). |
| `python3 scripts/verify-static.py` | passed | 282 checks, 0 failed, 1 known build-cache warning. |

**Pre-existing errors** (existed before the iteration, verified on the base commit):
- `zapret::lan_relay::tests::a_forwarder_carries_a_connection_to_the_loopback_port`
- `zapret::lan_relay::tests::dropping_a_forwarder_frees_the_port`
- `zapret::lan_relay::publisher_tests::a_port_published_by_someone_else_is_recognised_not_rebound`
- `zapret::lan_relay::publisher_tests::a_shared_exit_is_reachable_on_the_address_the_endpoint_names`

**Fixed errors and their regression tests** (test failed before the fix):
- A supervisor trace discarded its `colo` and the row kept the admission code — test
  `only_a_tunnelled_trace_names_the_tunnels_colo`, `crates/neko-control/src/app.rs`.
- A live code that differed from a persisted tester code was not proven to reach the row — test
  `a_live_colo_replaces_the_code_a_tester_measured`, `crates/neko-store/src/actor.rs`.

## Commands

```bash
# build and format
cargo fmt --all --check
cargo check --workspace --all-targets

# tests
cargo test -p neko-tui --lib
cargo test -p neko-control --lib
cargo test -p neko-domain -p neko-store --lib
cargo test -p neko-runtime --lib warp::profile
cargo test -p neko-store --lib a_live_colo_replaces_the_code_a_tester_measured

# static invariants
python3 scripts/verify-static.py

# report check
python3 ~/.config/opencode/skills/iterative-development/scripts/check_report.py \
  docs/iteration_reports/nekotui-rs-iteration-84-report.md
```

**Manual verification:**
1. Start the application (`dist/darwin-arm64/nekotui` or the development build) and open the WARP
   group.
2. Confirm the table has **no `svc` column** and does have **`colo`**.
3. Connect the node whose saved endpoint is `188.114.97.196:854` (the one-port registration). Its
   `colo` cell should turn **bold** within the first supervision pass, and the live code should stay
   bold while the session runs.
4. Connect a multi-port node such as `162.159.192.10`. Its `colo` should also be bold, and after a
   session that exits through a different edge the code should change on the next 20 s pass.
5. Disconnect and reopen the database or the details panel: the last observed code should still be
   the row's `Colo`, not the value a speed test measured earlier.
6. Run a WARP speed test (`s`) and confirm that no service-suite requests are made (the `svc` column
   is absent and the test finishes without the nine extra handshakes).

## Not done and limitations

none

## Notes for the next iteration

- The auxiliary trace for a one-port registration adds one `cdn-cgi/trace` per 20 s pass. It runs
  concurrently with the liveness probe, so it does not add timeouts, but it is a second request
  through the same sidecar. If the WARP endpoint owner ever measures a cost, the trace could be
  sampled less often than liveness.
- `ADR-0108`'s port-854 measurement is still the reason liveness stays generic. If Cloudflare later
  answers `warp=on` on that port, the separate observation can be folded back into a single probe in
  a later iteration; the actor command would remain useful for multi-port refreshes.
- The persisted `svc` degrees from earlier builds remain on disk and are still read into
  `ServerSummary`; they are simply not displayed. A future build with
  `WARP_SERVICE_SUITE_ENABLED = true` will show them again without migration.
