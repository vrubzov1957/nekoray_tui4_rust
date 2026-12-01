# Working document: iteration 104 — ProtonVPN acquisition, generic WireGuard labelling, `.conf` import

> Document status: complete
> Started: 2026-12-01 · Last updated: 2026-12-01

## 1. Task

| # | Task item | Acceptance criterion (verifiable) | State | Evidence |
|---|---|---|---|---|
| 1 | ProtonVPN acquisition in the existing WARP group | `a` opens one modal whose first row is `Source`; `Source=Proton` creates a temporary guest account, fetches the free catalog, and writes one ordinary `Wg` node into the `warp_label=1` group. No second group. | done | `crates/neko-control/src/proton.rs`, `insert_proton_node`; live check: 116 free servers in 10 countries |
| 2 | Source selector and horizontal Proton form | Source row switches WARP/Proton with Left/Right; WARP form unchanged by default; Proton form uses horizontal selectors `Account`, `Via`, `Country`, `Server`, `Port`; `Enter` on `Account` refreshes an existing account or creates one. | done | `the_source_row_switches_to_proton_and_the_selectors_walk_the_catalogue`, `the_proton_half_is_a_horizontal_catalogue_form` |
| 3 | Proton node naming and limits | Node name `Proton <country> <server> (est. YYYY-MM-DD)`; plan/connection limits live in the panel, read from `/vpn/v2`, never hardcoded; node stores `endpoint_ports=[port]`. | done | `format_proton_node_name`; `ProtonAcquire::acquire` |
| 4 | Proton uses one `via` for account + catalog | The selected `Via` SOCKS port is used for both the account/certificate requests and the catalog request; direct is attempted only when `Via = —`. | done | `ProtonAcquire` passes the same `via` to `create_account`, `refresh_account`, `fetch_catalog`; live run over `2081` |
| 5 | `WGx` is not WARP | A plain/imported/Proton `Wg` node in an ordinary or unified group never gets a WARP-specific connect notice; the text names the WireGuard sidecar. | done | `only_sidecar_backed_kinds_name_a_sidecar`; `needs_sidecar` replaces `is_warp_node`; control/runtime: `WarpSecrets::is_cloudflare` narrows `is_warp_spec`, the WARP probe/colo and the `WarpUnreachable` code to Cloudflare, while another `Wg` node reports "WireGuard node … directly/through the chain" with `SidecarUnreachable` |
| 6 | `.conf` import keeps its port | An imported `[Interface]/[Peer]` file yields `endpoint_ports=[Endpoint port]`; `attempts_for` returns exactly that endpoint; an already-stored non-WARP `Wg` row with an empty port list falls back to its stored `tunnel.port`. | done | `wgconf` parser tests; `secrets_from_spec` fallback tests |
| 7 | `.conf` file import through `I`/file path | `I`/clipboard with a `.conf` path or `[Interface]` text routes to `preview_import(SourceKind::File/Clipboard)`; one file writes one node in the current group, no subscription. | done | `a_copied_conf_is_routed_to_the_importer_not_the_backup_reader` |
| 8 | Tests | Unit tests cover the changes; `cargo test -p neko-domain -p neko-runtime -p neko-control -p neko-tui` passes (or pre-existing failures are separated). | done | domain 228 passed, control 214 passed (1 ignored live), tui 485 passed, workspace all green |
| 9 | Docs/ADR/report | Working doc, iteration report, ADR for the source-aware acquisition model, CHANGELOG entry. | done | `ADR-0260`, `CHANGELOG.md`, `docs/iteration_reports/nekotui-rs-iteration-104-report.md` |
| 10 | Modal follow-up after the live run | Flipping `Source` leaves the cursor on the `Source` row in both directions; an imported `Wg` row is not called WARP by the control layer; a dead peer shows its endpoint and the route (`directly`/`through the chain`) instead of replacing the detail. | done | `the_source_selector_keeps_the_cursor_when_it_flips_either_way`; `an_ordinary_wireguard_server_is_not_cloudflare`; `ensure_sidecar_for` keeps the actor's detail |
| 11 | Delete confirmation names the row | `D` in an ordinary group (and in the WARP group) asks `Delete "<name>"?`, not "Delete cursor server?"; the modal carries the server id so the name shown and the row deleted cannot differ. | done | `ConfirmDelete { server_id }`; `the_delete_prompt_names_the_server` |
| 12 | Random Proton default | Selecting the Proton source and every fresh/updated catalogue pick a random country and a random server inside it, so installations accepting the default do not all land on one free endpoint. Same seed → same pair; empty catalogue stays at zero. | done | `ProtonPanel::randomize`; `a_randomised_selection_is_a_country_and_a_server_inside_it`, `different_seeds_spread_across_the_catalogue` |

## 2. Initial repository state

