# Working document: iteration 105 — a reusable endpoint transport with DoH/DoT and SNI manipulation

> Document status: done
> Started: 2026-12-01 · Last updated: 2026-12-01
> This is the iteration's memory. After context compaction, re-read it in full and compare it with
> `git status`. It must describe the real state of the working tree, not intentions.

## 1. Task

| # | Task item | Acceptance criterion (verifiable) | State | Evidence |
|---|---|---|---|---|
| 1 | Resolve an API host through DoH and DoT with fallback | At least three DoH providers and three DoT providers are tried in order; the first `NOERROR` answer with an `A` record wins; all failures are reported with the provider that failed. | done | `api_transport::dns`; `at_least_three_providers_of_each_kind_reach_different_addresses`, `a_servfail_answer_is_a_failure_not_an_empty_success`; live probe: 1.1.1.1 DoH SERVFAIL, 8.8.8.8/9.9.9.9 NOERROR, all three DoT ok |
| 2 | Reach a TLS origin without SNI through the existing Xray engine | The transport renders a freedom+TLS Xray config with `verifyPeerCertByName` and no `serverName`, starts it on a loopback SOCKS port, and returns `http://<ip>:443` plus the `Host` header and proxy for `reqwest`. | done | `api_transport::xray`; `true_no_sni_verifies_the_real_name_and_names_no_server`; live: `GET /vpn/v2` → 401 through the ephemeral sidecar |
| 3 | Keep fake-SNI available | The same renderer can set `serverName` while still verifying the certificate by the real host; not enabled by default. | done | `fake_sni_sets_the_hello_name_and_keeps_the_real_verification`; `a_non_name_fake_sni_is_refused` |
| 4 | Proton uses manipulation on the direct path | With `Via = —`, account/certificate/catalogue requests go through DoH/DoT + the no-SNI sidecar; with a `Via`, the existing SOCKS pass-through is used unchanged. | done | `ProtonAcquire::api_target`; `the_direct_route_manipulates_unless_the_switch_says_no`, `a_via_beats_the_switch_because_the_tunnel_already_hides_the_sni`; live no-SNI test |
| 5 | Cloudflare uses the same transport with manipulation off | Registration builds its client through the same transport with `Manipulation::None`; behaviour and tests stay identical. A switch can turn manipulation on later without a second implementation. | done | `prepare_target`/`build_client` in `warp/register.rs`; all registration protocol tests pass; `cloudflare_manipulation_is_off_unless_the_switch_says_on` |
| 6 | One ephemeral engine per acquire | One sidecar lives across account + certificate + catalogue, not one per HTTP request; it is stopped on success and on every error path. | done | `ApiTarget` owns the guard; `acquire` wraps `acquire_on` and calls `shutdown`; `ApiTarget::Drop` is the second net |
| 7 | Docs and comments | New module/API docs explain the mechanism, the direct-versus-via rule, provider fallback, failure modes, and how to flip Cloudflare later. ADR + CHANGELOG + report; the README's WARP section explains why Proton shares the subsystem. | done | module docs, `ADR-0261`, `CHANGELOG.md`, `README.md` WARP note, this document, `docs/iteration_reports/nekotui-rs-iteration-105-report.md` |
| 8 | Checks | `cargo fmt --check`, `cargo clippy --workspace --all-targets`, `cargo test --workspace`, `verify-static.py`, `check_structure.py`. | done | see section 8 |

## 2. Initial repository state

- Branch and commit at start: `main` at `a51d3f8` (`feat: randomize the Proton default country and server`).
- Uncommitted changes at start: none (working tree clean; ignored `tmp/` files only).
- Previous contributor: iteration 104 (Proton acquisition and its two follow-up fixes). Verified by the
  commit log and the clean tree; nothing uncommitted.
- `repo_recon.py`: Rust workspace, 8 crates + 3 binaries; `cargo fmt`, `cargo clippy`,
  `cargo test` are the native checks; one unrelated stash entry exists and is not touched.
- Running app/database: none observed at start. `dist/darwin-arm64/bin/xray` is Xray 26.10.31.
- Research input: `tmp/proton-api-transport-assessment.md` (deferred assessment from iteration 104).

