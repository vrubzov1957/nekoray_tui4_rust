# Iteration 78 report: AmneziaWG has an engine, and an Xray AUX has a chain

**Project:** nekoray_tui4_rust · **Date:** 2026-11-21 · **Version:** 0.1.78 · **Working document:**
`docs/working/nekotui-rs-iteration-78-working.md`

## Status

**SUCCESS**

AmneziaWG is now a real node kind: a `.conf` or Amnezia `vpn://` export with obfuscation imports as
`ServerSpec::Awg`, stores backend `sing_box_lx`, shows the badge **`AWGl`**, and runs on a third
sidecar binary, `sing-box-lx`, added beside `sing-box` and `xray`. Ordinary WireGuard — the WARP-style
profile with `S = 0` and `H = 1..4` — still imports as `Wgx` and runs on Xray, and a `vpn://` link may
carry either kind: the side with a client `last_config` is selected and then classified by its
fields, never by the container name or extension. The 3.1 export's `last_config` is a JSON string
whose `config` member is the `wg-quick` text; that shape is now unwrapped instead of failing.

Chain mode no longer refuses a node because it needs Xray. The support table reads the two protocols
only, `ChainBlock::XrayRequired` is retired, and an Xray-required AUX runs as a sidecar whose outbound
carries `sockopt.dialerProxy = "chain-hop"` through the Primary's `chain-in`. Shadowsocks
`chacha20-poly1305`/`xchacha20-poly1305` return to stock sing-box via a render-time spelling
projection, with the stored method and canonical URI unchanged.

Two live reports were then fixed inside the same iteration (`ADR-0211`): the chained Xray hop named
its SOCKS credential in a shape Xray ignores, and a parallel test sweep turned the sidecar actor's
queue overflow into per-row red `error`s before any process or probe existed. The hop is now built by
one function, set-wide sidecar commands wait for a queue slot, `RuntimeBusy` produces no row verdict,
and an ordinary node's Xray sidecar is admitted when its listener binds — the **test** decides
reachability. Live after the fixes: a 17-row chained sweep has **0 errors in 12.5 s**, and a local
XHTTP node measures **available through the chain with `measured_via_chain=1`**.

The same sweep found the next engine fact: Xray 26 refuses VLESS without TLS, and 284 XHTTP rows have
no TLS. `sing-box-lx` accepts the same config. The maintainer accepted `ADR-0212`: all XHTTP moves
to lx in iteration 79, under a per-row compatibility rule.

All workspace tests pass except four pre-existing `zapret::lan_relay` tests that cannot bind
`127.0.0.2` on this machine. `cargo fmt`, `cargo check`, both packaging smokes and
`scripts/verify-static.py` pass. No commit was made, because none was requested.

## What was done

1. **AWG is a node kind with its own engine name** — **done**. `ProtocolKind::Awg` (`AWG`),
   `ServerSpec::Awg(Box<AwgSpec>)`, `RequiredBackend::SingBoxLx` and `SidecarEngineKind`
   (`xray`, `sing-box-lx`) are in `neko-domain`. `WgRange`/`AwgObfuscation` keep every `.conf` field
   verbatim, and `AwgSpec::to_awg_conf` can write the text back. Evidence:
   `the_engine_spellings_are_the_stored_ones`, `a_range_is_validated_and_canonicalised`,
   `a_header_protection_key_requires_four_nonce_carriers`,
   `the_rendered_config_and_the_exported_conf_agree_on_the_peer`.
2. **Schema 25 accepts the third backend without converting a row** — **done**.
   `0025_sing_box_lx_backend.sql` rebuilds `servers` with
   `CHECK(runtime_backend IN ('sing_box','xray','sing_box_lx'))`, recreates all three indexes and
   toggles foreign-key enforcement around the transaction (the `0004` pattern). Verified on a copy of
   the real 1 729-row database: rows and `profiles.selected_server_id` unchanged,
   `foreign_key_check` clean, `integrity_check ok`, and `backend_to_db`/`backend_from_db` round-trip
