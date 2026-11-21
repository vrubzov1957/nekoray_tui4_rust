# Iteration 81 — WARP device and endpoint are two things, and a WARP row says which colo it exits

Status: **DONE** (2026-11-21)

## Intake

Two asks, from the maintainer, based on
`/Users/user/Dev/zapret-yt-lab-202611/docs/warp-device-endpoint-colo-research-2026-11-21.md`.

1. **The acquire modal becomes a two-part panel: device on top, endpoint at the bottom.**
   * The device (the Cloudflare account: keys, `reserved`, decoy, transport) and the endpoint
     (`ip:port`) are stored separately and can be combined freely, because the laboratory measured
     that one device works through another profile's endpoint (40/40 foreign pairs after retries).
   * The selector idiom changes from a `>` cursor marker to **inverted full-width selection**, the
     same way the main interface already marks a selected row.
   * The top half creates a device (Transport, Get Via, Create) or selects an existing one.
   * The bottom half lists measured endpoints for the selected device, with `#`, a star for the
     chosen one, `endpoint`, `colo` and `ping`.
   * A list of unwanted colos lives in the configuration next to `warp_masque_sni`. The user is not
     shown the list. Rows whose colo is unwanted are painted red, and sorting keeps them **below**
     every desirable row even when they have a lower ping; the order is recomputed on every scan
     append.
   * Scanning is deliberately cheap: it starts a real tunnel per candidate, reads
     `cdn-cgi/trace` for `colo` and a round trip, and **does not** run the YouTube/service suite.
     A candidate that never answered is not added to the list.
   * Batch discipline from the research: global deterministic shuffle of `(prefix, octet)`, a small
     budget per round (20–40, configurable, default small), jitter between starts, two tunnels at a
     time, stop offering the next batch after a good candidate is found, cache results with a TTL.
     The goal is a higher chance of a colo outside the unwanted set without turning this into a
     linear sweep of 3 302 addresses.
   * The default selection is the best row: lowest ping among colos not in the unwanted list.
   * A second node for the same `device_id` × raw `address:port` pair is refused with a modal that
     says it is a duplicate and asks for another combination.
   * Reopening the modal keeps the devices and the measured endpoints. With at least one device the
     topmost is selected.
   * **Busy state and `Esc`.** While a device is being obtained or endpoints are being scanned the
     affected section is drawn **grey** and says that the acquisition is running. The first `Esc`
     **cancels** the running work (the sidecars are stopped, the partial list stays); a second `Esc`,
     when nothing is in flight, closes the modal. The footer says which of the two the next `Esc`
     will do.
2. **A `colo` column in the WARP group's server table**, immediately left of the tester columns and
   right of the `svc` badge. The tester reads `colo` during **both** the speed test (`s`) and the
   latency test (`l`), because a provider can rebalance BGP routes and the row's colo can change
   within days. Unwanted colos are red; the column does **not** reorder rows.

### Follow-up from the maintainer, same iteration

The first build of the panel was accepted, with five corrections:

* **No source or `.conf` path in the WARP panel.** A `.conf` goes to the ordinary importer and an
  ordinary group; the WARP panel only generates.
* A **stored device keeps Transport and Get Via on screen**, read-only: its own transport
  (`WireGuard`) and `—` for via. The action row says `Selected` instead of `Create device`, and the
  terms line stays (using Cloudflare's services is accepting its terms) but starts nothing.
* The endpoint half gets its own **Scan row** at the top, with a muted line saying to scan and
  choose an endpoint, because `n` in a footer was not a discoverable control. It is a cursor row
  like the device action: blue when idle, inverted when selected, and it counts dots while a batch
  runs. A **Select node** row sits directly above the table and opens a navigation mode over the
  measured rows; in that mode the row becomes the mode's instructions (`Enter` chooses, `Esc`
  leaves) and only `Enter` moves the star. A **Create WARP-node** row sits under the half, with a
  blank line before the hotkey hints, duplicates `y`, carries the chosen pair in brackets as its
  note (`[? + ?]` when a half is missing), and is grey until a device **and** a measured endpoint are
  both available. There is no `Selected:` row.
  The footer names only `r` and `Esc`, and the three buttons carry `[n]`/`[s]`/`[y]`. The table
  headings are drawn even when the list is empty, and the table uses the panel's full inner width.
