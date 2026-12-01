# Iteration 105 report: a reusable endpoint transport with DoH/DoT and no-SNI TLS

**Project:** NekoTUI (Rust) · **Date:** 2026-12-01 · **Working document:**
`docs/working/nekotui-rs-iteration-105-working.md`

## Status

**SUCCESS**

Proton's direct path no longer depends on a connected node: it resolves the API host over DoH/DoT
and reaches it with true no-SNI through the bundled Xray. Cloudflare registration uses the same
transport with manipulation off, so its measured direct/`--via` behaviour is unchanged and the
switch for a future blocked network is a value, not a second implementation.

## What was done

By task item number.

1. **DoH/DoT resolver with fallback — done.** `neko_runtime::api_transport::dns` tries three DoH
   providers (`cloudflare-dns.com`/`1.1.1.1`, `dns.google`/`8.8.8.8`, `dns.quad9.net`/`9.9.9.9`)
   and then the same three over DoT (853). It accepts only `NOERROR` with an `A` record and reports
   every provider's failure. Evidence: `at_least_three_providers_of_each_kind_reach_different_addresses`,
   `a_noerror_answer_yields_its_a_record`, `a_servfail_answer_is_a_failure_not_an_empty_success`,
   `an_answer_for_another_query_is_refused`; live probe in §Verification.
2. **No-SNI TLS through the engine — done.** `api_transport::xray` renders the measured config:
   `freedom` + `tls`, `verifyPeerCertByName`, no `serverName`, `alpn: ["http/1.1"]`.
   `ApiTarget::prepare` resolves the host, starts the sidecar on a loopback SOCKS port and returns
   `http://<ip>:443`, `Host: <host>` and the proxy. Evidence:
   `true_no_sni_verifies_the_real_name_and_names_no_server`, `the_argv_points_at_the_config_path`;
   live `GET /vpn/v2` over the ephemeral sidecar returned Proton's `401` JSON.
3. **Fake-SNI kept as a reserve — done.** `Manipulation::FakeSni(name)` adds `serverName` while
   keeping the real `verifyPeerCertByName`; it is not enabled by default. Evidence:
   `fake_sni_sets_the_hello_name_and_keeps_the_real_verification`, `a_non_name_fake_sni_is_refused`.
4. **Proton direct path — done.** `ProtonAcquire::acquire` prepares one `ApiTarget` for the whole
   acquire. With `Via = —` it asks for `Manipulation::NoSni`; with a `Via` it stays pass-through.
   `NEKOTUI_PROTON_API_NO_SNI=0` disables the direct manipulation. Evidence:
   `the_direct_route_manipulates_unless_the_switch_says_no`,
   `a_via_beats_the_switch_because_the_tunnel_already_hides_the_sni`; live ignored test.
5. **Cloudflare through the same transport with manipulation off — done.**
   `warp::register` prepares each host through `ApiTarget` with `Manipulation::None`, which is the
   ordinary HTTPS + `--via` request. `NEKOTUI_WARP_API_NO_SNI=1` flips it to `NoSni` using the same
   code. Evidence: every registration protocol test still answers from a loopback server;
   `cloudflare_manipulation_is_off_unless_the_switch_says_on`.
6. **One engine per acquire — done.** `ApiTarget` owns the `RunningSidecar`; `acquire` wraps
   `acquire_on` and calls `shutdown()` on success and on every error, and `Drop` is a best-effort
   second net. The per-attempt directory is under `runtime_dir/api-transport/` and the config is
   written `0600` by the existing sidecar writer.
7. **Docs/comments — done.** Module docs explain the routes, the direct-versus-`via` rule, provider
   fallback, the `Host` header and the lifecycle. `ADR-0261`, `CHANGELOG.md`, the working document
   and this report carry the decision. The README's WARP section now states that Proton is part of
   the same subsystem (and why it is not a second one); the Proton error detail names the route; a
   sidecar start failure is re-worded so a Proton request does not say "WARP sidecar".
