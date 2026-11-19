# Working document: iteration 75 — the acquire path lists every listener, and a `.conf` is just another file the importer understands

> Document status: complete; report SUCCESS; not committed
> Started: 2026-11-19 · Last updated: 2026-11-19
> This is the iteration's memory. After context compaction, re-read it in full and compare it with
> `git status`. It must describe the real state of the working tree, not intentions.

## 1. Task

The maintainer's message, in order:

1. **The acquire modal's `Via` row is too narrow.** In `a` inside the WARP group, it currently
   offers only zapret exits (or the plan of a non-chain run). The running plan is one Primary and
   three chained AUX channels, and not even `:2080` appears. It must list **every live listener the
   runtime actually bound** — Primary, every AUX channel (including in chain mode) and every zapret
   exit — so any of them can be chosen as the path the Cloudflare registration goes through. Fix the
   model, not the symptom.
2. **The `Path` row in that modal is always empty and is clutter.** It belongs to the old form; it
   must not be shown where it has no meaning.
3. **The smart importer must understand AmneziaWG `.conf` files** (example:
   `tmp/WARPv1_36.conf`) the same way it understands JSON, YAML, URI lists and `vpn://` payloads: a
   file or pasted text is recognised by its structure, parsed, previewed and inserted as an ordinary
   node in the **currently selected group**. The rule: **nothing imported through this path goes into
   the WARP group or a zapret group**; insertion into ordinary groups must work.
4. **The WARP server details window (`e` on a row in the WARP group) must export such a `.conf`.**
   The exported text is intended to be pasted back through the smart importer into any **ordinary**
   group (not WARP).
5. **The importer must also handle Amnezia inline `vpn://` configurations** (example:
   `tmp/amnezia_config.vpn`). Clarified by the maintainer during the iteration: this is the same
   "any file, any structure" path — the importer identifies the file, understands its container
   structure and parses what this product can actually run.

| # | Task item | Acceptance criterion (verifiable) | State | Evidence |
|---|---|---|---|---|
| 1 | `Via` lists every live listener | Primary/AUX/zapret ports appear once each even when the listener is bound to a wildcard address; a specific non-loopback address is still not offered; test fails on the old `is_loopback()` filter | done | `state.rs::warp_via_ports`, `the_selector_lists_the_live_loopback_plan_once` |
| 2 | No empty `Path` row | The generate arm draws Source/Transport/Via/Create only; the import arm draws Source/Path/Create; navigation skips rows the arm does not use | done | `warp_add_row_used`/`warp_add_next_field`, `each_arm_draws_only_the_rows_it_uses` |
| 3 | AmneziaWG `.conf` through the importer | `.conf` text or a path to a `.conf` file is detected by structure, parsed into a `Wgx` draft, previewed, and inserted into the selected ordinary group; a WARP/zapret destination is refused by the backend with a named reason; a one-node local file never becomes a subscription group | done | `domain::wgconf`, `protocols/wgconf`, `apply_import` guard, `is_single_node_file`, tests |
| 4 | `.conf` export from the WARP details window | `c` in the details modal copies an AmneziaWG `wg-quick` file for a `Wgx` node; the panel says so; the text round-trips through the importer | done | `WgWarpSpec::to_amnezia_wg_conf`, `an_exported_conf_reimports_as_the_same_node` |
| 5 | Amnezia inline `vpn://` | Existing Xray container support is kept; an AWG container with a client `last_config` is parsed through the same `.conf` path; an Xray `last_config` and a standalone Xray JSON both import as the same VLESS + Reality node; an export that carries only server installation settings is refused with a precise explanation **shown in the preview window**, and the WARP group's import door names a `vpn://` file and points at the smart importer | done — both supplied client exports verified field for field; the older server-only token is refused by design | `decode_amnezia`, `amnezia_container_tests`, `xray_reality_outbound_keeps_every_client_field`, `vpn_export_refusal`, `a_rejected_entry_states_its_reason_…` |

## 2. Initial repository state

- Branch `main` @ `1681cbf` (`docs: path fixes`), version `0.1.74`, working tree clean.
- The user is running the packaged `0.1.74` build: `nekotuid` and `nekotui` are both alive, the live
  `runtime_state.desired_json` shows one Primary at `:2080` and three AUX channels at `:2083`,
  `:2085`, `:2081`, **all with `share_lan: true`**. That is the root of item 1: the coordinator turns
  `share_lan` into a `0.0.0.0` bind, and `UiState::warp_via_ports` filtered every non-loopback
  address out, leaving only the zapret exits. The reported symptom is reproduced from the stored
  plan, not guessed.

## 3. Code map (initial)