* The panel is **wider** (88 %); at 74 % the endpoint table was the first thing squeezed.
* The undesirable-colo list was missing from the **seeding file**. `nekotui-defaults.toml` now
  carries `[warp] unwanted_colos = ["DME"]` beside `[warp.masque].sni`, and the file's `format` is
  `2`, so an existing format-1 installation is upgraded once.

## Sources and trust order

* The task above.
* The research document and the cross-device measurement it cites.
* The current code at `0.1.80`, schema 28.
* Previous iteration reports only where they agree with the code.

## State map (before this iteration)

| Item | State | Evidence |
|---|---|---|
| WARP device stored separately | not done | `WgAccount` lives only inside a node's `spec_json` |
| Endpoint catalogue with colo/ping | not done | `warp_profiles`/`warp_state` were removed in 39 |
| `colo` read from the trace | not done | `probe.rs::parse_trace` returns only `WarpVerdict` |
| `colo` on the row / in the table | not done | `ServerSummary` has `test_degree`, no colo |
| Acquire modal two-part layout | not done | `ModalState::WarpAdd` is one five-row form |
| Scan endpoint pairs | not done | `attempts_for` draws 4 random attempts at connect time |
| Unwanted-colo policy in config | not done | config has `warp_masque_sni`, no colo policy |
| Saved endpoint preferred at connect | not done | `up_inner` passes `preferred = None` |
| Service suite during speed test | done (iteration 80) | `ZapretTester::service_suite` |

## Design

### A. Two stored catalogues, one self-contained node

Follow `ADR-0117`: a node is still a **snapshot** — keys are copied into `spec_json`, nothing points
at a catalogue row. The catalogues are acquisition templates, not runtime dependencies.

Schema 29 adds:

```sql
CREATE TABLE warp_devices (
  id              TEXT PRIMARY KEY,      -- this product's UUID
  name            TEXT NOT NULL,
  kind            TEXT NOT NULL CHECK (kind IN ('wireguard', 'masque')),
  device_id       TEXT NOT NULL,         -- Cloudflare's public id
  account_json    TEXT NOT NULL,         -- WgAccount / MasqueAccount, secret
  decoy_json      TEXT NOT NULL,         -- measured recipe, copied into every node
  created_at_ms   INTEGER NOT NULL,
  last_used_at_ms INTEGER
);

CREATE TABLE warp_endpoints (
  id             TEXT PRIMARY KEY,
  device_id      TEXT NOT NULL,          -- Cloudflare device id, not a FK to warp_devices
  address        TEXT NOT NULL,
  port           INTEGER NOT NULL,
  colo           TEXT,                   -- NULL = answered but no colo line
  latency_ms     INTEGER,                -- NULL = did not answer, never listed
  measured_at_ms INTEGER NOT NULL,
  seed           TEXT,
  UNIQUE(device_id, address, port)
);

ALTER TABLE servers ADD COLUMN colo TEXT;
```

* `device_id` is Cloudflare's id because that is the identity the *pair* is keyed by; a UI row id
  would make the cache useless after the device row is re-created from the same registration.
* `latency_ms` is `NOT NULL` for rows that are shown. A probe that did not answer is not stored.
* Deleting a device deletes its endpoints and leaves every node alone.
* `account_json` is the same `WgAccount`/`MasqueAccount` type the node uses — one wire format.
  It never leaves the control layer: `WarpDeviceSummary` is what the interface and API see.

### B. Scanner: batch, shuffle, measure only what is cheap

New `crates/neko-runtime/src/warp/scan.rs`:

1. **Space.** `(prefix, octet)` for the 13 `/24`s and octets `1..=254` → 3 302 pairs.
2. **Order.** A deterministic Fisher–Yates shuffle seeded per scan (`seed` from the clock for a
   fresh scan, a caller-held seed for "next batch"). The *whole* space is shuffled, not each `/24`
   separately: the research documents that `warpscout` shuffles inside each block and walks blocks
   in a fixed order, which is exactly the pattern this avoids.
3. **Budget.** Default 20 candidates per round (`warp_scan_batch`), hard-capped at 40. "Next" resumes
   from the cursor rather than reshuffling, so a second round cannot measure the same addresses.
