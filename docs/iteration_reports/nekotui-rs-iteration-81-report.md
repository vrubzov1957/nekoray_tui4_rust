# Iteration 81 report: a WARP device and endpoint are stored apart, and a row says its colo

**Project:** nekoray_tui4_rust · **Date:** 2026-11-21 · **Version:** 0.1.81 · **Working document:**
`docs/working/nekotui-rs-iteration-81-working.md`

## Status

**SUCCESS**

Both asks landed, on the evidence of
`/Users/user/Dev/zapret-yt-lab-202611/docs/warp-device-endpoint-colo-research-2026-11-21.md`.

The `a` panel is now two sections. The top obtains a Cloudflare **device** (transport and `Get Via`)
or selects a stored one; the bottom lists the **endpoints** measured for that device with `#`, a `*`
on the chosen row, `endpoint`, `colo` and `ping`. The selector is the main table's inverted
full-width row, not a `>` marker. The WARP panel only generates: importing a `.conf` stays the
ordinary importer's path into an ordinary group. A stored device keeps Transport and Get Via on
screen read-only (its own transport and `—`), and the action row says `Selected` in green; the
Cloudflare terms line stays. Navigation is one ring with no `Tab` split: `↑`/`↓` walk the device
rows, `[n] Scan`, `[s] Select node`, `[y] Create WARP-node`, and back. `Scan` is its half's first
row, `Select node` sits above the table, and `Create` carries the chosen pair as its note under the
half with a blank line before the hints; `Create` is grey until a device and a measured endpoint both
exist, then blue. The measured rows are **not** on the ring: `Select node` opens a mode where
`↑`/`↓` move the highlight, `Enter` stars the row and leaves, `Esc` leaves without choosing, and
every other key is refused — walking over a row no longer chooses it. While the mode is on, that row
is its own instructions. The `Scan` row counts dots while a batch runs and the loop repaints every
400 ms for it; the hint under it is muted. `[`/`]` walk the device selector beside `←`/`→`. The
footer keeps only `r` and `Esc`. The table headings are drawn even when it is empty, in an 88 %-wide
panel. `n` scans a small batch, `r` erases the list and starts a fresh shuffle, `y` creates the node
from the selected pair. Unwanted colos are red and sorted below every desirable row; the best
desirable row is selected by default. A duplicate device × endpoint is a notice over the panel, and
`y` with a missing half is a notice that says which half is missing. While a device is being
obtained or endpoints are scanned the working section is grey, the first `Esc` cancels and the second
closes.

The WARP group's server table has a `colo` column between `svc` and `test result`. Both `s` and `l`
measure it through the row's own sidecar, unwanted codes are red, and the table does not sort by it.

## What was done

### The two catalogues (`ADR-0217`)

- **Schema 29.** `warp_devices` stores the label, transport, Cloudflare `device_id` (unique), the
  serialized account and decoy, and timestamps. `warp_endpoints` stores `device_id` × `address` ×
  `port` (unique) with `colo`, `latency_ms`, `measured_at_ms` and the scan seed. `servers` gains a
  nullable `colo` column. Neither catalogue is referenced by `servers`: a node remains a
  self-contained snapshot (`ADR-0117`), and deleting a device leaves every node alone.
- **Secrets stay in the store.** `WarpDeviceSummary` and `WarpEndpointSummary` are the only shapes
  that cross the control/API/TUI boundary. `WarpDeviceRecord` carries `account_json`/`decoy_json` but
  lives inside the control crate, and its `Debug` prints `<redacted>` for both — the `DbMsg` derives
  `Debug`, so the redaction has to be on the type.
- **CRUD and identity.** A device is upserted by Cloudflare's `device_id`; an imported `.conf` with
  no id uses `import:<sha256(private key)[..16]>`, the same identity the node import uses. An
  endpoint row is updated on `(device_id, address, port)`, so a rescan re-measures rather than
  duplicating.