## 3. Code map

| File / module | Responsibility | What to change | What to verify |
|---|---|---|---|
| `crates/neko-runtime/src/api_transport/mod.rs` (new) | Public `Manipulation`, `TransportSpec`, `TransportSettings`, `ApiTarget`, `ApiRoute`; prepare/stop | Create | pass-through/via/manipulated routing tests |
| `crates/neko-runtime/src/api_transport/dns.rs` (new) | DoH + DoT resolver with provider fallback | Create | provider list, answer selection, fallback order |
| `crates/neko-runtime/src/api_transport/xray.rs` (new) | Render the ephemeral freedom+TLS Xray config | Create | golden JSON: `verifyPeerCertByName`, no `serverName`; fake-SNI has it |
| `crates/neko-runtime/src/proton/api.rs` | Proton HTTP client | Base URL, optional `Host`, route in errors | host header test, constructor tests |
| `crates/neko-runtime/src/proton/mod.rs` | Account/refresh/catalogue entry points | Add `*_on(&ApiTarget, …)` variants; old signatures keep working | existing tests + control calls |
| `crates/neko-runtime/src/warp/register.rs` | Cloudflare registration client | `Manipulation` + optional transport settings; prepare per host; stop in every path | local HTTP tests unchanged |
| `crates/neko-control/src/proton.rs` | Proton orchestration | Own one `ApiTarget` per acquire; resolve Xray when manipulation is on | route decision tests |
| `crates/neko-control/src/warp.rs` | Cloudflare acquire | Build `RegisterOptions` with `Manipulation::None` (switch available) | registration path unchanged |
| `crates/neko-control/src/warp/app.rs` | `ProtonAcquire` construction | Pass the Xray resolver and config | compiles; service tests |
| `crates/neko-platform/src/paths.rs` | Runtime directories | `api_transport_runtime_dir()` under `runtime_dir` | path test |
| `docs/adr/ADR-0261-…` | Decision record | Create | — |

## 4. Hypotheses and checks

| # | Hypothesis about the cause | How to check | Result | Conclusion |
|---|---|---|---|---|
| H1 | True no-SNI through the project Xray works on this network. | Spike: DoH-resolve `vpn-api.proton.me`, start the assessment config, `curl` via SOCKS. | confirmed: `GET /vpn/v2` → HTTP 401 with Proton's JSON. Xray `run -test` is `Configuration OK`. | implement the same shape |
| H2 | DoH provider fallback is necessary. | Query all three providers for `vpn-api.proton.me`. | confirmed: 1.1.1.1 answers `SERVFAIL`, 8.8.8.8 and 9.9.9.9 answer `NOERROR` with an `A` record. | try providers in order, require an `A` answer |
| H3 | DoT works with the same providers. | Direct DNS-over-TLS query to 1.1.1.1, 8.8.8.8, 9.9.9.9. | confirmed: all three answer over TLS in 0.11–0.24 s. | DoT is a real fallback |
| H4 | Manipulating SNI through a selected `Via` is unnecessary. | Reason from the path: a `Via` is an encrypted tunnel, so local DPI never sees the target SNI. | confirmed by architecture; the existing via path is working. | manipulation is direct-only; via stays pass-through |
| H5 | Cloudflare registration can share the transport without behaviour change. | `Manipulation::None` must produce the same URL/proxy/Host as today. | to verify by tests | shared code, zero behaviour |

## 5. Work plan

- [x] Step 1 — `api_transport` types, DoH/DoT resolver, Xray renderer, tests
- [x] Step 2 — `AppPaths::api_transport_runtime_dir`
- [x] Step 3 — Proton runtime API over `ApiTarget`
- [x] Step 4 — Proton control: one target per acquire, route decision, clean stop
- [x] Step 5 — Cloudflare registration through the transport with manipulation off
- [x] Step 6 — live no-SNI check (ignored test + manual)
- [x] Step 7 — docs, ADR, CHANGELOG, report, full checks

## 6. Decisions, risks, must-not-break