| Area | File | What it does now |
|---|---|---|
| Via list | `crates/neko-tui/src/state.rs::warp_via_ports` | applied connections with `is_loopback()` + running zapret exits |
| Via cycle | `crates/neko-tui/src/app.rs::cycle_warp_via` | `—` + the list above |
| Add modal | `crates/neko-tui/src/modal/mod.rs` (`ModalState::WarpAdd`) | one five-row list for both generate and import arms |
| Add modal keys | `crates/neko-tui/src/app.rs::warp_add_row_key` | fixed 0..4 row walk |
| Importer entry | `crates/neko-import/src/lib.rs::parse_container` | routes `vpn://`, zapret, JSON, YAML, wrapped text, URIs |
| Detector | `crates/neko-import/src/detector.rs` | `ImportFormat` from the first bytes/lines |
| Amnezia inline | `crates/neko-import/src/structured.rs::decode_amnezia` | zlib payload, only `amnezia-xray` + `last_config` |
| AWG parser | `crates/neko-runtime/src/warp/wgconf.rs::parse` | wg-quick + AWG S/H/J/I, but WARP-only classification and lives in runtime |
| Import apply | `crates/neko-control/src/app.rs::apply_import` | writes drafts into the selected group |
| WARP details | `crates/neko-tui/src/server_details.rs` + `ModalState::ServerDetails` | text panel; `y` URI, `e` edit, `D` delete |

## 4. Decisions and findings

### Item 1 — a wildcard bind is reachable from loopback

The coordinator writes `0.0.0.0` into `AppliedConnection.socks_addr` when the connection is shared
on the LAN (`crates/neko-runtime/src/coordinator.rs`), and the TUI asked `is_loopback()`. A listener
bound to `0.0.0.0`/`::` **is** reachable at `127.0.0.1:<port>`; that is what a wildcard means. The
filter is therefore wrong in the direction that matters: it hid the entire plan of any user who had
ever pressed `_`. The list now accepts loopback **and unspecified** addresses, maps them to the
`127.0.0.1:<port>` the registration actually dials, and still refuses a specific non-loopback
address. A test pins all three cases.

### Item 2 — rows belong to the arm that uses them

The generate arm reads no file and the import arm reads no network. Drawing `Path` on the generate
arm produced the inert row the maintainer saw. Each arm now draws only its own rows; the cursor
walks the visible ones, so `Tab`/`Down` cannot land on a row that does nothing.

### Item 3/5 — one `.conf` parser, in the layer both callers can use

`neko-runtime` already has `warp/wgconf.rs`, which parses wg-quick plus AmneziaWG `S1…S4`, `H1…H4`,
`Jc/Jmin/Jmax` and `I1…I5`, and classifies WARP against non-WARP peers. It cannot be used by
`neko-import` (import must not depend on runtime), and duplicating it would be a second grammar that
drifts. The pure part (parse + classification + `WgImport`) moves to `neko_domain::wgconf`; the
runtime module re-exports it and keeps the endpoint pool, which needs `rand`. Both WARP acquisition
and the smart importer then speak the same grammar.

The engine reaches a peer through Xray's WireGuard outbound plus `finalmask`; Cloudflare's WARP peer
speaks vanilla WireGuard with the measured decoy. A `.conf` whose peer key is not WARP, or whose
`S`/`H` parameters only an AmneziaWG server would use, is refused **by name** rather than imported
without its obfuscation. That is the same classification the runtime already applies, now visible at
preview time.

A profile with no decoy is imported with the built-in QUIC recipe and an explicit warning, matching
the acquisition path: a node without one does not tunnel on a blocked network. The exported file
always carries the decoy, so the round trip preserves what the engine actually runs.

### Item 3 — the group rule belongs to the backend

The TUI already refuses pasted servers in the WARP group (`paste_refusal`). The new rule is enforced
again in `apply_import`: a preview that contains a `Wgx` draft (the shape every imported WireGuard
or AmneziaWG profile has) is refused when the destination has `warp_label` or `kind == Zapret`. The
TUI is a client; the backend is the authority, and a direct API caller gets the same answer.

### Item 4 — export is a property of the node, not a second file format

`WgWarpSpec` is self-contained (`ADR-0117`); the `.conf` text is a rendering of that spec: private
key, addresses, MTU, peer key, endpoint, reserved, pre-shared key, keepalive, the AWG `S/H/J/I`
parameters and the decoy. The writer lives beside the type in `neko-domain` and is tested by a
round trip through the importer. The details modal offers it only for `Wgx`; a MASQUE node has no
`.conf` form. The panel title gains `C copy .conf` only when the key does something.

