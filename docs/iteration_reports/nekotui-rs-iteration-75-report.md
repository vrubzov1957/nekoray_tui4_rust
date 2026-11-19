# Iteration 75 report: every live channel is a path, and a `.conf` is just another import

**Project:** nekoray_tui4_rust · **Date:** 2026-11-19 · **Working document:**
`docs/working/nekotui-rs-iteration-75-working.md`

## Status

**SUCCESS**

The acquire modal now lists the Primary and every AUX channel even when they are bound to `0.0.0.0`,
and each arm of the form draws only the rows it uses. The smart importer reads an AmneziaWG `.conf`
from text or a path into an ordinary group, the backend keeps such profiles out of the WARP and
zapret groups, and a WARP node can export its own `.conf` from the details window. Amnezia inline
`vpn://` decoding reads a client `last_config` from either an AWG or an Xray container: the two
client exports supplied with the iteration (`amnezia_config1.vpn` and `amnezia_for_xray2.json`) each
import as one VLESS + Reality node, field for field. A **server installation** token carries no
client material and is refused with that reason rather than silently imported.

## What was done

1. **The `Via` row lists every live listener** — **done**. The reported plan was one Primary and three
   AUX channels, all `share_lan: true`; the coordinator writes those as `0.0.0.0:<port>`, and
   `UiState::warp_via_ports` filtered on `is_loopback()`. The list now accepts a loopback **or
   unspecified** address (a wildcard bind is reachable at `127.0.0.1:<port>`), still skips a listener
   pinned to a specific foreign interface, and keeps the zapret exits. Evidence:
   `the_selector_lists_the_live_loopback_plan_once` (loopback, wildcard, foreign and exit in one
   plan), `ADR-0205`.

2. **No inert `Path` row** — **done**. The generate arm draws `Source`, `Transport`, `Via`, `Create`;
   the import arm draws `Source`, `Path`, `Create`. Navigation walks the visible rows and wraps;
   `Enter` on `Source` changes arms. The old fixed five-row walk is what let the cursor land on the
   inert row. Evidence: `the_cursor_walks_the_visible_rows_in_both_directions`,
   `the_generate_arm_has_no_path_editor`, `each_arm_draws_only_the_rows_it_uses`, `ADR-0205`.

3. **AmneziaWG `.conf` through the smart importer** — **done**. A file or pasted text whose first
   section is `[Interface]` with a `PrivateKey` is detected by structure
   (`ImportFormat::AmneziaWg`), parsed into a `Wgx` draft and previewed like JSON or a URI list. The
   grammar moved to `neko_domain::wgconf` so acquisition and import cannot drift. A plain WireGuard peer is accepted (the same node a `wireguard://` link makes); a profile with `S`/`H` set is refused because Xray cannot render that obfuscation. A decoy-less **WARP** profile gets the measured QUIC recipe with an explicit warning; a plain
   WireGuard server is left as its file says. Evidence:
   `an_amneziawg_conf_previews_as_one_wgx_node`, `a_wgx_quick_file_is_classified_by_its_structure`,
   `a_conf_becomes_a_wgx_draft_with_its_tunnel_and_decoy`; the maintainer's real
   `tmp/WARPv1_36.conf` previewed as one `Wgx` node in a throwaway verification (file not committed).

4. **The WARP/zapret destination rule** — **done**. `apply_import` asks the registry whether the preview carries a
   `Wgx` draft before consuming the token; a preview carrying a `Wgx` draft is refused when the selected group has `warp_label` or
   `kind == Zapret`, with the group named, and the preview stays usable for a retry. Ordinary groups
   accept the draft. Evidence: `a_wgx_draft_is_refused_only_by_the_warp_and_zapret_groups`,
   `ImportRegistry::carries_wgx`.

5. **`.conf` export from the details window** — **done**. `WgWarpSpec::to_amnezia_wg_conf` renders the
   self-contained node (keys, addresses, MTU, endpoint, reserved, pre-shared key, keepalive, AWG
   `S/H/J/I` and the decoy); `C` copies it from the details window, and the title/key hint appears only
   for a `Wgx` node. The notice says the text carries the private key. Evidence:
   `an_exported_conf_reimports_as_the_same_node`, `an_exported_node_reimports_…` (import side),
   `ADR-0206`.

