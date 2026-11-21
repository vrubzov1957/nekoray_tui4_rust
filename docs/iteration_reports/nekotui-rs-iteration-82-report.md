# Iteration 82 report: a WARP row shows the live session's colo and endpoint

**Project:** nekoray_tui4_rust · **Date:** 2026-11-21 · **Version:** 0.1.82 · **Working document:**
`docs/working/nekotui-rs-iteration-82-working.md`

## Status

**SUCCESS**

The WARP table now distinguishes what a row **last observed** from what the admitted session **is
doing**: the live colo is shown while a session exists, a WireGuard session that dialled another
endpoint than the saved one shows that endpoint with `~`, and the details panel names both values.
The observed live code is also written to `servers.colo` when it changes, so disconnecting no longer
falls back to an older code. There is no schema change and no extra probe.

## What was done

1. **The live facts are a separate domain value.** — **done**. `ServerLive { server_id, via, colo }`,
   `CatalogSnapshot.live` (`serde(default)`) and `Event::ServerLive { entries }` carry the session set.
   Evidence: `crates/neko-domain/src/dto.rs`, `crates/neko-domain/src/event.rs`, ADR-0219.
2. **The catalogue owns a revision-free overlay.** — **done**. `Cmd::Live`/`CatalogHandle::set_live`
   replace the map, compare it, and answer whether it changed; the map is group-independent and
   survives an `Install`. Evidence: `crates/neko-control/src/catalog.rs`, test
   `the_live_overlay_changes_without_touching_the_row_revision`.
3. **Admission captures the endpoint and colo for free.** — **done**. `Live` stores `via` and `colo`;
   `up_inner` copies the winning attempt label and the admission trace's `colo`; `live_ports` returns
   a named `LiveSidecar` with both. Evidence: `crates/neko-control/src/warp.rs`.
4. **The supervisor publishes what it already reads.** — **done**. After the existing 20 s probes,
   `probe_live_sidecars` republishes the current plan's running subset; `set_live` suppresses an
   unchanged event. Evidence: `crates/neko-control/src/app.rs`.
5. **The observed code is saved, but only when it changed.** — **done**. `store_warp_colo` is the one
   writer for testers and the live path; `live_colos` remembers what this process already wrote, so a
   healthy session costs zero writes and a disconnect no longer reverts to an older code. Evidence:
   `crates/neko-control/src/app.rs`, test `the_live_colo_write_gate_only_fires_on_a_new_code`.
6. **The overlay follows the plan and clears with it.** — **done**. `retain_warp_sidecars(keep)`
   republishes exactly the surviving keys, including the empty `retain(&[])` teardown, so a stopped
   process leaves no claim. Evidence: `crates/neko-control/src/app.rs`.
7. **The TUI shows live without blending it.** — **done**. `UiState.live` is filled from the bootstrap
   and `Event::ServerLive`; the `colo` cell prefers a bold live code and falls back to the last
   observed one; the address cell shows a differing live WireGuard endpoint with `~`; details add
   `Colo`, `Live via` and `Live colo`. Evidence: `crates/neko-tui/src/{state,table,server_details,app}.rs`,
   tests `a_live_colo_outranks_the_measured_one_and_an_empty_trace_does_not_erase_it`,
   `a_live_wireguard_endpoint_replaces_the_saved_address_with_a_marker`,
   `a_warp_node_shows_its_tunnel_but_not_its_keys`.
8. **The batch tester is untouched.** — **done**. No tester path writes the overlay, no same-device
   row is serialized, and no parallelism constant changed. The overlay is published only at the plan
   boundary and by supervision.

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-domain/src/dto.rs` | modified | `ServerLive`, `CatalogSnapshot.live`, `wireguard_endpoint()` |
| `crates/neko-domain/src/event.rs` | modified | `Event::ServerLive { entries }` |
| `crates/neko-control/src/catalog.rs` | modified | group-independent live map, `Cmd::Live`, `set_live`, snapshot field, tests |
| `crates/neko-control/src/warp.rs` | modified | `Live { via, colo }`, `LiveSidecar`, admission capture |
| `crates/neko-control/src/app.rs` | modified | supervisor and plan-boundary publishing, `sync_live_sidecars`, gated `store_warp_colo` |
| `crates/neko-tui/src/state.rs` | modified | `UiState.live`, bootstrap population |
| `crates/neko-tui/src/table.rs` | modified | live colo preference, differing live endpoint with `~`, tests |
| `crates/neko-tui/src/server_details.rs` | modified | measured and live rows, tests |
| `crates/neko-tui/src/app.rs` | modified | `ServerLive` event arm, live overlay on catalogue refresh, details wiring |
| `docs/adr/ADR-0219-a-warp-row-shows-the-live-sessions-colo.md` | new | the design and its rejected alternatives |
| `docs/adr/ADR-0218-a-warp-row-says-which-colo-it-exits.md` | modified | status amended: its colo is the last observed code |
| `docs/working/nekotui-rs-iteration-82-working.md` | new | intake, recon, design, result |
| `CHANGELOG.md` | modified | iteration 82 entry |
| `README.md` | modified | the Russian `colo` section explains measured vs live |
| `Cargo.toml` | modified | version 0.1.82 |

## Key decisions

- **Two facts, two lifetimes** — ADR-0219: `servers.colo` is the last observed code; the live overlay
  is memory-only and disappears with the session.
- **Persist only on change, through one writer** — ADR-0219: `store_warp_colo` serves testers and the
  live path, and the in-memory last-written map keeps the 20 s pass off the database.
- **No `ServerPatch` for the live overlay** — ADR-0219: a revision-guarded write path shared with
  measurements would either drop a live fact or fight a real row write.
- **Reuse the probes already paid for** — ADR-0219: admission has the trace report, supervision has a
  20 s trace; the change adds no network request.
- **A whole replacement event, compared before emission** — ADR-0219: readers cannot reconstruct
  "which session stopped" from deltas they never saw, and an unchanged 20 s probe must not repaint.
- **Bold means live in the `colo` cell** — ADR-0219: the column is four cells wide, so the marker is
  style rather than a second glyph; the details panel spells both values out.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo fmt --all -- --check` | passed | no formatting drift |
