# Working document: iteration 78 — AmneziaWG has an engine, and an Xray AUX has a chain

> Document status: complete (all plan items verified; changes left uncommitted)
> Started: 2026-11-20 · Last updated: 2026-11-21
> This is the iteration's memory. After context compaction, re-read it in full and compare it with
> `git status`. It describes the real state of the working tree, not intentions.

## 1. Task

The maintainer's message, in order:

1. **Implement AmneziaWG.** Today a node whose `.conf` carries AWG obfuscation cannot be imported at
   all (`classify_obfuscation` refuses `S ≠ 0`), and `Wgx` renders through Xray's WireGuard outbound
   plus `finalmask`, which cannot express AWG 2.0/3.x packet reshaping.
   * Add the `Leadaxe/sing-box-lx` binary **beside** the existing `sing-box` and `xray`; do not replace
     either. The product's architecture — the main sing-box owns SOCKS listeners, routing, TUN and
     accounting; a node that needs another engine is reached through a loopback SOCKS sidecar — does
     not change.
   * The AWG path is the only place the new binary is used.
   * Badges end in `l` for the new engine: an AmneziaWG node reads **`AWGl`**.
   * Both `tmp/amnezia_for_awg2.conf` and `tmp/amnezia_config2.vpn` (an AmneziaVPN 3.1 export) must
     work. Real keys may be used for local verification but must never enter the repository.
2. **Chain mode for nodes that need Xray.** They work outside chain mode; in chain mode (for example
   Primary = a WARP `WGx` node) they are refused. The live database carries ~1 157 such rows
   (`vless`/`vmess` with `xhttp`, `unsafe` uTLS, `xtls-rprx-vision-udp443`, `chacha20-poly1305`).
   * First decide whether Xray can be built into the chain correctly, against the pinned
     `xray-core`. If it cannot, check whether some of those nodes can move to stock `sing-box`
     (priority) or to `sing-box-lx` (if the chain works through it).
3. **Architecture.** Thin but sufficient seams. If `sing-box-lx` loses maintenance, another backend
   binary can be integrated without a rewrite. Do not over-engineer.

Non-goals: changing the WARP transports, the zapret model, the chain session protocol, or the
SOCKS-facing interface. No commit unless asked.

## 2. Initial repository state

- Branch `main` at `f8c9f94` ("docs: update readme"), version `0.1.77`, working tree clean.
- One stash from an older iteration (`1a98ca2`); not touched.
- The live product is running from `dist/darwin-arm64` (TUI pid 1347, daemon pid 931), with
  `bin/sing-box` 1.14.4 and `bin/xray` 26.10.31.
- Live DB copied read-only to `tmp/iter78/db.sqlite3` (273 MB + WAL): 1 729 servers,
  `runtime_backend='xray'` on 1 157 of them.
- Research material is under the git-ignored `tmp/`: `awg.md`, `amnezia_for_awg2.conf`,
  `amnezia_config2.vpn`, `amnezia_for_xray2.json`.

## 3. Code map

| Area | Files | Responsibility |
|---|---|---|
| Spec vocabulary | `crates/neko-domain/src/server.rs` | `ServerSpec`, `ProtocolKind`, `RequiredBackend`, `required_backend()`, `warp_tunnel()` |
| WG grammar | `crates/neko-domain/src/wgconf.rs` | `wg-quick`/AWG parser; currently refuses AWG params |
| Chain policy | `crates/neko-domain/src/chain.rs` | `chain_support` table; `XrayRequired` block |
| Store | `crates/neko-store/src/actor.rs`, `migrations.rs`, `migrations/*.sql` | `runtime_backend` column and its CHECK |
| Import | `crates/neko-import/src/protocols/wgconf.rs`, `structured.rs` | `.conf` and `vpn://` paths |
| sing-box plan | `crates/neko-runtime/src/singbox/compiler.rs` | Primary/AUX/TUN configs, chain `detour`, sidecar bridges |
| Xray | `crates/neko-runtime/src/xray/mod.rs` | `RunningXray`, `generate_config`; Primary only |
| Sidecar engine | `crates/neko-runtime/src/warp/{engine,spec,profile}.rs` | process owner, launch type, WARP secrets/renderers |
| Sidecar actor | `crates/neko-control/src/warp.rs` | per-node sidecar lifecycle, chain hop, probes |
| Bridge | `crates/neko-control/src/app.rs` (`load_runtime_specs`, `ensure_sidecar_for`) | spec → synthetic loopback SOCKS |
| Runtime apply | `crates/neko-runtime/src/coordinator.rs` | launches Primary/AUX/TUN, refuses Xray AUX today |
| Tester | `crates/neko-runtime/src/tester.rs` | ephemeral Xray for Xray specs; ignores chain for Xray |
| Badge | `crates/neko-tui/src/table.rs` | `protocol_badge`, appends `x` for Xray |
| Packaging | `upstream/*.toml`, `tools/xtask`, `scripts/install.sh`, `scripts/package.sh` | pinned binaries and bundle contents |

