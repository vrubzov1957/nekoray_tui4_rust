# Iteration 104 report: ProtonVPN joins the acquisition panel

**Project:** NekoTUI (Rust/ratatui) · **Date:** 2026-12-01 · **Working document:**
`docs/working/nekotui-rs-iteration-104-working.md`

## Status

**SUCCESS, with one documented environment limitation (the direct Proton API is blocked on the
reference network) and two deliberate follow-ups (Stealth transports and the fake-SNI bootstrap)**

The `a` modal on the WARP group now answers two sources. `WARP` is still the default and the form is
unchanged; `ProtonVPN (free)` creates one guest account, fetches the official free catalogue, and
writes the selected server as an ordinary WireGuard node in the same `warp_label=1` group. No group,
subscription or table was added. The node reuses the existing `xray_wg` sidecar, the `wgconf`
grammar and the group writer; only the provider-specific account/catalogue path is new.

Alongside the feature, three defects that the research exposed are fixed: a `Wg` row is no longer
called WARP in a connect notice, an imported `.conf` keeps its `Endpoint` port, and `I` imports a
`.conf` path instead of sending it to the JSON-backup reader.

## What was done

1. **One modal, two sources — done.** `Source` is the panel's first row and defaults to `WARP`;
   `←`/`→` or `[`/`]` switch to `ProtonVPN (free)` without closing the panel. The Proton half is a
   horizontal form (`Account`, `Via`, `Country`, `Server`, `Port`, `Create node`) over the official
   catalogue. It has no endpoint scanner, because the catalogue is the authoritative entry list.
   `ADR-0260`.
2. **Account and catalogue — done.** `Enter` on `Account` creates a guest account when none exists
   and refreshes the existing one otherwise, then fetches the catalogue. The account is one `0600`
   file; the seed, tokens and certificate never enter the database or a log. A CAPTCHA
   (`9001`/`12087`) is `ProtonHumanVerification`, a terminal state that is shown and never retried.
3. **One `Via` for both requests — done.** The selected SOCKS port is used with `socks5h` for the
   account/certificate and the catalogue; direct is attempted only when `Via = —`. On the reference
   network direct TLS to `vpn-api.proton.me` times out, so the `Via` path is the supported one and
   the transport error names the selector rather than blaming the provider.
4. **Provenance, not a second group — done.** Proton rows store `SourceKind::Proton` /
   `ImportFormat::ProtonWg` and land in `warp_label=1`. The name is
   `Proton <country> <server> (est. YYYY-MM-DD)`; plan and connection limits live in the panel. The
   export is Proton's recipe (`/32`, `10.2.0.1`, no `S`/`H`, `AllowedIPs=0.0.0.0/0`), not WARP's.
5. **A `Wg` row stops calling itself WARP — done.** `is_warp_node` became `needs_sidecar`, and the
   notice names the engine (`WireGuard`, `MASQUE`, `AmneziaWG`, `mieru`). The predicate is now about
   the prerequisite, not about a provider.
6. **An imported `.conf` keeps its port — done.** The parser writes `Endpoint`'s port into
   `endpoint_ports`; `secrets_from_spec` recovers `tunnel.port` for an older non-WARP row with an
   empty list. WARP's multi-port probe is unchanged by construction (the fallback excludes
   `WARP_PEER_PUBLIC_KEY`).
7. **`I` imports a `.conf` — done.** A `.conf`/`.vpn` path or `[Interface]` text goes to
   `preview_import` (`File`/`Clipboard`); JSON still goes to the backup reader. One file is one node
   in the current group, with no subscription.