- **Decision (direct vs via):** the manipulation is applied only when no `Via` is selected. A `Via` is
  already an encrypted route, so the local network never sees the target SNI; adding an Xray hop on
  top would add a process and a failure mode for no measured benefit. The route decision is recorded
  in `ApiRoute`, not inferred at the call site.
- **Decision (Cloudflare now):** registration uses the same transport with `Manipulation::None`, which
  is byte-for-byte today's direct HTTPS + `via`. This is the flag the next network will flip; it is
  not a second implementation.
- **Decision (DoH/DoT):** providers are IP-addressed data with a TLS name, so the local resolver is
  never consulted. DoH is tried first, DoT second, and every failure is named in the error.
- **Decision (lifecycle):** one ephemeral Xray per acquire, not per request. The target owns the
  process; control calls `shutdown()` on every result path; `Drop` is a best-effort second net.
- **Risk:** the Proton client version constants age; already a known risk from iteration 104.
- **Risk:** a DoH provider may be blocked or lie. The fallback chain and the certificate pin by name
  are the mitigations; the error names the providers.
- **Must not break:** the WARP direct/via registration path, the local HTTP registration tests, the
  running database, `tmp/ProtonVPN_Countries` is not committed, and the existing Proton `via` flow.

## 7. Open questions

- Question: should fake-SNI be exposed as a user setting now? → cautious option: no. The renderer
  supports it and documents it; the default remains true no-SNI, because the assessment measured it
  working and fake-SNI is more sensitive (domain fronting).
- Question: should a `Via` also carry manipulation? → cautious option: no for v1 (see decision).

## 8. Verification log

| Date and time | Command | Result | Notes |
|---|---|---|---|
| 2026-12-01 21:06 | manual Xray no-SNI spike | passed | `GET /vpn/v2` → HTTP 401, Proton JSON |
| 2026-12-01 21:04 | DoH/DoT provider probe | passed | 1.1.1.1 DoH SERVFAIL; 8.8.8.8/9.9.9.9 NOERROR; all three DoT ok |
| 2026-12-01 21:20 | `cargo test -p neko-runtime --lib` | passed | 592 passed, 0 failed |
| 2026-12-01 21:20 | `cargo test -p neko-control --lib` | passed | 217 passed, 0 failed, 1 ignored |
| 2026-12-01 21:22 | `NEKOTUI_PROTON_LIVE_NO_SNI=1 NEKOTUI_XRAY=$PWD/dist/darwin-arm64/bin/xray cargo test -p neko-runtime --test proton_live -- --ignored --nocapture` | passed | DoH resolved an A record; no-SNI route answered 401 |
| 2026-12-01 21:38 | `NEKOTUI_DNS_LIVE=1 cargo test -p neko-runtime --lib api_transport::dns::tests::every_dot_provider_answers_a_live_query -- --ignored --nocapture` | passed | Cloudflare DoT rcode 2; Google/Quad9 returned an A record |
| 2026-12-01 21:30 | `cargo test --workspace` | passed | every package green |
| 2026-12-01 21:30 | `cargo fmt --all -- --check` | passed | |
| 2026-12-01 21:30 | `cargo clippy --workspace --all-targets` | passed, warnings only | no warning in `api_transport`, the new Proton tests or the changed control code; remaining findings are pre-existing |
| 2026-12-01 21:30 | `python3 scripts/verify-static.py` | passed | 308 passed, 0 failed, 1 warned |
| 2026-12-01 21:30 | `python3 scripts/check_structure.py` | passed | 0 errors, 50 warnings |

## 9. Step log

- 2026-12-01 — Recon and spike complete. Next: implement `api_transport`.
- 2026-12-01 — `api_transport` added: 3 DoH + 3 DoT providers, Xray no-SNI/fake-SNI renderer, `ApiTarget` lifecycle and route.
- 2026-12-01 — Proton runtime gained `*_on(&ApiTarget, …)`; control prepares one target per acquire and keeps `Via` as pass-through.
- 2026-12-01 — Cloudflare registration routes each host through the same transport with `Manipulation::None`; a switch (`NEKOTUI_WARP_API_NO_SNI`) enables `NoSni` without a second path.
- 2026-12-01 — Live no-SNI check reached Proton and got the expected `401`; docs/ADR/report written. Next: final checks and commit.