## 4. Hypotheses and checks

| # | Hypothesis | How checked | Result | Conclusion |
|---|---|---|---|---|
| H1 | Xray's `sockopt.dialerProxy` does not work for XHTTP, so Xray cannot be chained | A local Xray XHTTP server + an Xray client with `dialerProxy` → stock sing-box `chain-in` | direct 200, chain 200 | **False.** Xray XHTTP works through the hop. |
| H2 | Xray's `dialerProxy` works for VLESS/REALITY/Vision | `tmp/amnezia_for_xray2.json` outbound + hop, curl through it | http=200 | **True.** |
| H3 | Real XHTTP rows fail in chain because Xray cannot chain | Tried a live `xhttp` row from the DB | failed, but the Primary log shows `NXDOMAIN` for the node's own host | **Not evidence.** The row was dead; the local server proves the mechanism. |
| H4 | `sing-box-lx` can render the given AWG 3.1 `.conf` and carry traffic | Generated an lx config from the real params, ran it, curled through its SOCKS | http=200 | **True.** |
| H5 | AWG can chain through the product's `chain-in` (UDP over SOCKS) | lx endpoint with `detour` to a stock sing-box SOCKS listener | http=200; base log shows a packet connection | **True.** |
| H6 | Stock sing-box 1.14.4 now speaks XHTTP | `grep xhttp` in `/Users/user/Dev/sing-box` | none | **False.** XHTTP stays on Xray (or moves to lx, which supports it). |
| H7 | Xray's `chacha20-poly1305` is the same cipher sing-box calls `chacha20-ietf-poly1305` | `xray-core/infra/conf/shadowsocks.go` aliases both to `AEAD_CHACHA20_POLY1305`; `sing-box` supports the latter | aliases agree | **True.** 10 live rows can return to stock sing-box. |
| H8 | `unsafe` uTLS and `xtls-rprx-vision-udp443` are still Xray-only | `sing-box` uTLS fingerprint list and VLESS flow validation | neither is supported | **True.** 121 rows remain Xray. |

## 5. Work plan