8. **Checks — done.** See §Verification; no failures, no new clippy warning in the new code.

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-runtime/src/api_transport/mod.rs` | new | `Manipulation`, `TransportSpec`, `TransportSettings`, `ApiTarget`, `ApiRoute`; route policy, lifecycle, tests |
| `crates/neko-runtime/src/api_transport/dns.rs` | new | DoH/DoT providers and fallback resolver, IP-literal handling, tests |
| `crates/neko-runtime/src/api_transport/xray.rs` | new | Ephemeral freedom+TLS renderer (no-SNI and fake-SNI), golden-shape tests |
| `crates/neko-runtime/src/lib.rs` | modified | Exposes `api_transport` |
| `crates/neko-runtime/src/proton/api.rs` | modified | Client from an `ApiTarget`: IP base, optional `Host`, route in errors |
| `crates/neko-runtime/src/proton/mod.rs` | modified | `create_account_on` / `refresh_account_on` / `fetch_catalog_on`; old signatures preserved for the live test |
| `crates/neko-runtime/src/warp/register.rs` | modified | Registration prepares each host through `ApiTarget`; `Manipulation` + `TransportSettings`; `Host` header; per-host shutdown |
| `crates/neko-runtime/tests/proton_live.rs` | modified | Ignored no-SNI live check (DoH/DoT + ephemeral Xray + API `401`) |
| `crates/neko-control/src/proton.rs` | modified | Own one `ApiTarget` per acquire; Xray resolution; `NEKOTUI_PROTON_API_NO_SNI`; route tests |
| `crates/neko-control/src/warp.rs` | modified | Shared `register_options`; `Manipulation::None` by default; `NEKOTUI_WARP_API_NO_SNI` switch; tests |
| `crates/neko-platform/src/paths.rs` | modified | `api_transport_runtime_dir()` and its test |
| `Cargo.toml`, `crates/neko-runtime/Cargo.toml` | modified | Version `0.1.105`; `native-tls`/`tokio-native-tls` named (both already in the graph) |
| `docs/adr/ADR-0261-api-transport-doh-dot-and-no-sni.md` | new | Decision record |
| `README.md` | modified | The WARP support section explains why Proton shares the subsystem and what it is worth |
| `CHANGELOG.md` | modified | Iteration 105 entry |
| `docs/working/nekotui-rs-iteration-105-working.md` | new | Iteration memory |
| `docs/iteration_reports/nekotui-rs-iteration-105-report.md` | new | This report |

## Key decisions

- **Manipulation is direct-only.** A `Via` is already an encrypted tunnel; the local network never
  sees the target SNI. Applying the no-SNI hop through the `via` would add a process and a hop with
  no measured benefit, so `ApiTarget::prepare` records `ApiRoute::Via` and does not start Xray.
  ADR-0261 decision 6.
- **Cloudflare shares the code with `Manipulation::None`.** The measured registration path is
  unchanged; `NEKOTUI_WARP_API_NO_SNI=1` is the future switch. ADR-0261 decision 8.
- **DNS is Rust's job; TLS is the engine's.** DoH/DoT resolve IP literals in Rust; no-SNI is an Xray
  `freedom` outbound. This follows `ADR-0004`/handbook §25.1 and avoids a second TLS stack.
- **One target per acquire, not per request.** The sidecar's ~1 s start is paid once; the config is
  `0600` and removed on stop.
- **Failure wording is layered.** Resolver failures list providers; request failures include the
  route; a missing Xray is `SidecarEngineUnavailable` with `Via` as the remedy; the sidecar's own
  start error is re-worded for this transport.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo test -p neko-runtime --lib` | passed | 592 passed, 0 failed |