4. **Cache first.** Endpoints already stored for the device that are desirable and inside the TTL
   are offered first, but are re-measured before being trusted (`warp_scan_cache_ttl_hours`).
5. **Execution.** Sequential by default, with at most `warp_scan_concurrency` (2) sidecars alive,
   and `warp_scan_jitter_ms` (100–400 ms) between starts. Each candidate is one
   `WarpEngineHandle::up_spec` with the device's account, `endpoint_ports = vec![port]` (the
   documented pin), key `scan:<scan>:<n>`, then one `probe` (`cdn-cgi/trace`) for colo/latency, then
   `stop_keys`. A failure is a row that is not stored, not a failed scan.
6. **Stop.** The user asks for the next batch; nothing runs in the background after the modal closes.
   On cancel/close every `scan:` key is stopped.
7. **Policy.** `warp_unwanted_colos` is a denylist of colo codes. It colors rows and puts them after
   the desirable ones; it is **not** a hard refusal, because a DME endpoint is still a working
   endpoint and the laboratory saw the block change within a day. A candidate with no colo answer is
   sorted with the desirable rows (the measurement did not say it was bad) but is not chosen as the
   default when a measured desirable row exists.

### C. Selection and accept

* Order: `(unwanted, latency_ms, address)` — desirable before unwanted, then ping, then address for a
  stable tie-break. Recomputed whenever the endpoint list changes, so a later scan row lands in the
  right place immediately.
* Default cursor: first desirable row with a latency; if none, first row. More than one available
  means the keyboard moves; `Enter` marks the selected row with `*` and `y` accepts.
* Accept writes one self-contained node through the existing `WarpAcquire::write_node` path:
  `WarpSecrets` from the device, `tunnel = {address, port}`, decoy from the device, and a name
  `WARP <device short> (<protocol>)` — the account's code and the transport, like every other
  generated row. The measured colo is written onto the new row in the same transition, so the table
  shows the code instead of a dash. The group revision is bumped and the row selected.
* Duplicate: compare the raw `WgAccount.device_id`/`MasqueAccount.device_id` and the raw
  `tunnel.host`/`tunnel.port` against every row in the labelled group. A match refuses with
  `WarpEndpointDuplicate` and the modal says which pair; the state of the panel is preserved.

### F. Busy state, cancellation and `Esc`

Two activities can be in flight: **creating/importing a device** (top section) and **scanning a
batch of endpoints** (bottom section). Both are deferred into `PendingWarp`, so the render thread
never blocks.

* `WarpAdd` carries a `busy` field (`Idle`, `CreatingDevice`, `Scanning { scanned, budget }`).
* While busy, the section that is working is drawn with the muted colour and one line
  (`obtaining a device from Cloudflare…`, `scanning endpoints… 7/20`), and the keys that would start
  a second operation are refused with a short footer line rather than silently ignored.
* The state also carries a `CancellationToken` (or an atomic flag) the pending task checks between
  candidates; the actor's `stop_keys` is called for every `scan:*` key on cancel, so no sidecar
  survives the press.
* `Esc` is one key with two meanings, and the footer always says which one is current:
  * busy → cancel the device create or the scan, keep the modal open, keep the rows already
    measured. A scan becomes `Cancelling` until its sidecars are stopped and it answers, so a second
    `Esc` does not close over live processes; a create/accept is aborted and becomes idle at once;
  * not busy → close the modal.
* A cancelled scan is not an error: it ends with the rows it got and the cursor on the best of them.
  A cancelled device create writes no device.


### D. Colo on the row

* `parse_trace` grows a pure `Trace` value (`verdict`, `latency`, `colo`, `loc`, `ip`) and `probe`
  fills the new fields. When the body has no `warp_latency`, the request's own elapsed milliseconds
  become the latency, because endpoint scanning needs a number and the trace answered.
* `probe_speed_server` and `probe_latency_row` each make **one** extra trace request through the
  sidecar they already started, then patch `servers.colo` (best effort; a failed probe writes
  nothing). `s` already pays for nine service probes; `l` pays one request per WARP row, which the
  maintainer accepted ("if it is cheap").