- Branch and commit at start: `main` at `0bef294` (`fix: make the Windows installer work on real Windows hardware`).
- Uncommitted changes at start (`git status`): clean. There is one unrelated stash entry (`stash@{0}`), not touched.
- Previous contributor: iteration 103 (installers/release). No Proton work in the tree.
- `repo_recon.py`: Rust workspace, 8 crates + 3 binaries; native checks are `cargo fmt --check`, `cargo clippy --workspace --all-targets`, `cargo test --workspace`.
- Research source: `tmp/proton-vpn-generator-research.md` (2293 lines, sanitized; no real keys/IPs).
- The running packaged app PID 7862 and its database are **not** touched.

## 3. Code map

| File / module | Responsibility | What to change | What to verify |
|---|---|---|---|
| `crates/neko-domain/src/proton.rs` (new) | Proton public vocabulary: account summary, server summary, port list, node-name formatter | Create | serde round trip, name golden tests |
| `crates/neko-domain/src/server.rs` | `SourceKind` / `ImportFormat` | Add `Proton` / `ProtonWg`; serde-compatible | old rows parse |
| `crates/neko-domain/src/wgconf.rs` | `.conf` grammar | Set `endpoint_ports` from `Endpoint` for `Wireguard` | parser tests |
| `crates/neko-domain/src/warp_node.rs` | `WgWarpSpec::to_amnezia_wg_conf` | Source-aware DNS/limits for Proton | export test |
| `crates/neko-runtime/src/proton/*` (new) | Guest auth, Ed25519/WG keygen, certificate, catalog, account file store | Create | fixture tests, redaction |
| `crates/neko-control/src/proton.rs` (new) | Acquire/refresh/catalog/node-write orchestration over `via` | Create | control tests |
| `crates/neko-control/src/warp.rs` | `secrets_from_spec`, node writer | Non-WARP port fallback; expose a Proton node write | `warp_slice` tests |
| `crates/neko-control/src/warp/app.rs` | `AppService` Proton methods | Add `proton_*` methods | embedded path |
| `crates/neko-api/src/wire.rs`, `server.rs`, `client.rs` | Wire surface | Add `/v1/proton/*` routes/types/methods | API test |
| `crates/neko-tui/src/state.rs` | `WarpAdd`, `WarpBusy` | Add `source`, `ProtonPanel`, Proton busy variants | render/key tests |
| `crates/neko-tui/src/reducer.rs` | `open_warp_add` | Default `source = Warp` | tests |
| `crates/neko-tui/src/app.rs` | warp intents/hydration, `is_warp_node` | Source-aware intents, neutral sidecar notice, `.conf` routing | tests |
| `crates/neko-tui/src/modal/render/warp.rs` | modal renderer | Source row + Proton top form; shared bottom hidden for Proton | render tests |
| `crates/neko-platform/src/paths.rs` | data paths | Add Proton data/runtime paths | path test |

## 4. Hypotheses and checks

| # | Hypothesis about the cause | How to check | Result | Conclusion |
|---|---|---|---|---|
| H1 | The `.conf` port is lost because the parser leaves `endpoint_ports` empty and `secrets_from_spec` copies only `tunnel.host`. | Read `neko_domain::wgconf::parse_conf` and `neko-control::warp::secrets_from_spec`; add a regression test. | confirmed by code: parser sets `Vec::new()`; `secrets_from_spec` ignores `tunnel.port`. | fix both, WARP-safe |
| H2 | A `Wg` node is called WARP because `is_warp_node` tests `ProtocolKind::Wg | Masque`. | Read `app.rs:1565`; existing test asserts the two kinds. | confirmed. | rename to `needs_sidecar`, neutral text |
| H3 | `I` rejects `.conf` because it is the JSON-backup reader. | Read `Action::ImportJson` → `read_json_import_source`, which requires `.json`. | confirmed. | route `.conf`/`.vpn` to `preview_import` |
| H4 | Proton API direct TLS is blocked in the reference network; `via` is the working transport. | `curl https://vpn-api.proton.me/vpn/v2` direct timed out; research doc measured `via` working. | confirmed. | v1 uses the selected `Via`; direct is best-effort |
| H5 | Proton nodes can reuse the existing Xray WireGuard renderer unchanged. | Research doc §5.5/§7.4.8: WG + AmneziaWG 1.5 via `xray_wg`; no 3.1 fields. | confirmed by measurements. | reuse `WgWarpSpec` |

## 5. Work plan

- [x] Recon + working document
- [x] Step 1 — `.conf` port + `secrets_from_spec` fallback + tests
- [x] Step 2 — `is_warp_node` → `needs_sidecar` + neutral notices + tests
- [x] Step 3 — `I`/file `.conf` routing + test
- [x] Step 4 — domain Proton types + paths
- [x] Step 5 — runtime Proton API/account store/keygen + tests
- [x] Step 6 — control Proton acquire/refresh/catalog/write node + tests
- [x] Step 7 — API routes/client
- [x] Step 8 — TUI source selector + Proton panel + intents + tests
- [x] Step 9 — docs/ADR/CHANGELOG + full checks + report

## 6. Decisions, risks, must-not-break