| `cargo check --workspace --all-targets` | passed | workspace compiles with default features |
| `cargo check -p neko-control -p neko-tui --no-default-features` | passed | the warp-off build compiles |
| `cargo test -p neko-domain -p neko-control -p neko-tui` | passed | all unit and integration suites, 0 failures |
| `cargo test -p neko-domain -p neko-control -p neko-tui --no-default-features --features warp` | passed | same suites with the feature-gated build |
| `python3 scripts/verify-static.py` | passed | 280 passed, 0 failed, 1 pre-existing warning (build caches present) |
| Live 0.1.82 run against the production instance | not run | The running application, its database and its processes are read-only for this iteration; the before-state is the 0.1.81 observation in the laboratory report |

**Pre-existing errors** (existed before the iteration, verified on the base commit):
- `zapret::lan_relay` tests that bind `127.0.0.2` fail on this machine with
  `Can't assign requested address` (os error 49). They were not part of this iteration's suites and
  were not modified.
- `layer_slice::preview_skips_a_member_whose_pinned_port_is_taken` failed once on port contention in
  the full parallel run and succeeded on its own rerun; it binds a fixture port and is sensitive to
  another process holding it, not to this change.

**Fixed errors and their regression tests** (test failed before the fix):
- A row showed the measured colo while the live sidecar dialled another endpoint — pinned by
  `a_live_colo_outranks_the_measured_one_and_an_empty_trace_does_not_erase_it` and
  `a_live_wireguard_endpoint_replaces_the_saved_address_with_a_marker`.
- A live overlay could not be inspected through the catalogue at all — pinned by
  `the_live_overlay_changes_without_touching_the_row_revision`.
- Disconnecting reverted the row to an older code instead of keeping the last observed one — fixed
  by the gated live write, pinned by `the_live_colo_write_gate_only_fires_on_a_new_code`.

## Commands

```bash
# build
cargo check --workspace --all-targets
cargo check -p neko-control -p neko-tui --no-default-features

# tests
cargo test -p neko-domain -p neko-control -p neko-tui
cargo test -p neko-domain -p neko-control -p neko-tui --no-default-features --features warp
python3 scripts/verify-static.py
```

**Manual verification:**
1. Open the WARP group in a build of 0.1.82 and connect a WireGuard row whose saved endpoint answers
   on a different colo.
2. When the session is up, the `colo` cell is bold and shows the live code; if the start loop fell
   back to another address, the address cell shows `host:port~`.
3. Press `i` on that row: `Colo` shows the last observed code, `Live via` and `Live colo` show the
   session.
4. Disconnect (or switch to another node): the live rows disappear, and the `colo` cell keeps the
   **last observed** code, plain — it must not revert to the older value.
5. Reconnect: the new admission updates both the bold live code and (only if changed) the stored one;
   there must be no stale code from the previous session.

## Not done and limitations

none

## Notes for the next iteration

- A read-only check of the running session confirmed the state model rather than a block: the
  `162.159.192.10:2408` sidecar's own trace said `colo=ARN`, and `www.youtube.com`,
  `youtubei.googleapis.com` and `www.google.com` all answered through it. The earlier "YouTube
  blocked" observation came from dialling a different, inactive port, not from DME.
- Consider serializing rows that share a device key in the WARP batch tester, as the laboratory
  recommends. The current 32-way latency wave starts two sidecars for the same `037f` device, and one
  can take the device's handshake from the other.
- If the live endpoint should influence routing, the next step is to use the measured
  `(endpoint, colo, time)` pair when choosing `preferred`, rather than only displaying the fallback.
- The `~` marker is deliberately one glyph; if users find it too quiet, a details-panel-only hint is
  already present and the table could switch to a bracketed value without a new data path.