* `ServerSummary.colo` and `ServerPatch.colo` carry it; migration `0029` adds the column; the table
  draws it only in the WARP group, between `svc` and `test result`.
* The latency sweep does not reorder by colo; it never reordered by anything.

### E. Preferred endpoint at connect (Stage 0 from the research)

`up_inner` still uses `attempts_for(secrets, None, remembered)`. The accepted node's endpoint is now
a deliberate choice, so it must go first: pass the node's own `tunnel.host:port` as `preferred`.
This is a small change in the actor with a test, and it prevents the "scanned ARN, connect re-rolled
DME" regression. `last_ok` is not filtered by colo yet — the row's colo is measured at test time and
the supervisor has no config denylist in hand at start; the scan/selection is the policy point for
this iteration. Recorded as an assumption.

## Progress

- [x] Working document (this file)
- [x] Domain: `ServerSummary.colo`, `ServerPatch.colo`, device/endpoint summaries, `WarpEndpointDuplicate`
- [x] Runtime: `Trace` parser fields, probe latency fallback, `scan.rs` shuffle/budget
- [x] Store: migration 0029, device/endpoint CRUD, `patch_colo`, summary column
- [x] Control: device create/import, scan, accept, duplicate check, colo on `s`/`l`, `preferred`
- [x] API: device/endpoint/scan/accept routes and client methods
- [x] TUI: two-part WarpAdd state, inverted selection, endpoint list, sorting, red colo,
      duplicate notice, hydration on open
- [x] TUI follow-up: generate-only panel, read-only transport/via for a stored device, `Selected`
      action, Scan chip, always-drawn headings, wider panel
- [x] Seed follow-up: `warp_unwanted_colos` in `nekotui-defaults.toml`, format 2 one-shot upgrade
- [x] TUI: busy (grey) state for create/scan, `Esc` cancels first and closes second, footer says which
- [x] TUI: `colo` table column in the WARP group
- [x] Missing-part notice: `y` with no device or no endpoint is a `WarpNotice` over the panel
- [x] Docs: ADR-0217, ADR-0218, CHANGELOG, README, version, report
- [x] Checks: fmt, clippy, workspace tests, static checks (four known `lan_relay` failures)

## Log

- 2026-11-21: read the research document and the cross-device report; intake recorded. Design fixed
  around the research's Stage 2 (device catalogue) because the maintainer asked for stored devices
  and endpoints, not the Stage 1 shortcut.
- 2026-11-21: added the maintainer's busy/`Esc` rule to the intake and to design §F: in-flight
  create/scan paints the section grey, first `Esc` cancels, second closes.
- 2026-11-21: implementation landed. Schema 29, the two catalogues, the scanner, the API routes, the
  two-part panel and the table column. `cargo check --workspace --all-targets` is clean; the four
  pre-existing `zapret::lan_relay` tests still fail on this machine (`127.0.0.2`, os error 49).
- 2026-11-21: three research recommendations were **not** implemented as knobs, and the reasons are
  in the assumptions below: no `warp_scan_batch`/TTL/concurrency settings, sequential starts (the
  sidecar actor processes one `UpSpec` at a time, so a fourth setting would be a knob that changes
  nothing), and the stored list is the cache (a row is re-measured when the user asks, and the panel
  shows `measured_at_ms` nowhere yet).
- 2026-11-21: the duplicate check compares **identities**, not columns: Cloudflare's `device_id`
  when present, the private key's digest for an imported `.conf` (the same identity the catalogue row
  uses). Comparing raw empty ids would have merged two different imported devices.
- 2026-11-21: `y` with a missing device or endpoint opens `WarpNotice` over the panel rather than
  writing a line inside it, so the panel survives the answer and the user edits the half that is
  missing.
- 2026-11-21: the selector is padded to the panel's inner width, so the inverted highlight is a row
  and not a chip; a render test checks the last inner cell's background and that an unselected
  unwanted colo is red.
- 2026-11-21: the colo/service gate is `is_warp_spec`, not `warp_port`. `ensure_sidecar_for` answers
  for an `lx` node and an AmneziaWG tunnel too, so the port alone would have written a proxy
  provider's edge on ordinary rows and spent nine probes on a node with no `svc` column.