- **Decision (scope):** v1 is Proton WireGuard/AmneziaWG-1.5 over UDP only. No Stealth, no raw WireGuard TCP, no 3.1 fields. Stealth is recorded in code comments/docs as a future chained sidecar.
- **Decision (transport):** one `Via` SOCKS port is used for both account and catalog requests. Direct is attempted only when `Via = —`; in a hostile network the user is expected to pick an applied node. The fake-SNI bootstrap sidecar from the research doc is a follow-up, not this iteration.
- **Decision (UI):** Proton does not use the WARP endpoint scanner. It uses horizontal `Country`/`Server`/`Port` selectors over the official catalog; `Create` writes the selected `EntryIP:port`. This keeps the unified modal small and avoids a handshake storm.
- **Decision (group):** both sources write to the existing `warp_label=1` group; no new group/subscription. Proton rows are ordinary `Wg` rows with `source.kind=proton`.
- **Decision (WARP is a service, not a protocol):** `Wg` is the transport; Cloudflare WARP is identified by its peer key or a registration identity (`WarpSecrets::is_cloudflare`). Only that identity gets the WARP probe/colo machinery, the `WarpUnreachable` code and WARP wording; a Proton or imported server profile is an ordinary WireGuard sidecar with the generic `SidecarUnreachable` verdict. The internal `SidecarJob::Warp` name is historical: it means "Xray WireGuard/MASQUE sidecar", not "Cloudflare".
- **Decision (random Proton default):** the Proton selector starts on a random country and a random server inside it, and re-draws after a catalogue fetch/refresh. The panel stores indices and takes a seed (`ProtonPanel::randomize`), so the choice is testable and an explicit arrow key still overrides it. Random uniform over the free catalogue is enough for the load concern; no score weighting is invented.
- **Decision (account refresh):** `Enter` on `Account` refreshes an existing guest account (plan + certificate when expiring) and falls back to a fresh guest account on auth failure; with no account it creates one. No background loop.
- **Risk:** Proton guest API is an external, undocumented Android flow; client version constants may age. Keep them in one module with provenance and a test.
- **Risk:** the provider may require CAPTCHA. The error must name human verification and never loop.
- **Must not break:** WARP form/keys, WARP group identity, `warp_label`, the existing WARP scan, running PID 7862/DB, `tmp/ProtonVPN_Countries` must not be committed.

## 7. Open questions

- Question: Should Proton support `.conf` import inside the `a` modal? → cautious option: the generic `.conf` import fix (task 7) is the v1 path; a dedicated `[i]` row is left for a follow-up unless time permits.
- Question: Is the full fake-SNI API bootstrap required for v1? → cautious option: no; `Via` is the measured working transport and is what the user asked for. Document the sidecar as the future direct path.

## 8. Verification log

| Date and time | Command | Result | Notes |
|---|---|---|---|
| 2026-12-01 | `git status --short` | passed | clean at start |
| 2026-12-01 | `curl https://vpn-api.proton.me/vpn/v2` | failed (timeout) | direct TLS is blocked on this reference network; `via` is required |
| 2026-12-01 | `lsof -iTCP -sTCP:LISTEN` | passed | WARP sidecar `127.0.0.1:62972`, chain SOCKS `2081` available for live checks |
| 2026-12-01 | `NEKOTUI_PROTON_LIVE=1 NEKOTUI_PROTON_VIA=2081 cargo test -p neko-runtime --test proton_live -- --ignored` | passed | 116 free servers in 10 countries; plan `free`, `max_connect 2` |
| 2026-12-01 | `cargo test --workspace` | passed | every package green, no new ignored test |
| 2026-12-01 | `cargo fmt --all -- --check` | passed | |
| 2026-12-01 | `cargo clippy --workspace --all-targets` | passed, warnings only | no warning in the new Proton files; remaining findings are pre-existing |
| 2026-12-01 | `git status --short` | checked | no `tmp/ProtonVPN_Countries`; running app PID 7862 and its DB untouched |

## 9. Step log

- 2026-12-01 — Recon complete: WARP acquisition (`WarpAcquire`, `WarpAdd`, `warp_*` API) mapped; Proton research read; scope narrowed to UDP-only, no scanner, one `via`, horizontal selectors. Next: bug fixes (port, label, `.conf` import) then Proton runtime/control/API/TUI.
- 2026-12-01 — `.conf` port preserved in the parser; non-WARP `secrets_from_spec` fallback; WARP probe unchanged.
- 2026-12-01 — `is_warp_node` replaced by `needs_sidecar` + `sidecar_engine_word`; connect notices now name the engine, never the provider.
- 2026-12-01 — `I` routes `.conf` paths and `[Interface]` text to `preview_import`; JSON backups still go to the restore door.
- 2026-12-01 — Domain `proton.rs` (constants, summaries, `format_proton_node_name`, `format_unix_date`); `SourceKind::Proton` / `ImportFormat::ProtonWg`; source-aware export.
- 2026-12-01 — Runtime `proton/` (keys, 0600 account store, API, acquire/refresh/catalog); live check over `2081`.
- 2026-12-01 — Control `ProtonAcquire` and `insert_proton_node`; API `/v1/proton/*`; TUI source selector + Proton panel + intents + render.
- 2026-12-01 — Quality pass: port-selector test now proves cycling; added Proton render and transition tests; docs/ADR/report written.