6. **Amnezia inline `vpn://`** — **done**. The decoder prefers `amnezia-xray`'s `last_config`, and
   reads an AWG container's `last_config` through the same `.conf` parser. It does not invent keys.
   Verified against both client exports supplied for the check:
   `tmp/amnezia_config1.vpn` (an Xray `last_config`) and `tmp/amnezia_for_xray2.json` (the same
   connection as a standalone Xray client config) each preview as **one VLESS node**, with
   `mode = Reality`, the SNI, uTLS fingerprint, Reality public key, short ID, `xtls-rprx-vision` flow
   and TCP transport taken from that file's own values. A field-by-field probe compared each node
   with its source and found no difference. The earlier `tmp/amnezia_config.vpn` decodes to
   `containers: amnezia-awg2, amnezia-xray` with server settings and SSH credentials but **no
   `last_config` in either container**, so it is a server installation token: it is refused by name,
   the preview window prints the reason, and the WARP group's `a` → `Import` door (which reads a
   `wg-quick` file) points a `vpn://` file at `p`. Evidence:
   `an_awg_container_carries_its_client_config_into_the_same_parser`,
   `an_xray_container_still_wins_when_it_has_the_client_config`,
   `xray_reality_outbound_keeps_every_client_field`,
   `a_server_only_export_is_refused_with_the_reason_and_the_containers`,
   `an_amnezia_export_is_not_a_wg_quick_file`,
   `a_rejected_entry_states_its_reason_and_the_footer_does_not_promise_an_apply`; the real files
   were read only in throwaway verification (not committed).

   The apply check found a second defect: because both files arrive with a source URL, the old
   source-import branch wrapped the single node in a `file://` subscription group named after the
   file, instead of inserting it into the selected group. `is_single_node_file` now routes a local
   file with one server through the ordinary apply path. A throwaway service run previewed and
   applied both real files into one ordinary group: each imported exactly one row, neither created a
   group, and both stored specs are `Vless`. Evidence:
   `a_one_node_local_file_is_not_a_subscription`.

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-domain/src/wgconf.rs` | new | the one `wg-quick`/AmneziaWG grammar, moved from runtime; WARP-only classification |
| `crates/neko-domain/src/lib.rs` | modified | registers `wgconf`, deliberately outside the `warp` feature |
| `crates/neko-domain/src/server.rs` | modified | `ImportFormat::AmneziaWg` |
| `crates/neko-domain/src/warp_node.rs` | modified | `WgWarpSpec::to_amnezia_wg_conf` and its round-trip test |
| `crates/neko-import/src/protocols/wgconf.rs` | new | `.conf` → `Wgx` draft, endpoint split, structural detection, notes |
| `crates/neko-import/src/protocols/mod.rs` | modified | registers the branch |
| `crates/neko-import/src/detector.rs` | modified | structure-based `.conf` classification |
| `crates/neko-import/src/lib.rs` | modified | routes `AmneziaWg` into the preview pipeline; pipeline test |
| `crates/neko-import/src/structured.rs` | modified | `vpn://` selects a container with a client `last_config`; AWG client path; server-only refusal |
| `crates/neko-runtime/src/warp/wgconf.rs` | modified | keeps the endpoint pool, re-exports the moved parser and `WgImport` |
| `crates/neko-control/src/app.rs` | modified | destination refusal for `Wgx` previews; `carries_wgx` before `take`; single-node file routing; helper tests |
| `crates/neko-control/src/warp.rs` | modified | the WARP import door refuses a `vpn://` export by name and points at the smart importer; helper test |
| `crates/neko-control/src/import_registry.rs` | modified | `CarriesWgx` query so a refusal does not consume the preview |
| `crates/neko-tui/src/state.rs` | modified | wildcard listeners accepted; `ServerDetails.amnezia_conf`; `ImportPreview.invalid_reasons` |
| `crates/neko-tui/src/app.rs` | modified | arm-aware row walk; `C` copies the `.conf`; details construction; rejected-entry reasons carried into the preview; `Enter` does nothing on an empty preview |
| `crates/neko-tui/src/modal/mod.rs` | modified | one render per arm; title shows `C copy .conf` only for `Wgx`; preview prints each rejection reason and a no-apply footer |
| `docs/adr/ADR-0205-…` | new | wildcard listener / arm-specific rows |
| `docs/adr/ADR-0206-…` | new | `.conf` import, export and destination rule |
| `CHANGELOG.md` | modified | iteration 75 entry |
| `Cargo.toml`, `Cargo.lock` | modified | version `0.1.75` |
| `scripts/verify-static.py` | modified | four checks pin the wildcard list, the `.conf` branch, the export/guard and the visible rejection reason |
| `docs/working/nekotui-rs-iteration-75-working.md` | new | iteration memory |