- **Accept** writes one node through the existing `write_node` path: `WarpSecrets` from the device,
  the measured address and a pinned one-port `endpoint_ports`, the measured pair as the node's
  tunnel, name `WARP <device short> (<protocol>)` — the account's code and transport, with the colo
  and the address living in their columns rather than in the name. The measured colo is written onto
  the new row in the same transition. The group revision bumps and the cursor lands on the row; the
  panel closes.
- **Duplicate** compares the device identity (Cloudflare id or key digest) and the raw `address:port`
  against every row of the labelled group. A match is `ErrorCode::WarpEndpointDuplicate`, rendered as
  a `WarpNotice` over the panel; the panel comes back ready for another choice, and nothing is
  written.

### The scan (`ADR-0217`)

- **`neko-runtime::warp::scan`** owns the `(prefix, octet)` space (13 `/24`s × 254 = 3 302), a seeded
  Fisher–Yates shuffle of the whole space, and a cursor. `DEFAULT_BATCH = 20`, `MAX_BATCH = 40`.
  "Next" advances the cursor over one order, so a second round cannot repeat the first.
- **One real tunnel and one trace per candidate.** `AppService::warp_scan_endpoints` starts the
  product's own sidecar through `up_spec` with `endpoint_ports = vec![port]` (the documented
  "dial exactly this" pin), calls `probe` once, then stops the sidecar. A row is stored only when
  the trace says `warp=on|plus` and produced a latency. The service suite is not part of a scan.
- **Politeness.** Sequential starts (the sidecar actor processes one `UpSpec` at a time), a 150 ms
  pause, one global cancel flag checked between candidates, and every `scan:` key stopped on the way
  out. `warp_scan_cancel` is the API's stop; `Esc` is the interface's.
- **Preferred endpoint.** `up_inner` now passes the node's `tunnel.host:port` as `preferred`, so the
  endpoint the user measured is tried first instead of being replaced by a random pool draw.
- **Unwanted colos.** `warp_unwanted_colos` sits beside `warp_masque_sni` in `config-v1.json`,
  uppercased into `StatusSnapshot`, compared case-insensitively. The acquire panel sorts them below
  every desirable row (even with a lower ping) and paints the code red; the list is never displayed.
  `nekotui-defaults.toml` now seeds `["DME"]` under `[warp]` and moves to `format = 2`; a config whose
  marker is below `2` is upgraded **once**, filling only empty values, and a list the user then empties
  stays empty.

### The panel

- **State.** `ModalState::WarpAdd` carries the two sections, the device list and its cursor, the
  endpoint list and its cursor, the last refusal, `WarpBusy`, the scan seed and the round. Opening it
  draws a fresh seed; the device and endpoint catalogues are read once per open (and once per device
  switch), and with at least one device the topmost is selected.
- **Keys.** There is **one** navigation ring, no `Tab` split: `↑`/`↓` walk the device rows, then
  `Scan`, `Select node`, `Create`, and back to the device rows; the measured rows are entered only
  through `Select node`. `←`/`→` and `[`/`]` walk devices and then `New`, or change the two
  generated-device settings; `Enter` activates the row it is on, so `Ctrl+Enter` from anywhere and
  `Enter` on `Create device` both obtain a **new** device, while `Enter` on `Scan` measures, `Enter`
  on `Select node` opens the list and `Enter` on `Create WARP-node` is `y`. `n`/`r`, `s` and `y`
  still work from any row. The bottom half adds `bottom_row` for the three buttons (and, in the
  selection mode, the highlighted row), `picking` for the mode, while `endpoint_index` remains the
  star; walking the list does not move it and only `Enter` does. A selected device's Transport and
  Via rows are read-only, its action row says `Selected` in green, and `Create WARP-node` is grey
  until both halves exist.
- **Busy and `Esc`.** `WarpBusy::{CreatingDevice, Scanning, Accepting, Cancelling}` paints the
  affected section muted and refuses a second start. The first `Esc` cancels: a scan sets the flag
  and enters `Cancelling` until it answers (so a second `Esc` cannot close over sidecars still being
  stopped), a create or accept aborts its spawned task (so a registration that arrives afterwards
  stores no device). The second `Esc`, with nothing in flight, closes. The footer changes with the
  state.