the new name. That copy is the evidence; the migration has no unit test of its own because its
claim is about a real database.
3. **Import tells the two kinds apart by fields** — **done**. `parse_wireguard` returns
   `WgConf::{Wireguard, Amnezia}`: `S = 0` with `H = 1..4` and no 3.x field is vanilla (`Wgx`); any
   `S ≠ 0`, `H` off `1..4`, `HeaderProtectionKey`, padding or timing range is `Awg`. The WARP
   acquisition path (`wgconf::parse`) still refuses an AWG profile by name. Evidence:
   `an_amneziawg_conf_previews_as_one_wgx_node`,
   `an_awg_server_conf_previews_as_an_awg_node_with_its_obfuscation`,
   `the_warp_acquisition_path_still_refuses_awg_parameters`.
4. **A `vpn://` export is a container, and either side may hold the connection** — **done**.
   `awg_last_config` now reads all three live shapes: `wg-quick` text, a JSON object, and a JSON
   string holding that object. The selection prefers the default container that has a client config,
   then the Xray side, then the AWG side. Evidence:
   `a_json_string_last_config_reads_its_config_text_and_imports_as_awg`,
   `an_awg_container_with_a_wireguard_text_last_config_imports_as_awg`,
   `a_json_last_config_without_config_is_refused_rather_than_partly_read`,
   `a_vpn_export_with_a_json_awg_last_config_previews_as_awg_on_lx`,
   `a_vpn_export_with_a_vanilla_wireguard_last_config_previews_as_wgx`,
   `a_vpn_export_with_an_xray_last_config_previews_as_its_outbound`.
5. **A link cannot silently lose obfuscation** — **done**. `wireguard://` remains `Wgx`-only; a link
   naming `s1…s4`, `h1…h4`, `i1…i5`, `headerprotectionkey`, the 3.x timers or the legacy `wnoise*`
   keys is refused with a message that points at the `.conf`/`vpn://` import. `Jc/Jmin/Jmax` stay
   allowed because they are the `WGx` decoy. Evidence:
   `amneziawg_header_parameters_are_refused_in_a_wireguard_link`,
   `amneziawg_noise_is_refused_instead_of_silently_dropped`.
6. **The lx renderer emits the measured shape** — **done**. `sidecar::awg::render` writes a
   `wireguard` endpoint (`system: false`) with mtu, addresses, private key, all obfuscation fields,
   one peer, `allowed_ips` and keepalive, plus a loopback SOCKS inbound and `route.final: direct`.
   In chain mode it adds `detour: chain-hop` and a `socks` outbound to the Primary's `chain-in`.
   Evidence: `the_endpoint_carries_every_awg_field`, `a_chain_hop_lands_on_the_endpoint_detour`,
   `a_named_peer_is_refused_by_name`.
7. **The sidecar layer is generic** — **done**. `SidecarJob` (`Warp`, `Awg`, `Xray`), `render`,
   `process`, `resolver` moved to `neko_runtime::sidecar`; the actor starts the engine the job names
   and keeps its WARP arms, probes and digests. A missing lx binary answers
   `SidecarEngineUnavailable`; a bound-but-silent sidecar answers `SidecarUnreachable`. Neither
   falls back. Evidence: `resolver`, `process` tests; `a_missing_lx_binary_is_a_clear_refusal_and_not_a_fallback`.
8. **An Xray-required AUX chains, and the Primary path is untouched** — **done**.
   `sidecar_job_for` wraps only a non-Primary spec whose `required_backend()` is `Xray`;
   `xray::sidecar_config` is `generate_config` plus one hop outbound and `dialerProxy`;
   `semantic_hash` includes the hop. `ChainBlock::XrayRequired` is never produced. Evidence:
   `a_sidecar_job_names_the_engine_and_the_primary_keeps_its_xray`,
   `a_node_that_needs_xray_is_supported_through_a_chain`,
   `an_xray_only_node_is_measured_through_the_chain`, `the_spec_digest_follows_the_chain_hop`.
9. **Shadowsocks chacha returns to stock sing-box** — **done**. `required_backend()` no longer sends
   those rows to Xray; `sing_box_shadowsocks_method` projects the name to
   `chacha20-ietf-poly1305`/`xchacha20-ietf-poly1305` at render time. Import, storage and canonical
   URI are unchanged. Evidence: `xray_classifier_is_semantic_and_defaults_to_sing_box`, plus
   `shadowsocks_sip003_plugin_maps_to_sing_box_fields` in the compiler.