| `cargo test -p neko-control --lib` | passed | 217 passed, 0 failed, 1 ignored |
| `NEKOTUI_PROTON_LIVE_NO_SNI=1 NEKOTUI_XRAY=$PWD/dist/darwin-arm64/bin/xray cargo test -p neko-runtime --test proton_live -- --ignored --nocapture` | passed | DoH resolved an `A` record; the no-SNI route answered Proton's `401` |
| `NEKOTUI_DNS_LIVE=1 cargo test -p neko-runtime --lib api_transport::dns::tests::every_dot_provider_answers_a_live_query -- --ignored --nocapture` | passed | Cloudflare DoT `rcode 2`; Google and Quad9 returned an `A` record |
| `cargo test --workspace` | passed | every package green; see working doc §8 |
| `cargo fmt --all -- --check` | passed | |
| `cargo clippy --workspace --all-targets` | passed, warnings only | no warning in `api_transport`, the new Proton tests or the changed control code; remaining findings are pre-existing |
| `python3 scripts/verify-static.py` | passed | 308 passed, 0 failed, 1 warned |
| `python3 scripts/check_structure.py` | passed | 0 errors, 50 warnings |
| manual DoH/DoT probe | passed | 1.1.1.1 DoH `SERVFAIL`; 8.8.8.8/9.9.9.9 `NOERROR`; all three DoT answered |
| manual Xray spike | passed | `xray run -test` → `Configuration OK`; `GET /vpn/v2` via SOCKS → `401` |

**Pre-existing errors** (verified before the iteration, unchanged):
- `cargo clippy` reports many pre-existing pedantic findings across `neko-runtime`, `neko-import`,
  `neko-platform`, `neko-domain` and `neko-tui`; none are in the new transport files.
- `verify-static.py` reports one warning that predates this iteration.

**Fixed errors and their regression tests** (test failed before the fix):
- The Cloudflare proxy-refusal test failed after the per-host client move because the proxy was
  validated inside the loop; `build_proxy` is now called once before any host, restoring the
  "no request is attempted" contract (`a_refused_proxy_is_refused_before_a_request_is_attempted`).

## Commands

```bash
# build/check
cargo fmt --all -- --check
cargo clippy --workspace --all-targets

# tests
cargo test --workspace

# the live direct no-SNI check (ignored by default)
NEKOTUI_PROTON_LIVE_NO_SNI=1 NEKOTUI_XRAY=$PWD/dist/darwin-arm64/bin/xray \
  cargo test -p neko-runtime --test proton_live -- --ignored --nocapture
```

**Manual verification:**
1. Open the `a` modal on the WARP group and switch `Source` to `ProtonVPN (free)`.
2. Leave `Via = —` and press `Enter` on `Account` on a network that cuts the Proton SNI.
3. The account and catalogue should arrive through DoH/DoT + the ephemeral no-SNI Xray; the panel
   fills and `Create node` writes the selected free server.
4. Select a `Via` and repeat: the request should use the existing SOCKS path, without an ephemeral
   Xray, as iteration 104 did.
5. WARP registration must behave as before (`Manipulation::None`); the optional
   `NEKOTUI_WARP_API_NO_SNI=1` switches it to the same no-SNI route.

## Not done and limitations

none

## Notes for the next iteration

- The direct route now depends on at least one DoH/DoT provider and the bundled Xray. A future
  `doctor` check could report which provider answered and whether the no-SNI route is available.
- If a network starts cutting Cloudflare's SNI, set `NEKOTUI_WARP_API_NO_SNI=1` and verify the
  registration path before considering it a default; the code path is the same one Proton exercises.
- Fake-SNI is implemented but not a user setting: true no-SNI measured working and is not domain
  fronting, so fake-SNI stays a reserve. Manipulation through a selected `Via` is likewise not
  implemented, because the tunnel already hides the SNI; the `dialerProxy` change is named in
  ADR-0261 if a provider's exit ever cuts it.
- The resolver returns the first `A` record; a per-address retry would need a second sidecar start.
  The provider fallback was the requested contract.
- The ephemeral sidecar leaves its `engine.log` under `runtime_dir/api-transport/attempt-*`; that is
  useful for a failed bootstrap but accumulates. A pruning policy can be added with the next
  runtime-directory cleanup.
- `NEKOTUI_PROTON_API_NO_SNI=0` is a support switch, not a stored setting; if users need a durable
  choice, add a configuration field with the same parsing and tests rather than writing the env var
  into the account file.
- TUN and another VPN are not changed or detected: the transport alters no route, DNS or firewall;
  a dead full tunnel times out and the error names `Via` (ADR-0261 consequences; assessment §10).