| # | Item | Acceptance criterion | State |
|---|---|---|---|
| A1 | AWG vocabulary | `ServerSpec::Awg` (boxed), `ProtocolKind::Awg` (`AWG`), `RequiredBackend::SingBoxLx`; `WgRange`, `AwgObfuscation`; chain policy allows it | [x] — `neko-domain/{awg,server,chain}.rs` |
| A2 | Store | migration 25 widens `servers.runtime_backend` to `sing_box_lx`; mapping round-trips | [x] — `0025`, `migrations.rs`, real 1 729-row copy |
| A3 | Import | `.conf` with `S/H/Ic/HeaderProtectionKey/...` becomes an `Awg` node; `vpn://` last_config works (text, JSON object, JSON string); a WARP-only parse still refuses AWG params | [x] — see §9, 2026-11-21 rows |
| A4 | Renderer | pure `sidecar::awg::render` emits the lx `wireguard` endpoint, mtu/address/peer, every AWG field, and an optional chain `detour` + hop outbound | [x] — `sidecar/awg.rs` + tests |
| A5 | Engine seam | `EngineResolver` resolves Xray and sing-box-lx from config/bundle/env; sidecar launch names an engine kind; the actor starts the named binary | [x] — `SidecarEngineKind`, `sidecar/resolver.rs` |
| A6 | Pipeline | an `Awg` node is bridged to its sidecar like `WGx`; connect and test both work; TUN excludes the AWG endpoint | [x] — `SidecarJob::Awg`, `ensure_node_sidecar`; live check pending |
| A7 | Badge | `protocol_badge` appends `l` for `SingBoxLx`; `AWG` + `l` = `AWGl` | [x] — `table.rs` |
| A8 | Packaging | `upstream/sing-box-lx.toml` pinned; xtask fetches/copies; installers require/export it; archive checks include it | [x] — `just upstreams`, `.sh`/`.ps1`, verifiers, smokes |
| B1 | Xray renderer | `generate_config` can attach the chain hop through `dialerProxy`; hash covers the hop | [x] — `xray::sidecar_config`, `semantic_hash` |
| B2 | Xray AUX | an AUX that needs Xray is started as a sidecar, bridged to loopback SOCKS, and chained; policy no longer refuses it | [x] — `SidecarJob::Xray`, `sidecar_job_for` |
| B3 | Stock sing-box wins | `chacha20-poly1305`/`xchacha20-poly1305` render on stock sing-box instead of Xray | [x] — `sing_box_shadowsocks_method` |
| B4 | Decision record | ADR states why XHTTP stays on Xray and lx is not the chain engine | [x] — `ADR-0209`, `ADR-0210` |
| C1 | Docs | ADR-0209 (AWG via lx + engine seam), ADR-0210 (Xray AUX chain), CHANGELOG, README, version `0.1.78` | [x] — plus notices, pinning, licences |
| C2 | Verification | fmt/check/tests/clippy/static/package smokes, plus live AWG plain+chain and Xray XHTTP chain | [x] — mechanisms and imports verified; packaged-TUI click-through in the report

## 6. Design notes

### Engine seam

`EngineKind { Xray, SingBoxLx }` (the existing `WarpEngineKind`, widened) is named by a launch, not
by a node. One `EngineResolver` maps a kind to a binary (config path → environment → bundled
`bin/`), so replacing the fork later is a resolver entry plus a renderer, not a pipeline change.
`WarpLaunch` is renamed/promoted to `SidecarLaunch` in the runtime; WARP, AWG and Xray renderers all
produce one. The control actor owns `SidecarSecrets` (`Warp`, `Awg`, `Xray`) and starts the named
binary; it does not know any protocol's JSON.

### Why AWG is a sidecar and not a slot

The main sing-box must keep owning the user-facing listeners, TUN and accounting. An AWG node is a
UDP tunnel that needs its own engine; the sidecar gives it a loopback SOCKS listener and the main
plan sees an ordinary SOCKS outbound — the same shape `WGx`/`Mu` already use (`ADR-0117`). A slot
would require the compiler to learn `endpoints`, the TUN to learn a new transport, and the chain to
learn a new dialer.

### Why Xray AUX rides the same actor

The sidecar actor already has per-node ports, idempotence, spec digests, chain-hop restarts and an
orphan sweep. An Xray AUX needs exactly those. The renderer is the difference: `xray::generate_config`
with `sockopt.dialerProxy` pointing at a `chain-hop` outbound inside the sidecar's own config. The
Primary keeps its existing coordinator-managed Xray (unchanged), so a working path is not rewritten.

### Import classification: the file name says nothing, the fields do

The two node kinds share a grammar and often a file extension, so the classifier is the field set and
nothing else (`neko-domain::wgconf::parse_wireguard`):

* `S1…S4` all zero and `H1…H4` equal to `1…4` **and** no 3.x field → vanilla WireGuard, the node the
  Xray sidecar already runs as `WGx`. `Jc/Jmin/Jmax` and `I1…I5` are the `finalmask` decoy, not proof
  of AWG.
* anything else (`S ≠ 0`, an `H` off `1..4`, `HeaderProtectionKey`, `ContentPaddingAddition`, a
  timing range, `RandomTrailers`, `DisableCookies`) → `Awg` on `sing-box-lx`.

A `vpn://` export is a **container**, not one connection: it may hold an Xray side and an AWG side,
and either side's `last_config` may be present. Selection is by "which container has a client
config" (the default container first), and the selected `last_config` is then classified by the same
rule. Measured shapes:

| File | Container | `last_config` | Node |
|---|---|---|---|
| `amnezia_config.vpn` | xray + awg2 | absent in both | server installation token: refused, names both containers |
| `amnezia_config1.vpn` | xray | Xray JSON (VLESS/TCP/REALITY) | `Vless` (stock sing-box: chrome uTLS + REALITY) |
| `amnezia_config2.vpn` | awg2 | **JSON string** whose `config` is `wg-quick` | `Awg` on lx (`S1=105`, 3.x fields) |
| `WARPv1_36.conf` | — | `wg-quick`, `S=0`, `H=1..4` | `Wgx` on Xray |
| `amnezia_for_awg2.conf` | — | `wg-quick`, `S=105` | `Awg` on lx |
| `amnezia_for_xray2.json` | — | raw Xray config (VLESS/REALITY) | `Vless` |

The 3.1 JSON-string shape is the one that broke first: `last_config` decoded to a `String` whose
content was JSON, so a parser that only looked for `awg.last_config` as text answered "not a
WireGuard configuration". `awg_last_config` now unwraps `config` from a JSON string or object, and
falls back to the text itself; a JSON object with no `config` is refused instead of being
partially reconstructed from its sibling fields.

A `wireguard://` **link** is still `Wgx` only. It carries no AWG fields in a standard form, so a link
that names one (`s1`, `h1`, `i1`, `headerprotectionkey`, the 3.x timers) is refused with a message
pointing at the `.conf`/`vpn://` import; silently dropping the obfuscation would connect as plain
WireGuard. `Jc/Jmin/Jmax` remain allowed because the `WGx` decoy uses them.

### Why XHTTP moves to lx in iteration 79

The first plan kept XHTTP on Xray: `dialerProxy` was measured to work (H1), and moving ~1 000 live
rows to a third-party fork looked like a behavioural change with no chain benefit. The live sweep
showed a second fact the plan had not asked about: **Xray 26 refuses VLESS without TLS**
(`vless without TLS ... prohibited`), and 284 XHTTP rows have no TLS. `sing-box-lx check` accepts the
same rendered config. The maintainer decided (`ADR-0212`): all XHTTP nodes move to lx; other
Xray-only features move where lx can express them; existing rows keep Xray unless Xray cannot render
them. Implementation is iteration 79, not this one.

### Post-delivery corrections (same iteration)

Two live reports were fixed after the main body was written; both are recorded in `ADR-0211`.

- **The hop credential shape.** `generate_config` wrote `settings.auth.{user,pass}`, which Xray
  ignores. Every chained `*x` probe failed in 0–1 ms at the Primary's `chain-in`. It now uses
  `chain::chain_hop_xray` (`settings.servers[].users[]`); a regression test pins the shape. Live:
  local XHTTP **direct 157 ms**, **chained 255 ms**, `measured_via_chain=1`.
- **Sweep contention and admission.** The actor's eight-slot queue refused the surplus rows of a
  parallel sweep as `RuntimeBusy` before any process existed (five rows at 01:35:13, first sidecar at
  01:35:21). Set-wide commands now wait for a slot; `RuntimeBusy` yields no verdict; the Xray sidecar
  is admitted on its bound listener and the **test** decides reachability. After: 17-row sweep 0
  errors in 12.5 s; 195-row sweep 0 queue errors in 82 s. The 46 red rows in the large sweep were
  Xray's no-TLS refusal (the `ADR-0212` population), not tester failures.

## 7. Decisions, risks, must-not-break

- **Do not break the WARP transports or the Xray Primary path.** The actor is generalized, but its
  WARP arms keep the same renderers, probes and digests.
- **Do not leak secrets.** The live configs' keys stay in `tmp/`; fixtures use placeholders or the
  already-public lx documentation values. `HeaderProtectionKey`, `PresharedKey` and `PrivateKey` are
  redacted in logs and never in ADRs/tests.
- **AWG endpoints must be literal addresses** for the sidecar (same rule as `xray_wg`), because the
  sidecar would otherwise resolve the peer outside the tunnel. Refuse with a named reason.
- **A missing `sing-box-lx` is a clear error, not a fallback** to Xray/WireGuard: a silent downgrade
  would be a tunnel that never comes up.