10. **Packaging carries the third binary everywhere** — **done**. `upstream/sing-box-lx.toml` pins
    `1.14.4-lx.35` for five targets, `xtask sing-box-lx`/`just sing-box-lx` fetch it, `just upstreams`
    is `sing-box xray sing-box-lx`, and `.sh`/`.ps1` installers, run scripts, the archivist, the
    bundle verifier and both smokes require and export `NEKOTUI_SING_BOX_LX`.
11. **Docs and metadata** — **done**. `ADR-0209` (engine, import classification, failures) and
    `ADR-0210` (Xray AUX chain, chacha alias); `THIRD_PARTY_NOTICES`, `docs/upstream-pinning.md`,
    `LICENSES/sing-box-lx.txt`; CHANGELOG, README, version `0.1.78` in `Cargo.toml`/`Cargo.lock`;
    `verify-static.py` asserts the new manifest, pin, member list, renderer, hop, errors and import
    shapes.
12. **The temporary probe was removed and its cases promoted** — **done**.
    `crates/neko-import/tests/iter78_probe.rs` was deleted; the same logic now lives as unit tests in
    `neko-import/src/lib.rs`, `structured.rs` and `protocols/uri.rs`.
13. **The post-delivery chain and tester defects** — **done** (`ADR-0211`). The Xray hop is
    `chain_hop_xray` (`servers[].users[]`, regression test), set-wide sidecar commands wait for a
    queue slot, `RuntimeBusy` yields no row verdict, and the Xray sidecar is admitted on its listener
    so the tester — not the admission step — decides reachability. Evidence:
    `a_chained_xray_sidecar_names_its_hop_credentials_as_servers_users`,
    `a_sweep_larger_than_the_actor_queue_is_queued_not_refused`,
    `a_sidecar_that_never_reached_the_tunnel_is_unavailable_not_error`, plus the live sweeps below.
14. **The XHTTP engine decision is recorded for 79** — **done** (`ADR-0212`). All XHTTP moves to
    `sing-box-lx`; existing rows keep Xray unless Xray cannot render them; badges follow the engine.
    No implementation in this iteration.

## Changed and new files

| Path | Change |
|---|---|
| `crates/neko-domain/src/awg.rs` | new: `WgRange`, `AwgObfuscation`, `AwgSpec`, `.conf` export |
| `crates/neko-domain/src/sidecar.rs` | new: `SidecarEngineKind` |
| `crates/neko-domain/src/{server,chain,error,lib,wgconf}.rs` | `Awg` kind, backend, retired block, import shapes |
| `crates/neko-store/migrations/0025_sing_box_lx_backend.sql` | new: widen `runtime_backend` |
| `crates/neko-store/src/{migrations,actor}.rs` | schema 25 wiring and backend mapping |
| `crates/neko-import/src/protocols/{wgconf,uri}.rs` | AWG parse; link refusal |
| `crates/neko-import/src/{lib,structured,normalize,canonical,export}.rs` | preview tests, `vpn://` shapes, validation, dedupe, no AWG URI |
| `crates/neko-runtime/src/sidecar/{mod,process,resolver,awg}.rs` | new generic layer and AWG renderer |
| `crates/neko-runtime/src/warp/engine.rs` | moved to `sidecar/process.rs` |
| `crates/neko-runtime/src/{xray/mod,singbox/compiler,tester,coordinator,lib}.rs` | hop, alias, AUX measurement |
| `crates/neko-control/src/{warp,app,layer,chain}.rs` | sidecar jobs, AUX bridge, restore; waiting queue and admission verdicts |
| `crates/neko-tui/src/{table,server_details,app}.rs` | `AWGl` badge, detail rows, `.conf` copy |
| `upstream/sing-box-lx.toml` | new: five-target pin |
| `tools/xtask/src/main.rs`, `justfile` | fetch, package, upstream check |
| `scripts/{install,install.ps1,package.ps1,run-package,run-package.ps1,run-dev}.sh/.ps1` | third binary |
| `scripts/{archive-release.py,verify-release-bundle.py,verify-static.py}` | member list and static gates |
| `scripts/{test-install-sh.sh,test-release-packaging.sh}` | smoke coverage |
| `docs/adr/ADR-0209-*.md`, `docs/adr/ADR-0210-*.md` | new decision records; hop addendum |
| `docs/adr/ADR-0211-*.md`, `docs/adr/ADR-0212-*.md` | new: sidecar admission/queue; XHTTP→lx direction |
| `THIRD_PARTY_NOTICES`, `LICENSES/sing-box-lx.txt`, `docs/upstream-pinning.md` | notice, licence note, pin |
| `CHANGELOG.md`, `README.md`, `Cargo.toml`, `Cargo.lock` | iteration entry and `0.1.78` |
| `docs/working/nekotui-rs-iteration-78-working.md` | iteration memory |