8. **Version — done.** The workspace version moved `0.1.103` → `0.1.104`, and `Cargo.lock` follows.

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-domain/src/proton.rs` | new | Proton constants, account/server/catalogue summaries, `format_proton_node_name`, `format_unix_date` |
| `crates/neko-domain/src/server.rs` | modified | `SourceKind::Proton`, `ImportFormat::ProtonWg` |
| `crates/neko-domain/src/warp_node.rs` | modified | source-aware export; Proton's own `wg-quick` recipe |
| `crates/neko-domain/src/wgconf.rs` | modified | `endpoint_ports` from the file's `Endpoint` |
| `crates/neko-domain/src/error.rs` | modified | `ProtonHumanVerification` |
| `crates/neko-runtime/src/proton/keys.rs` | new | Ed25519 SPKI + clamped `SHA-512(seed)` WireGuard key |
| `crates/neko-runtime/src/proton/account.rs` | new | `0600` account file, redacted `Debug`, certificate refresh rule |
| `crates/neko-runtime/src/proton/api.rs` | new | guest auth, `/vpn/v2`, `/vpn/v1/logicals`, `/vpn/v1/certificate`, CAPTCHA mapping |
| `crates/neko-runtime/src/proton/mod.rs` | new | `create_account`, `refresh_account`, `fetch_catalog` |
| `crates/neko-runtime/tests/proton_live.rs` | new | ignored live check, opt-in with `NEKOTUI_PROTON_LIVE=1` |
| `crates/neko-control/src/proton.rs` | new | acquire/cache decisions, catalogue row to node, status |
| `crates/neko-control/src/warp.rs` | modified | `insert_proton_node`, non-WARP port fallback |
| `crates/neko-api/src/{wire,server,client}.rs` | modified | `/v1/proton/status`, `/v1/proton/acquire`, `/v1/proton/node` |
| `crates/neko-platform/src/paths.rs` | modified | Proton data, account and catalogue paths |
| `crates/neko-tui/src/state.rs` | modified | `AcquisitionSource`, boxed `ProtonPanel`, Proton busy states |
| `crates/neko-tui/src/app.rs` | modified | Proton intents/keys/hydration, `needs_sidecar`, `.conf` routing, transition arms split out |
| `crates/neko-tui/src/modal/render/warp.rs` | modified | Source row, `render_proton`, shared footer |
| `crates/neko-tui/src/reducer.rs` | modified | the modal opens on `Source = WARP` |
| `crates/neko-tui/src/{app/warp_panel_key_tests.rs, app/warp_transition_tests.rs, modal/warp_add_render_tests.rs}` | modified | Proton key, transition and render coverage |
| `Cargo.toml`, `Cargo.lock` | modified | `0.1.104`, `ed25519-dalek` |
| `CHANGELOG.md` | modified | iteration 104 entry |
| `docs/adr/ADR-0260-one-acquisition-modal-two-sources.md` | new | the source-aware acquisition decision |
| `docs/working/nekotui-rs-iteration-104-working.md` | new | iteration memory, hypotheses, verification |

## Key decisions

- **The source chooses the form; the group chooses the home** — `ADR-0260`. Proton rows are ordinary
  group rows with stored provenance, so connect, export and delete need no provider branch.
- **Reuse only the provider-neutral mechanisms.** The sidecar bridge, the `xray_wg` renderer, the
  `wgconf` grammar and the group writer are shared. The Cloudflare endpoint scanner is not: its
  addresses and its `warp=on` probe answer for a different provider.
- **The catalogue is one row per logical server.** The API lists ~600 physical addresses for 116
  logical servers; a physical-row panel would be a list of addresses, not servers. The first online
  physical entry address becomes the endpoint.
- **The node name carries one fact.** Plan and connection limits are identical for every node made
  from one account, so they stay in the panel; the row carries only the country, the server and the
  certificate's expiry.
- **`needs_sidecar` replaces `is_warp_node`.** The notice's job is "a process must start", and WARP
  is a provider, not the engine.
- **A CAPTCHA is terminal.** Retrying a human check is the one loop that can turn a refused guest
  into a refused IP.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo test --workspace` | passed | every package green; the only ignored tests are the pre-existing live ones |
| `cargo test -p neko-tui warp_panel_key_tests` | 6 passed | source switch, country/server/port cycling, Create without an account |
| `cargo test -p neko-tui warp_transition_tests` | 7 passed | Proton acquire fills the panel; Proton node closes it and asks for a re-read |
| `cargo test -p neko-tui warp_add_render_tests` | 10 passed | WARP forms unchanged; Proton form draws the catalogue rows and hides the endpoint half |
| `NEKOTUI_PROTON_LIVE=1 NEKOTUI_PROTON_VIA=2081 cargo test -p neko-runtime --test proton_live -- --ignored` | passed | `116 free servers in 10 countries, plan free max_connect 2` |
| `cargo fmt --all -- --check` | passed | |
| `cargo clippy --workspace --all-targets` | passed, warnings only | no new warning in the touched code; the remaining findings are pre-existing |
| `python3 scripts/verify-static.py` | 308 passed, 0 failed, 1 warned | database/structure invariants unchanged |
| `python3 scripts/check_structure.py` | 0 errors, 50 warnings | same count as the start commit after splitting the Proton transition arms |
| `git status --short` | checked | no `tmp/ProtonVPN_Countries`; running PID 7862 and its DB untouched |

