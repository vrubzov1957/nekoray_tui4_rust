# ADR-0217 — A device and an endpoint are two catalogues, and a scan measures the pair

**Status:** Accepted (iteration 81).
**Date:** 2026-11-21
**Related:** `ADR-0113` (a WARP node is its own tunnel), `ADR-0117` (the node is a self-contained
snapshot), `ADR-0118` (no catalogue behind a node), `ADR-0198` (the summary columns), `ADR-0215`
(the service badge), `ADR-0218` (the colo column this evidence feeds).

---

## Context

The laboratory measured that a WARP **device** and a WARP **endpoint** are separable:
`warp-device-endpoint-colo-research-2026-11-21.md` reports 40/40 foreign device × endpoint pairs
tunnelling after retries, and it reports the endpoint as the half that decides which Cloudflare colo
the traffic exits through. The product had neither half stored. A node was a snapshot of both
(`ADR-0117`), so the only way to reuse an account was to write another node, and the only way to try
another address was to edit the account by hand.

The same research measured that a colo can stop carrying YouTube while carrying everything else, and
that the useful evidence is cheap: one `cdn-cgi/trace` through a real tunnel names the colo and gives
a round trip. Running the full service suite per candidate would turn a 20-candidate batch into 200
requests and answer a question the user has not asked yet.

Three product constraints shape the decision:

* A node must stay self-contained. It is exported, backed up and deleted as one row, and a node that
  pointed at a device row would stop being either (`ADR-0117`, `ADR-0118`).
* A DME endpoint is **not** broken. The laboratory saw the YouTube block move within a day, so an
  unwanted colo is a preference, never a refusal.
* A desktop user runs one acquisition at a time. The scan is a keypress, not a background service.
* Importing a `.conf` is already a first-class path into an **ordinary** group. A second importer
  inside the WARP panel duplicated it and grew a source row and a path row that only one arm used.

## Decision

**1. Two catalogues, no foreign keys.** Schema 29 adds `warp_devices` and `warp_endpoints`; neither
is referenced by `servers`. They are acquisition templates: what the panel lists, measures and
combines. Deleting a device deletes its measurements and leaves every node alone.

* `warp_devices` stores this product's row id, the label, the transport (`wireguard`/`masque`), the
  Cloudflare `device_id` (unique), the serialized account and decoy, and the timestamps. The
  account JSON is the same `WgAccount`/`MasqueAccount` a node's spec carries — one wire format.
* `warp_endpoints` is keyed by **Cloudflare's** `device_id` × `address` × `port`, not by this
  product's row id. The identity a measurement belongs to is the device Cloudflare knows; recreating
  the catalogue row from the same registration must not throw the measurements away. `latency_ms` is
  nullable in the schema and never null in practice: a candidate that did not answer is not stored.
  `colo` is nullable because an edge can answer a trace without naming its colo.

**2. The panel is the only writer; the API carries summaries.** `WarpDeviceSummary` and
`WarpEndpointSummary` are the shapes the interface and API see. `WarpDeviceRecord` (with
`account_json` and `decoy_json`) is public only inside the control crate, and its `Debug` prints
`<redacted>` for both secrets — the `DbMsg` that carries it derives `Debug`, so the redaction has to
live on the type or a log line becomes a key leak (rule §22.11).

**3. The scanner is a deterministic shuffle with a cursor, and it starts real tunnels.** 
`neko-runtime::warp::scan` owns the `(prefix, octet)` space (13 `/24`s × 254 = 3 302 candidates), a
seeded Fisher–Yates shuffle of the whole space, and a cursor. `DEFAULT_BATCH = 20`, hard-capped at
40. Each candidate is one `WarpEngineHandle::up_spec` through the product's own sidecar path, with
`endpoint_ports = vec![port]` — the documented "dial exactly this" form of `attempts_for` — one
`cdn-cgi/trace`, then `stop_keys`. A candidate is stored only when the trace says `warp=on|plus`
**and** produced a latency. No YouTube probe, no service suite: that evidence belongs to the tester
(`ADR-0215`).

Starts are sequential because the sidecar actor processes one `UpSpec` at a time. The politeness
levers that do exist are the budget, a 150 ms pause between starts, and one global cancel flag
(`Inner::warp_scan_cancel`) that the loop checks between candidates and that stops every `scan:` key
on its way out. One flag is enough because the interface allows one scan at a time.

**4. A node's own endpoint goes first at start.** `up_inner` now passes the node's
`tunnel.host:port` as `preferred` to `attempts_for`. Before this, the chosen address was only the
first entry of a table that could be reordered by a remembered label, so a node accepted on ARN could
start by re-rolling DME. The regression this prevents — "I chose the endpoint I measured and the
connect used another" — is the one the whole iteration exists to remove.

**5. A duplicate is a pair, and identity is not always a column.** `accept_endpoint` compares the
device identity and the raw `address:port` against every row of the labelled group. The identity is
Cloudflare's `device_id` when the account has one and the private key's digest for an imported
`.conf` — the same strings the catalogue row stores. Comparing raw `device_id` values would have
treated every imported device as the empty string and merged different devices with the same
endpoint. A duplicate returns `WarpEndpointDuplicate`; the panel comes back with a `WarpNotice` that
names the pair and offers another endpoint or another device.

**5a. The node is named for its account and protocol, not for its endpoint.** The accepted row is
`WARP <device short> (<protocol>)` — `named_with_device` with the same base the other generated rows
use. The colo and the address are facts about the endpoint and live in their own columns; putting
them in the name made one device's several endpoints produce long names that repeated three cells of
the table. An imported device's synthetic `import:<digest>` identity is stripped before the code is
taken, so those rows read `WARP a1b2 (WireGuard)` rather than `WARP impo (WireGuard)`.