- **Notices.** `ModalState::WarpNotice { title, message, previous }` is both the duplicate refusal and
  the missing-half refusal; closing it restores the whole panel, cursor and rows included.

### The colo column (`ADR-0218`)

- **The parser is a value.** `parse_trace_body` returns a `Trace` with `verdict`, `latency_ms`,
  `colo`, `loc`, `ip`; `probe` fills `WarpProbeReport`. When the body has no `warp_latency`, the
  request's own elapsed milliseconds rank the endpoint.
- **Both tests write it.** `record_warp_colo` runs after the speed sample/service suite in `s` and
  after the latency verdict in `l`, through the sidecar each test already started. It is best effort:
  a trace without a colo writes nothing, leaving the last observation alone.
- **The create writes it too.** `accept_endpoint` patches the measured colo onto the new row through
  the same store call the tester uses, so a node made from a scan is not born with a dash.
- **The row and the table.** `ServerSummary.colo` (an `Option<Arc<str>>`) rides the summary query at
  index 24, shifting the spec and the trailing columns; `ServerPatch.colo` is tri-state. The table
  inserts a four-cell column after `svc` and before `test result` and never reorders by it; an
  unwanted code is red, a wanted one inherits the row's colour.
- **Status carries the policy.** `StatusSnapshot.warp_unwanted_colos` is `#[serde(default)]`, so an
  older daemon's payload reads as "no policy" rather than failing to parse.

## Changed and new files

| File | Change |
|---|---|
| `crates/neko-runtime/src/warp/scan.rs` | **new** — the space, the seeded shuffle, the cursor, the batch bounds, four tests |
| `crates/neko-runtime/src/warp/probe.rs` | `Trace`, `parse_trace_body`, colo/loc/ip, latency fallback, a parser test |
| `crates/neko-runtime/src/warp/mod.rs` | module and re-exports |
| `crates/neko-domain/src/warp.rs` | `WarpDeviceSummary`, `WarpEndpointSummary`, `WarpProbeReport` fields |
| `crates/neko-domain/src/server.rs` | `ServerSummary.colo`, `apply_patch` |
| `crates/neko-domain/src/event.rs` | `ServerPatch.colo` |
| `crates/neko-domain/src/dto.rs` | `StatusSnapshot.warp_unwanted_colos` |
| `crates/neko-domain/src/error.rs` | `ErrorCode::WarpEndpointDuplicate` |
| `crates/neko-store/migrations/0029_warp_devices_endpoints.sql` | **new** — two tables and `servers.colo` |
| `crates/neko-store/src/migrations.rs` | registration, `CURRENT_SCHEMA_VERSION = 29`, two rewind tests extended |
| `crates/neko-store/src/warp.rs` | device/endpoint CRUD, redacted `Debug` |
| `crates/neko-store/src/actor.rs` | `SUMMARY_COLUMNS`, `patch_colo`, eight `DbMsg`s and their handle methods, a round-trip test |
| `crates/neko-store/src/{catalog,layer}.rs` | summary field; additivity allow-lists extended |
| `crates/neko-platform/src/{config,first_run}.rs` | `warp_unwanted_colos`, the `format = 2` seed upgrade, round-trip and one-shot tests |
| `crates/neko-control/src/warp.rs` | `create_device`, `import_device`, `endpoints`, `accept_endpoint`, `refuse_duplicate`, `account_identity`, `up_inner(preferred)` |
| `crates/neko-control/src/app.rs` | `warp_scan_endpoints`, `warp_scan_cancel`, `record_warp_colo`, `warp_scan_cancel` flag, scanner helpers |
| `crates/neko-control/tests/warp_slice.rs` | a device × endpoint creates one node, the duplicate is refused, another endpoint is another node |
| `crates/neko-api/src/{wire,server,client}.rs` | five routes, request/response types, client methods, `clear` on scan |
| `crates/neko-tui/src/state.rs` | `WarpBusy`, the extended `WarpAdd`, `WarpNotice`, `colo_is_unwanted`, `sorted_warp_endpoints`, two tests |
| `crates/neko-tui/src/app.rs` | intents, messages, hydration, the two-section key handling, notices, four transition tests |
| `crates/neko-tui/src/modal/mod.rs` | the two-section render, the notice render, updated render tests |
| `crates/neko-tui/src/table.rs` | `colo` column, `colo_cell`, two tests, fixtures |
| `scripts/verify-static.py` | the route-count and ADR-0109 markers repointed; three checks for `ADR-0217`/`ADR-0218` |
| `docs/adr/ADR-0217-*.md`, `ADR-0218-*.md` | decisions |
| `docs/working/nekotui-rs-iteration-81-working.md` | this iteration's memory |
| `CHANGELOG.md`, `README.md`, `Cargo.toml` | entry, panel and `colo` description, version 0.1.81 |