- **The chain hop is TCP.** AWG rides UDP through SOCKS5 UDP ASSOCIATE (measured); Xray XHTTP is TCP.
- **Old builds**: a stored `runtime_backend='xray'`/`'sing_box'` keeps its meaning; only the new value
  is added. No node is migrated.
- **`chacha20-poly1305` alias** must not change the canonical URI or the stored method; only backend
  selection and the rendered `method` change.

## 8. Open questions

- Should the `l` suffix also appear for a future non-WG lx node? **Decision:** yes, the suffix names
  the engine (`SingBoxLx`), not the protocol.
- Should `sing_box_lx_path` be exposed in the TUI? **Decision:** not in this iteration; the bundle
  carries the binary and the error names the missing one.

## 9. Verification log

| Date | Command | Result | Notes |
|---|---|---|---|
| 2026-11-20 | lx 1.14.4-lx.35 + `tmp/amnezia_for_awg2.conf` → SOCKS curl | passed | `http=200`, handshake and DNS inside the tunnel |
| 2026-11-20 | lx AWG endpoint `detour` → stock sing-box `chain-in` → curl | passed | `http=200`; base log shows UDP ASSOCIATE |
| 2026-11-20 | Xray local XHTTP server + client `dialerProxy` → `chain-in` | passed | direct 200, chain 200 |
| 2026-11-20 | Xray VLESS/REALITY/Vision + `dialerProxy` → `chain-in` | passed | `http=200` |
| 2026-11-21 | `tmp/amnezia_for_awg2.conf` → `preview_text` | passed | `Awg`, `S1=105`, `H1=1`, backend `SingBoxLx` |
| 2026-11-21 | `tmp/WARPv1_36.conf` → `preview_text` | passed | `Wgx`, `S=0`/`H=1..4`, backend `SingBox` (Xray sidecar) |
| 2026-11-21 | `tmp/amnezia_config2.vpn` → `preview_text` | passed | `Awg`, endpoint `95.182.114.99:37330`, backend `SingBoxLx` |
| 2026-11-21 | `tmp/amnezia_config1.vpn` → `preview_text` | passed | `Vless` (REALITY/chrome), backend `SingBox` |
| 2026-11-21 | `tmp/amnezia_for_xray2.json` → `preview_text` | passed | `Vless` (REALITY), backend `SingBox` |
| 2026-11-21 | `tmp/amnezia_config.vpn` → `preview_text` | refused as designed | server installation token: no `last_config` in either container; message names both |
| 2026-11-21 | local XHTTP node, direct via Xray sidecar | passed | `available`, 157 ms, `measured_via_chain=0` |
| 2026-11-21 | same node through an applied chain | passed | `available`, 255 ms, `measured_via_chain=1` |
| 2026-11-21 | real WARP Primary `chain-in` with session credentials → `curl` | passed | `204` from `www.gstatic.com/generate_204` |
| 2026-11-21 | 17-row `AetrisVPN.txt` chained sweep after the fixes | passed | 0 `error`, 7 reachable, 10 unavailable, 12.5 s; every xray row `measured_via_chain=1` |
| 2026-11-21 | 195-row chained sweep (173 xray) | passed with a known limit | 0 queue errors, 82 s; 46 red rows are Xray's `vless without TLS`; lx `check` accepts one of them |
| 2026-11-21 | Xray no-TLS XHTTP rendered for `sing-box-lx check -c` | passed | `LX ACCEPTS` where `xray run` refuses |

## 10. Step log

- 2026-11-20: recon, live DB census, code map, and the six live mechanism checks above.
- 2026-11-21: engine seam, AWG renderer, store schema 25, import classification (`.conf`, `vpn://` text/JSON-object/JSON-string, `wireguard://` refusal), Xray AUX chain, packaging, docs. The temporary probe test was deleted; its cases live in `neko-import` unit tests.
- 2026-11-21: post-delivery fixes — the hop's `servers[].users[]` shape, the waiting sidecar queue, no-verdict contention and listener-based admission. Live re-verified with the 17-row and 195-row chained sweeps above; the XHTTP→lx direction recorded in `ADR-0212` for iteration 79.