## Key decisions

- **A third engine beside the two, not a replacement.** Stock sing-box 1.14.4 has no AWG endpoint
  and Xray's outbound has no field for the obfuscation, so `sing-box-lx` is the only engine that can
  carry the node. It is used for AWG only.
- **The engine is a name, not a WARP detail.** `SidecarEngineKind` is domain vocabulary; the process
  owner and resolver are generic. A fourth engine means one variant, one renderer, one resolver
  entry (`ADR-0209`).
- **Classification is by fields.** `S`/`H`/3.x decide AWG; `Jc` and `I1…I5` are the `WGx` decoy, so
  they do not. File names and container names are not evidence.
- **A `vpn://` link may carry either side.** The container with a client `last_config` wins; a
  server installation token is refused with both container names and the export to make instead.
- **No silent fallback.** Missing lx → `SidecarEngineUnavailable`; started-but-silent →
  `SidecarUnreachable`; a server-only token or an AWG-named link is refused, never de-obfuscated.
- **XHTTP moves to lx in 79, not in this iteration.** Xray's `dialerProxy` is measured and works;
  the reason to move is different: Xray 26 refuses VLESS without TLS, and 284 XHTTP rows have none.
  lx accepts them. Existing rows keep their engine unless Xray cannot render them (`ADR-0212`).
- **A sidecar that is a proxy is admitted on its listener.** The test owns reachability; the
  admission step owns the process and the config. AWG and WARP keep their tunnel probe because there
  the sidecar **is** the tunnel (`ADR-0211`).
- **Contention is not a verdict.** A sweep larger than the actor's queue waits; `RuntimeBusy` leaves
  the row's mark alone. A red `error` means the engine refused a config or could not start.
- **The Primary's Xray path is not rewritten.** Only a non-Primary AUX becomes a sidecar.

## Verification

| Check | Result | Notes |
|---|---|---|
| `cargo fmt --all` | passed | no diff |
| `cargo check --workspace --all-targets` | passed | clean |
| `cargo test --workspace --no-fail-fast` | passed except 4 known environmental | `zapret::lan_relay::*` cannot bind `127.0.0.2` on this machine |
| `cargo test -p neko-import --lib` | passed | 249 tests, including the six new import/`vpn://` cases |
| `cargo test -p neko-import --test iter78_probe` | passed, then removed | temporary probe deleted after its cases were promoted |
| `sh scripts/test-install-sh.sh` | passed | third binary installed and exported |
| `sh scripts/test-release-packaging.sh` | passed | 5 archives, 7 metadata assets, complete bundle |
| `python3 scripts/verify-static.py` | passed | 264 checks, 1 environmental warning about the working tree |
| `tmp/amnezia_for_awg2.conf` via `preview_text` | passed | `Awg`, `S1=105`, backend `SingBoxLx` |
| `tmp/WARPv1_36.conf` via `preview_text` | passed | `Wgx`, `S=0`, backend `SingBox` (Xray sidecar) |
| `tmp/amnezia_config2.vpn` via `preview_text` | passed | `Awg`, JSON-string `last_config`, backend `SingBoxLx` |
| `tmp/amnezia_config1.vpn` via `preview_text` | passed | `Vless` (REALITY/chrome), backend `SingBox` |
| `tmp/amnezia_for_xray2.json` via `preview_text` | passed | `Vless` (REALITY), backend `SingBox` |
| `tmp/amnezia_config.vpn` via `preview_text` | passed | refused as designed: server token, no client `last_config`, both containers named |
| live lx AWG + `chain-in` (working document) | passed | `http=200`; UDP association in the base log |
| live Xray XHTTP/REALITY + `dialerProxy` (working document) | passed | 200 direct and through the chain |
| local XHTTP node, direct via Xray sidecar | passed | `available`, 157 ms, `measured_via_chain=0` |
| same node through an applied chain | passed | `available`, 255 ms, `measured_via_chain=1` |
| real WARP Primary `chain-in` with session credentials | passed | `204` from `www.gstatic.com/generate_204` |
| 17-row `AetrisVPN.txt` chained sweep after the fixes | passed | 0 `error`, 7 reachable, 10 unavailable, 12.5 s |
| 195-row chained sweep (173 xray) | passed with the ADR-0212 limit | 0 queue errors, 82 s; 46 red rows are Xray's `vless without TLS` |
| no-TLS XHTTP config through `sing-box-lx check -c` | passed | accepted where `xray run` refuses |
| `cargo clippy` on touched files | passed | no warnings from iteration-78 code; the workspace baseline has pre-existing lints in untouched files |
| Packaged-TUI import/connect after the final rebuild | not run | import verified through the same `preview_text`; mechanism verified live earlier |