## Key decisions

1. **A node stays a snapshot.** The catalogues are acquisition templates, not runtime dependencies;
   no foreign key, no healing pass, no secret outside the row and the catalogue.
2. **The endpoint is the measured unit.** `warp_endpoints` is keyed by Cloudflare's device id ×
   address × port, because that is the pair the laboratory measured and the pair the duplicate check
   uses.
3. **A scan is cheap by construction.** One real tunnel and one `cdn-cgi/trace` per candidate, no
   service suite; a candidate without an answer or without a tunnel is not stored.
4. **A bounded shuffle, not a sweep.** The global seeded order and a 20-candidate round (capped at
   40) are the politeness rule; the cursor is what makes "next" non-repeating.
5. **A preference, not a refusal.** An unwanted colo is still a working endpoint. It is red and
   sorted lower in the panel; the table only colours it.
6. **The chosen endpoint is dialled first.** `preferred` stops the connect from re-rolling the
   address the panel measured.
7. **Identity is not always a column.** Cloudflare's id when present, the key digest for an imported
   `.conf`, because two imported files both have an empty `device_id`.
8. **`Esc` means "cancel" before it means "close".** The work is abortable and the footer says which
   press does what.
9. **The table keeps the user's order.** The colo is measured evidence, not a sort key; the panel is
   where selection by colo happens.

## Verification

- **Scanner:** four tests — the space visits every prefix and octet exactly once; one seed is one
  order and another seed another; the batch clamps and the cursor advances by what was returned; the
  registered port is preferred and the port pool is not swept.
- **Parser:** the three real bodies still parse to three verdicts, and a new test pins `colo`, `loc`,
  `ip`, the body's latency winning over ours, our fallback when the body has none, and an empty value
  as no value while the body still counts as a tunnel.
- **Store:** a round-trip test creates a device, reads the secret back (and checks `Debug` is
  redacted), records two endpoints, asserts best-ping-first, re-records one and asserts the tuple
  updates rather than duplicates, clears the list, deletes the device. The two additivity tests and
  the v26 data-step test rewind through `0029`'s tables and column.
- **Control:** `warp_slice` imports a device and asserts no node exists, records a measurement,
  accepts it and asserts the node's tunnel is the measured pair with the port pinned, then gets
  `WarpEndpointDuplicate` for the same pair and accepts a second endpoint as a second node.
- **TUI:** the sort puts a 5 ms `DME` below a 90 ms `ARN`; the duplicate wraps the panel and leaves
  it idle; a finished scan selects the top desirable row and counts the round; the three-button ring
  wraps and never enters the list; arrows in the selection mode move the highlight without moving
  the star, `[Enter]` stars the row and leaves, `[Esc]` leaves and keeps the star, `y` is refused
  there, and `s` opens the list from the device half; `[`/`]` walk the device selector; the scan row
  counts dots and its hint is muted; `Select node` becomes the mode's instructions; the Create
  button brackets the pair, writes `?` for a missing half and there is no `Selected:` row; the selected endpoint's highlight reaches the
  panel's inner edge and an unselected `DME` is still red; the table inserts `colo` only in the WARP
  group and paints an unwanted code red; both selections draw Transport/Get Via (read-only for a
  stored device), the action says `Selected`, and an empty endpoint table still shows its headings
  and Scan row.