### Item 5 — a `vpn://` payload is a container list, and the client config is inside it

`decode_amnezia` already reads `amnezia-xray` containers whose `last_config` is an Xray config. It
now also reads an AWG container's `last_config` and sends it through the same `.conf` parser. It
does **not** invent keys: the maintainer's `tmp/amnezia_config.vpn` decodes to a server installation
token (`hostName`, SSH `userName`/`password`, container settings) with **no** `last_config` for
either container, so there is no client private key or peer public key in it — and no Xray UUID — and
nothing in it can authenticate a client. The refusal names that fact and says what to export from
Amnezia instead. This is an honest limitation of the file, not a missing parser branch.

The preview window used to show only `Invalid: 1`, which is indistinguishable from "the format is
broken". It now prints the importer's own reason for each rejected entry (the first four), and its
footer says "Nothing to import" when there is no valid entry, so `Enter` no longer applies an empty
preview. The WARP group's `a` → `Import` door is a different door: it reads a `wg-quick` file, and a
`.vpn` container list placed there is now refused by name and pointed at `p`.

**The client exports supplied for the check were verified field for field.** `tmp/amnezia_config1.vpn`
carries one `amnezia-xray` container with a `last_config`, and `tmp/amnezia_for_xray2.json` is the
same connection as a standalone Xray client config. Each previews as **one VLESS node**; a probe read
the source JSON (the standalone file and the decoded `last_config`) and compared host, port, UUID,
`flow`, `mode = Reality`, SNI, uTLS fingerprint, Reality public key, short ID and the TCP transport.
Every field matched. The two exports carry different UUIDs — they are two client exports of one
server, not one file in two wrappers — so the check compares each node with its **own** source, not
the two nodes with each other.

The apply step found a second defect: both files arrive with a source URL, and the old source-import
branch wrapped the single node in a `file://` subscription group named after the file. One node is a
node, not a list: `is_single_node_file` now sends a **local file with one server** through the
ordinary apply path. A multi-node local file still becomes a refreshable source, and a URL is still a
subscription even when it answers with one server. The throwaway service run applied both real files
into one ordinary group: one row each, no group created, both stored as `Vless`.

## 5. Verification log

| Date | Command | Result | Notes |
|---|---|---|---|
| 2026-11-19 | inspection of the live `runtime_state.desired_json` | passed | four connections, `share_lan: true` on each → `0.0.0.0` binds |
| 2026-11-19 | `cargo test -p neko-domain -p neko-import` | passed | 159 + 239 + 3 tests |
| 2026-11-19 | `cargo test -p neko-control --lib` | passed | 181 tests, 1 ignored |
| 2026-11-19 | `cargo test -p neko-tui` | passed | 376 tests |
| 2026-11-19 | `cargo test -p neko-platform -p neko-store` | passed | 138 + 53 tests |
| 2026-11-19 | `cargo test --workspace --no-fail-fast` | failed (pre-existing) | only the 4 `zapret::lan_relay` tests that bind `127.0.0.2` |
| 2026-11-19 | `python3 scripts/verify-static.py` | passed | 251 passed, 0 failed, 1 warned |
| 2026-11-19 | throwaway preview of `tmp/WARPv1_36.conf` | passed | one `Wgx` node; the temporary test file was removed |
| 2026-11-19 | throwaway preview of `tmp/amnezia_config.vpn` | passed | one invalid entry: no `last_config`, container names and the export-a-client instruction; the preview window prints that reason instead of a bare count |
| 2026-11-19 | throwaway preview + field check of `tmp/amnezia_config1.vpn` | passed | one VLESS/Reality node; every field equals its own `last_config` |
| 2026-11-19 | throwaway preview + field check of `tmp/amnezia_for_xray2.json` | passed | one VLESS/Reality node; every field equals the source outbound |
| 2026-11-19 | throwaway service preview → apply of both files | passed | one row each in the selected group, no group created, both stored specs are `Vless` |

## 6. Follow-ups

- `tmp/amnezia_config.vpn` (the first sample) is a server installation token and has no client
  config, so it stays a refusal by design. The two later exports are client connections and import
  correctly. Turning the **server installation** profile into a node would mean SSH-provisioning a
  peer on the server: a separate feature with its own credential handling, not a parser branch.
- **No real configuration data is committed, including in tests.** The given files were read only in
  a throwaway verification; fixtures use placeholder keys, documentation addresses and a synthetic
  `I1` chain.
- The exported `.conf` merges `I1…I5` into one `I1` line because `WarpDecoy` stores the chain as a
  flat sequence. For WARP profiles in the corpus that is exactly one `I1`; a multi-`I` file would
  round-trip as the same bytes in one line.