## Key decisions

- **A wildcard bind is a channel; a specific foreign bind is not** — `ADR-0205`:
  `docs/adr/ADR-0205-a-wildcard-listener-is-a-channel-and-the-acquire-form-draws-its-arm.md`.
- **Each arm of the acquire form draws the rows it uses** — `ADR-0205`.
- **One `wg-quick` grammar in `neko-domain`** — `ADR-0206`:
  `docs/adr/ADR-0206-a-conf-is-an-ordinary-import-and-a-warp-node-can-write-one-back.md`.
- **The import destination rule is enforced by the backend, and the preview survives a refusal** —
  `ADR-0206`.
- **Export is a projection of the self-contained node, not a second file format** — `ADR-0206`.
- **A `vpn://` export with no client `last_config` is refused, not guessed at** — `ADR-0206`.
- **No real configuration data is used in fixtures.** Every new test builds a structurally compatible
  profile with placeholder keys, documentation addresses (`192.0.2.0/24`, `198.51.100.0/24`,
  `203.0.113.0/24`, `fd00::/8`) and a synthetic `I1` chain. The given files are read only in
  throwaway verification and are not committed.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo fmt --all -- --check` | passed | clean |
| `cargo check --workspace --all-targets` | passed | no errors |
| `cargo test -p neko-domain` | passed | 159 tests, including the moved grammar and the export round trip |
| `cargo test -p neko-import` | passed | 239 + 3 tests, including detection, preview, AWG/Xray containers, Reality fields and the server-only refusal |
| `cargo test -p neko-control --lib` | passed | 181 tests, 1 ignored; destination-rule, `vpn://`-door and single-node-file tests included |
| `cargo test -p neko-tui` | passed | 376 tests; arm-aware cursor, Via-list, details-title and preview-reason tests included |
| `cargo test -p neko-platform` | passed | 138 tests |
| `cargo test -p neko-store` | passed | 53 tests |
| `cargo test --workspace --no-fail-fast` | failed (pre-existing environment) | only the 4 `zapret::lan_relay` tests that bind `127.0.0.2`; the address is not available on this machine |
| `cargo clippy -p neko-domain -p neko-import --all-targets` | passed for new code | no warnings from the new modules; the remaining pedantic findings are in untouched files |
| `python3 scripts/verify-static.py` | passed | 251 passed, 0 failed, 1 warning (generated build caches) |
| throwaway preview of `tmp/WARPv1_36.conf` | passed | one `Wgx` node; the integration test file was deleted after the run |
| throwaway preview of `tmp/amnezia_config.vpn` | passed | one invalid entry naming `amnezia-awg2, amnezia-xray` and "no client configuration" |
| throwaway preview + field check of `tmp/amnezia_config1.vpn` | passed | one VLESS/Reality node; every field equals its own `last_config` |
| throwaway preview + field check of `tmp/amnezia_for_xray2.json` | passed | one VLESS/Reality node; every field equals the source outbound |
| throwaway service preview → apply of both files | passed | one row each in the selected group, no group created, both stored specs are `Vless` |

**Pre-existing errors** (existed before the iteration):
- 4 `zapret::lan_relay` tests cannot bind `127.0.0.2` in this environment.
- `cargo clippy` pedantic findings in files this iteration did not touch (e.g.
  `crates/neko-import/src/protocols/uri.rs`, `crates/neko-tui/src/modal/mod.rs`), and workspace
  manifest warnings about unused fields/dependencies.

**Fixed errors and their regression tests** (each fails or is impossible before the change):
- every shared Primary/AUX channel disappeared from `Via` — `the_selector_lists_the_live_loopback_plan_once`;
- the cursor could land on an inert row — `the_cursor_walks_the_visible_rows_in_both_directions`,
  `the_generate_arm_has_no_path_editor`, `each_arm_draws_only_the_rows_it_uses`;