- **Seed:** the shipped `nekotui-defaults.toml` parses with `unwanted_colos = ["DME"]` and its
  `format = 2`; a format-1 configuration is upgraded once (the list reaches **the file**, the marker
  moves to 2) and a list the user then empties stays empty on the next start.
- **Workspace tests:** `neko-domain` 169, `neko-store` 56, `neko-tui` 391, `neko-control` 190+61
  (lib and six slices), `neko-runtime` 500 passed. The only failures are the four known
  `zapret::lan_relay` tests that bind `127.0.0.2` (this machine refuses it, os error 49), unchanged
  from iteration 80.
- **Static checks:** `python3 scripts/verify-static.py` → **280 passed, 0 failed**, one known hygiene
  warning about generated build caches. The three new checks pin the two catalogues/no-FK rule, the
  scanner's budget/shuffle/cheap-probe rule, and that both testers write the colo (only for a WARP spec) and the table gates
  the column on the WARP group.
- **Clippy:** no new lint from the changed code. The repository's pre-existing `pedantic` warnings
  remain in untouched files; the two new warnings found during the work (`needless_borrow` in the
  scan test, `type_complexity` on the endpoint row mapper) were fixed.
- **Formatting:** `cargo fmt --all`.

## Commands

```bash
cargo fmt --all
cargo check --workspace --all-targets
cargo test --workspace --no-fail-fast
cargo test -p neko-runtime --lib warp::scan
cargo test -p neko-runtime --lib warp::probe
cargo test -p neko-store --lib a_warp_device_and_its_endpoints_round_trip
cargo test -p neko-control --test warp_slice
cargo test -p neko-tui --lib warp_
cargo clippy -p neko-domain -p neko-runtime -p neko-store -p neko-control -p neko-api -p neko-tui -p neko-platform --all-targets
python3 scripts/verify-static.py
```

## Not done and limitations

These are scope and design consequences, not unfinished work.

| Item | Reason | Evidence |
|---|---|---|
| MASQUE endpoint scanning | The pool and the scanner are WireGuard measurements; a MASQUE device has two fixed addresses. The scan refuses a MASQUE device with `InvalidArgument` rather than pretending. | `ADR-0217`, working doc |
| Configurable batch/TTL/concurrency | The task asked for the panel, not settings with no interface; the batch is the constant 20 (40 max), the stored list is the cache, and the sidecar actor serializes starts so a concurrency knob would change nothing. | working doc assumptions |
| A stored endpoint expires on a TTL | It does not. It is shown until `r` or a device delete, and "next" re-measures; silently hiding a measurement the user paid a handshake for would be worse. | `ADR-0217` consequences |
| The panel prints `measured_at` | Not yet. The number is stored; the row shows colo and ping only, per the requested layout. | working doc |
| The panel's catalogue read blocks the frame once per open | `hydrate_warp_panel` reads devices and one device's endpoints on the draw thread; they are two small local reads, and the busy gate is for the network work, not for this. A remote daemon that hangs would freeze that frame until its client timeout. | `app.rs::hydrate_warp_panel` |
| `Enter` marks a second time | It does nothing: the star follows the cursor, so the cursor is the selection. | working doc assumptions |
| The colo is a guarantee | It is the last measurement; BGP can move it between tests, which is why both `s` and `l` refresh it. | `ADR-0218` consequences |

## Notes for the next iteration

- **The endpoint list is the actionable surface.** A colo outside the wanted set is now visible in
  both places; the next useful step is a "scan again for this endpoint's /24" or a TTL hint in the
  panel, not another table column.
- **MASQUE is the other half of the split.** `warp_devices` already stores a MASQUE account and the
  accept path handles it; only the scan is WireGuard-specific. The research's MASQUE address set is
  two hosts plus two `/24`s, which is small enough to measure per device later.
- **The four `zapret::lan_relay` failures are still environmental** and untouched.
- **The clippy baseline is still not green** for untouched files; this iteration added no new lints.