## Commands

```sh
cargo fmt --all
cargo check --workspace --all-targets
cargo test --workspace --no-fail-fast
cargo test -p neko-import --lib
sh scripts/test-install-sh.sh
sh scripts/test-release-packaging.sh
python3 scripts/verify-static.py
cargo run -q -p xtask --locked -- sing-box-lx
target/nekotui-tools/bin/sing-box-lx version
sh scripts/run-dev.sh            # or: cargo run -p nekotui
```

## Not done and limitations

- **XHTTP still runs on Xray in this iteration.** That is deliberate: the move to `sing-box-lx`
  needs a sidecar renderer, a per-row backend decision, a data migration and badge verification.
  `ADR-0212` records the decision and the evidence; iteration 79 implements it.
- **46 of 173 Xray rows in the large sweep are red for a real engine reason.** Xray 26 refuses
  VLESS without TLS (`vless without TLS or other encryption is prohibited`). They are the
  no-TLS XHTTP population the migration targets. They are not tester failures and no retry can make
  them work on Xray.
- **An Xray-required AUX whose node is dead now connects and carries nothing**, the same as every
  ordinary dead node. The old admission probe made this one class fail at connect; removing the
  double measurement was the point (`ADR-0211`).

## Notes for the next iteration

- **Iteration 79 is the XHTTP→lx migration (`ADR-0212`).** Order that keeps compatibility honest:
  add the lx node renderer (reuse the sing-box outbound builder with XHTTP enabled), add the
  ordinary-node lx sidecar job, make `sidecar_job_for`/`ensure_sidecar_for` read the **stored**
  backend, classify new XHTTP imports as lx, migrate only the rows Xray refuses, and update
  `tester.rs` to choose the engine from the sidecar job. Verify with the no-TLS rows and a live
  chained sweep.
- **The sidecar actor is still serial.** With the ordinary-node probe removed a start is ~50–100 ms,
  so a 173-row group fits the wait. If a future engine starts slowly, process independent keys
  concurrently rather than raising the queue (see `ADR-0211`'s alternatives).

- **Four `zapret::lan_relay` tests fail on this machine, unrelated to this iteration.** They bind
  `127.0.0.2` and the OS answers `Can't assign requested address (os error 49)`. The file is
  untouched by iteration 78 and no other test fails.
- **The clippy baseline is not green on the pinned toolchain for untouched files.** Running
  `rustup run 1.99.1 cargo clippy --workspace --all-targets --all-features` reports pre-existing
  lints (`map_unwrap_or`, `ref_option`, `result_large_err`, `doc_markdown`, …) in files this
  iteration did not edit. Iteration 78's own files report none; a dedicated cleanup iteration should
  take the baseline, because mixing it into a feature iteration would hide regressions.
- **A packaged-TUI click-through was not scripted.** Import was verified by calling the exact
  `preview_text` the daemon calls, against the maintainer's real files; the lx and Xray data paths
  were verified live earlier. A future smoke could drive `/v1/import/apply` against a temporary home
  to make the packaged path automatic.
- **The 3.1 `vpn://` shape should be watched.** `last_config` has been text, a JSON object and a
  JSON string. The current reader handles all three and refuses a JSON object without `config`;
  if Amnezia changes again, the refusal names the shape rather than producing a partial tunnel.
- **AWG in a chain is UDP over a TCP hop.** Measured working with SOCKS5 `UDP ASSOCIATE`; a future
  hop that cannot carry UDP must refuse the chain rather than half-open it.