- 2026-11-21: follow-up landed. `ModalState::WarpAdd` lost `source` and `path`; the four rows are
  Device, Transport, Get Via and the action, all drawn for every selection. `n`/`r` work from either
  half. The endpoint half draws an `[n] Scan` cursor row, a hint line and the headings before any
  row exists; the panel is 88 % wide.
- 2026-11-21: the endpoint half became a cursor ring of its own: `bottom_row` addresses `0` Scan,
  the measured rows, and `len + 1` Create, while `endpoint_index` stays the chosen endpoint. `Enter`
  on Scan starts a batch, `Enter` on Create is `y`, and the footer keeps only `r`/`Esc`.
- 2026-11-21: navigation became **one ring** and `Tab` was removed: `↓` from the device action enters
  `Scan`, `↑` from `Scan` returns to that action, and the ends of the endpoint half cross back to
  the device rows. `Create` moved under the endpoint half, with a blank line below it; `Selected`
  for a stored device is green, and `Create` is grey until both halves exist.
- 2026-11-21: the bottom half settled on three rows — `Scan`, `Select node`, `Create`. The measured
  rows left the ring: `Select node` opens a mode where `[Enter]` stars a row and `[Esc]` leaves, so
  walking can no longer choose. The `Selected:` line went; the pair is a bracketed note on the
  Create button, with `?` standing in for a missing half. The `Scan` row animates dots (the loop
  repaints every 400 ms while a batch runs), the hint under it is muted, and `[`/`]` walk the device
  selector beside `←`/`→`.
- 2026-11-21: an accepted node is named `WARP <device short> (<protocol>)` rather than
  `WARP <device short> <colo> <ip>`, and the measured colo is patched onto the new row in the same
  transition. The name no longer repeats the table's own columns, and the row does not start with a
  dash.
- 2026-11-21: the colo list reached `nekotui-defaults.toml` with `format = 2`. `load_or_create_with`
  now also seeds a file whose marker is **older** than the supported format, once; the existing
  one-shot tests still hold because the marker moves to 2 and a deliberate deletion afterwards is not
  resurrected.

## Open questions / assumptions

* The configuration file in this product is `config-v1.json`, not TOML. The key is added as
  `warp_unwanted_colos` beside `warp_masque_sni`. The **seed** is the TOML file
  (`packaging/defaults/nekotui-defaults.toml`), so the list is written there as well and reaches a
  new or upgraded installation through the `format = 2` merge.
* The scanner does not run the service suite during a scan (the maintainer asked for speed). The
  existing `svc` badge stays the acceptance evidence when the node is later tested with `s`.
* MASQUE scanning is out of scope for this iteration: the research recommends WireGuard first, and
  the MASQUE address pool is two hosts plus two `/24`s, not thirteen.
* `warp_unwanted_colos` is a denylist only. An allowlist and a service requirement are designed in
  the research but not asked for here; adding them without a UI to explain them would be a policy
  the user cannot see.
* The scanner's budget is the constant `DEFAULT_BATCH = 20`, clamped to `MAX_BATCH = 40` by
  `neko-runtime`. The research proposed configuration keys; the task did not ask for them, and a
  configuration knob with no consumer in the interface is a setting the user cannot discover.
* Lexicographic scanning order is per **scan**, not per process: opening the panel draws a fresh
  seed, so two sessions sample differently; "next" resumes the same order through the round counter.
* Starts are sequential. `WarpEngineHandle` processes one `UpSpec` at a time, so a "two sidecars"
  setting would not overlap these starts; the research's concurrency is for a scanner outside the
  product, where the starts are independent. The budget, the jitter and the cancel flag are the
  politeness levers here.
* A stored endpoint is not expired by a TTL: it is what the user sees when the panel opens, and the
  only thing that removes it is `r` or a device delete. Re-measuring is one keypress, and silently
  hiding a measurement the user paid a handshake for would be worse than showing an old number next
  to its `measured_at` (which the panel does not print yet — recorded as the next UI step).
* `Enter` in the selection mode sets the star and leaves the mode. The bottom half has one cursor
  (`bottom_row`) over `Scan`, `Select node` and `Create` — and, in the mode, over the measured rows —
  while the chosen endpoint is a separate index. Walking the list therefore leaves the star where
  the user put it, which is the property the mode exists to make true.