- a `.conf` fell through to Base64/mixed extraction — `a_wg_quick_file_is_classified_by_its_structure`,
  `an_amneziawg_conf_previews_as_one_wgx_node`;
- an imported WireGuard node could be written into the WARP/zapret group — `a_wgx_draft_is_refused_only_by_the_warp_and_zapret_groups`;
- an AWG server profile was at risk of being imported without its obfuscation — `an_awg_server_profile_is_refused_by_name`;
- a server-only `vpn://` said "no supported last_config" — `a_server_only_export_is_refused_with_the_reason_and_the_containers`;
- an export could stop matching its node — `an_exported_conf_reimports_as_the_same_node`;
- a preview said only `Invalid: 1` — `a_rejected_entry_states_its_reason_and_the_footer_does_not_promise_an_apply`;
- a `.vpn` file in the WARP group's import door said "not a WireGuard configuration" — `an_amnezia_export_is_not_a_wg_quick_file`;
- a one-node file import created a subscription group instead of adding the node to the selected group — `a_one_node_local_file_is_not_a_subscription`.

## Commands

```bash
# build / check
cargo check --workspace --all-targets

# tests
cargo test -p neko-domain -p neko-import
cargo test -p neko-control --lib
cargo test -p neko-tui
cargo test --workspace --no-fail-fast

# static
python3 scripts/verify-static.py
```

**Manual verification:**
1. Start the packaged build (`just package-macos` then `just run-package`) with the intended live
   plan: one Primary and at least one AUX channel, with `_` (LAN sharing) on. Open the WARP group and
   press `a`.
2. On `Via`, press `→`: the row must cycle `—`, `:2080`, every AUX port in the plan, and every running
   zapret exit. There is no `Path` row while `Source` is `Generate`.
3. Press `Enter` on `Source` to switch to `Import`: `Path` appears and `Via` disappears. Tab/arrow
   navigation never lands on the hidden row.
4. Press `Enter` on `Source` again to return, choose a reachable `Via` and create: the registration
   goes through `socks5h://127.0.0.1:<chosen port>`.
5. Import `tmp/WARPv1_36.conf` by typing its path at `p` in an **ordinary** group (or paste its text):
   the preview shows one node and `Enter` inserts it. Repeat with `p` while the WARP group is
   selected: the paste is refused; a direct `apply_import` call is refused by the backend.
6. Press `e` on a `Wgx` row: the title shows `C copy .conf`; press `c`, then `p` in an ordinary group
   and paste: the preview shows the same tunnel and decoy.
7. Import `tmp/amnezia_config.vpn` through `p` in an ordinary group: the preview has one rejected
   entry, and **the window prints its reason** — container names, "no client configuration", "server
   installation profile — no private key, peer key, address or Xray UUID", and what to export
   instead. The footer says "Nothing to import"; `Enter` does not apply an empty preview. Typing the
   same path in the WARP group's `a` → `Import` door is refused by name and points at `p`.
8. Import `tmp/amnezia_config1.vpn` and `tmp/amnezia_for_xray2.json` through `p` in an ordinary
   group: each preview shows one valid node, and `Enter` inserts it **into that group** (no new
   subscription group appears). Both are VLESS + Reality with the same shape; the UUIDs may differ
   because they are two client exports of one server.

## Not done and limitations

None.

## Notes for the next iteration

- Rebuild the package and run the manual steps above on the live plan (one Primary, three AUX, all
  shared). The Via regression is only observable in that shape.
- A **server installation** `vpn://` token (`tmp/amnezia_config.vpn`) still does not become a node:
  it has no `last_config` and no key material, and turning it into one would mean SSH-provisioning a
  peer on the server — a separate feature, not a parser branch. A client export is the input that
  works, as the two files above show.
- Multi-`I` boundary preservation: `WarpDecoy` stores `I1…I5` as one flat chain, so an export writes
  one `I1` line (`ADR-0206` consequences).
- If a future Amnezia export format puts keys somewhere other than `last_config`, the refusal in
  `server_only_amnezia_message` is the one place to extend.
- The `S`/`H` values are written as Cloudflare's defaults because no other profile can be stored. If a
  non-WARP AmneziaWG engine ever lands, the node type needs to carry those fields rather than deriving
  them.