**Environment limitation.** Direct `https://vpn-api.proton.me` is blocked on the reference network
(TLS timeout). The live check therefore went through the existing chain SOCKS port `2081`; the
product code sends the same request through the selected `Via`. No credential, seed, certificate or
account file is included in this report or in the repository.

## Commands

```bash
# build and test
cargo build --workspace
cargo test --workspace

# checks
cargo fmt --all -- --check
cargo clippy --workspace --all-targets
python3 scripts/verify-static.py
python3 scripts/check_structure.py

# opt-in live Proton check (needs a working Via SOCKS port)
NEKOTUI_PROTON_LIVE=1 NEKOTUI_PROTON_VIA=2081 \
  cargo test -p neko-runtime --test proton_live -- --ignored --nocapture
```

**Manual verification:**

1. `a` on the WARP group opens with `Source = WARP`; the WARP form is unchanged.
2. `→` on `Source` switches to `ProtonVPN (free)`; `Enter` on `Account` creates the guest account and
   fills `Country`, `Server` and the catalogue line.
3. `←`/`→` on `Country`/`Server`/`Port` selects a free server; `Enter` on `Create node` closes the
   panel and adds a `Proton <country> <server> (est. …)` row to the WARP group.
4. Connecting that row starts the WireGuard sidecar; `curl -x socks5h://127.0.0.1:2080 https://example.com/`
   answers through the node (when the selected server answers the network).
5. `I` with a copied `.conf` path imports one node with the file's endpoint port.

## Follow-up after the live run

The packaged app was exercised with two real Proton `.conf` files and the `a` modal:

- `US_114.conf` was imported into `Default` but did not connect: its endpoint (`<proton endpoint>:51820`)
  answers nothing from this machine directly, while `NL_69.conf` connects directly and the same US
  profile connects through the applied chain. The endpoint is the limitation, not the import.
- The failure exposed a real wording/verdict bug: every `Wg` row went through the WARP start and its
  error said "the WARP node … did not reach the tunnel", with the useful `variants tried` detail
  replaced by a wrapper sentence. The row was also marked `error` instead of `unavailable`.
- Flipping `Source` moved the cursor to `Account`/`Device` instead of leaving it on the selector.

Both are now fixed and tested:

- `WarpSecrets::is_cloudflare` separates Cloudflare's peer key/registration from Proton and imported
  servers. Only Cloudflare gets the `warp=on` probe, the colo observation and `WarpUnreachable`; the
  others keep the generic `SidecarUnreachable` and the message names the endpoint and the route.
- `is_warp_spec` (the colo/`svc` gate) now asks the same identity question.
- A WireGuard profile never resolves the MASQUE SNI list, so an invalid SNI setting cannot block a
  plain/Proton node.
- `ensure_sidecar_for` appends its context to the actor's detail instead of overwriting it.
- The `Source` row keeps the cursor in both halves and both directions.
- The delete confirmation names the row (`Delete "US_114"?`) instead of saying "Delete cursor
  server?"; the modal carries the server id, so the name shown and the row removed are the same.
- The Proton selector no longer opens on the first country/server: selecting the source and every
  catalogue fetch/refresh draw a random country and a random server inside it, so the free tier's
  default is spread rather than pointed at one endpoint.

## Not done and limitations

- **No Proton Stealth transports** (WireGuard over TCP/TLS, Smart/Stealth). v1 is UDP WireGuard with
  AmneziaWG 1.5 as measured; the research's 3.1 fields are deliberately absent.
- **No fake-SNI bootstrap for the API.** A blocked network needs a `Via`; the direct path is
  best-effort. This is the documented follow-up for a future iteration.
- **No dedicated `Proton → Import .conf` row.** The generic `.conf` importer (now fixed) covers the
  case; a Proton-labelled import can be added without changing the model.
- **No background refresh.** The account/catalogue is read when the panel opens and refreshed when
  `Account` is activated; there is no timer or scheduler.
- **The official guest flow is undocumented.** The Android client string and challenge frame can age;
  they live in one constant block with provenance, and the first failure will be an API refusal.

## Notes for the next iteration

- Stealth is additive to the same node: it changes the transport the sidecar uses, not the account or
  the catalogue. Keep it out of the WireGuard path until measured.
- The direct API path can be revisited with a chained fake-SNI sidecar; it must not replace the `Via`
  path, only join it.
- `ProtonAccountStore` mirrors the WARP account file's atomics and `0600` mode; a future "forget this
  account" action can reuse its `remove`.