**6. The panel's `Esc` has two meanings and the footer says which.** In-flight create/scan paints the
working section muted. The first `Esc` cancels: a scan sets the flag and stops its keys, and the panel
enters `Cancelling` until the scan answers — still in flight, so a second `Esc` cannot close the
panel over sidecars that are still being stopped and a new scan cannot start beside them. A create or
an accept aborts its spawned task, so a registration that arrives afterwards is not stored. The
second `Esc`, with nothing in flight, closes the panel. A cancelled scan is not an error: the rows it
already measured stay.

**7. `y` with a missing half is a notice, not a write.** With no device or no selected endpoint the
panel is wrapped in `WarpNotice` explaining which half is missing and how to get it. The panel is the
state underneath and returns when the notice closes, so the user edits the thing that is missing
instead of rebuilding the form.

**8. The panel only generates, and every row stays on screen.** The generate/import arm and the path
field are gone: a `.conf` is imported by the ordinary importer into an ordinary group, and the WARP
panel has one source of devices — Cloudflare registration. A **stored** device keeps the Transport
and Get Via rows visible, read-only, with its own transport and `—`; the action row says `Selected`
in **green** and the terms line stays, because using Cloudflare's account is still an agreement with
Cloudflare. Green rather than blue is the difference between a statement ("this is the account the
form is on") and an action ("press to obtain one"). Hiding rows when the selection moved made the
form look like a different form, and left the user unable to see which transport the account they
picked actually is.

**9. The endpoint half advertises itself, and its actions are rows.** `Scan` sits at the top of
the endpoint half, `Select node` directly above the table, and `Create WARP-node` under the half,
with a blank line between it and the hotkey hints. All three are full-width cursor rows of the same
kind as the device form's action row: blue when available, inverted when the cursor is on them.
`Create` is **grey** until both halves exist (a stored device *and* a measured endpoint) — a button
that cannot run yet must not look like one that can — and blue once they do. The chosen pair is the
button's own note (`[2de4 (WireGuard) + 188.114.96.96:2408]`), not a separate `Selected:` line: the
last action of the panel is also its statement about what it would build. `Enter` activates the row
it is on; `n`/`r`, `s` and `y` still work from anywhere, and the buttons carry their own
`[n]`/`[s]`/`[y]` hints. A half that is not chosen is a `?` in the note (`[? + ?]`,
`[2de4 (WireGuard) + ?]`), so the button says what is missing instead of dropping the note. The hint
under `Scan` is muted, like every other note on the panel — it is an instruction, not a value. The footer names only the keys without a row — `r` and `Esc`. The table
headings are drawn before any row or device exists, and the table is pinned above both footer rows,
so a long measured list cannot push either off the panel. While a batch runs, the `Scan` row counts
in dots (`.`, `..`, `...`, one every 400 ms) and the loop repaints for it: a button that does not
move is indistinguishable from a key that did nothing. The cursor and the chosen endpoint are
separate indices, so stepping through the buttons leaves the star where it was.

**9a. There is one navigation ring, not two panes.** `Up`/`Down` walk the device rows, then `Scan`,
`Select node`, `Create`, and back to the device rows; there is no `Tab` switch to remember. The
measured rows are deliberately **not** on this ring, so an arrow can never star one by accident. The
two edges are the only places the cursor changes halves, which is what the user asked for and what
makes the panel read as one list with two headers rather than two panes. The device selector answers
to `[`/`]` as well as `←`/`→`, because those are the keys the group bar already uses for the same
gesture.

**9b. Choosing is a mode, not a side effect of walking.** `Select node` opens a navigation mode over
the measured rows: `↑`/`↓` move the highlight, `[Enter]` stars the highlighted row and leaves the
mode, `[Esc]` leaves without choosing, and every other key is refused. The row that opened the mode
turns into its instructions while it is on — with the keys in brackets, like the buttons — so the
panel says how to leave as well as how to enter. This
exists because a cursor that walked over a measured row used to choose it: passing over the list on
the way to `Create` silently changed what `Create` would build. The star is a decision and now takes
an `Enter`.

**10. The undesirable-colo list is seeded.** `nekotui-defaults.toml` grows `[warp]
unwanted_colos = ["DME"]` beside `[warp.masque].sni`, and the file's `format` moves to `2`. A
`config-v1.json` whose marker is below `2` is upgraded **once**, filling only values that are empty;
after that the marker is `2` and a list the user empties stays empty. The list describes the measured
network, like the MASQUE name, so it belongs in the configuration rather than the database. A
`DME` endpoint seen on this line carried everything except some YouTube families; that is why it is
red and sorted last, never refused.

## Consequences

* A node remains one self-contained row. There is no healing pass that reads the catalogues at start,
  and an export or a backup cannot carry a secret the node did not already carry.
* The measured endpoint is a choice the user can see. `up_inner` honours it on the first attempt.
* The acquire scan is bounded and interruptible, and it does not pretend to test YouTube. The `svc`
  badge is still the acceptance evidence, produced by `s` on the node (`ADR-0215`).
* MASQUE scanning is out of scope. A MASQUE device can be stored and selected; the endpoint pool and
  the scanner are WireGuard measurements, and the scan refuses a MASQUE device with
  `InvalidArgument` rather than pretending the pool applies.
* The scanner is not invisible. Cloudflare sees the handshakes and the provider sees the UDP flows;
  the budget limits how many an ordinary keystroke creates, not whether they exist.
* The stored list is the cache. There is no TTL expiry: the panel shows what was measured until `r`
  or a device delete removes it, and "next" re-measures. A silent expiry would hide a number the user
  paid for.
