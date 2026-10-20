# Iteration 56 — the plan survives a dead upstream, and NaiveProxy has a home

Living document for iteration 56. Started from `HEAD` `30d3691` (clean tree), no commits.

> **Numbering.** The repository's completed iterations end at **55** (`docs/iteration_reports/`),
> so this work is **56**. `project.json` is stale at 30, by the precedent iteration 55 records.

## 1. The two problems

### 1.1 Recovery stops at the sidecar, and only while something is applied

The sleep/hang watchdog (`ADR-0134`, `ADR-0144`) is reported to work well for WARP sidecars. It asks
two questions — has the sidecar process exited, and does its SOCKS port still carry a WARP request —
and re-applies the plan when either answer is bad.

It cannot see the ordinary case the user described: **the upstream link goes away** (router reboot,
Wi-Fi change, ISP drop) while the local engine stays alive. Nothing in the product probes the applied
Primary's own path, so a plan whose `sing-box` process and SOCKS listener are healthy but whose remote
server is unreachable stays "Running" forever.

There is a second, worse shape in the same loop:

```rust
let applied_keys: Vec<String> = snapshot.applied.connections...;
if applied_keys.is_empty() { return; }
```

`detect_runtime_exit` **clears** `applied.connections` when the Primary exits, and an apply that fails
leaves it empty too. The sidecar supervisor therefore returns at exactly the moment a restart is most
needed, and a plan that died while the router was rebooting is never retried.

### 1.2 NaiveProxy, Mieru and Juicity import

The importer knows VLESS, VMess, SS, Trojan, Hysteria2, TUIC and SOCKS. `naive://`, `mieru://` and
`juicity://` are not recognised at all, so they arrive as "unsupported URI scheme" or as a Base64
blob with no entries.

The pinned engines decide what can be done honestly:

| Protocol | Pinned sing-box 1.14.3 | Pinned Xray 26.3.27 | Decision |
| --- | --- | --- | --- |
| NaiveProxy | `type: "naive"` (since 1.13.0) | no | **implement end to end** |
| Mieru | no | no | recognise, refuse with a precise reason |
| Juicity | no | no | recognise, refuse with a precise reason |

NaiveProxy's outbound depends on the build shipping the Cronet runtime library
(`libcronet.so` / `libcronet.dll`), so a machine whose `sing-box` lacks it will fail at start; the
compiler emits the standard outbound and the runtime's existing start failure is the honest report.

## 2. What the fix must and must not be

Must:

* probe the **applied Primary's own SOCKS listener**, so every node kind and chain mode are covered
  by one question, not by a WARP-only special case;
* keep the existing two-strike, wall-clock suspend, and cooldown rules;
* re-apply when the plan is **desired but not applied** (process exit, failed apply), and keep
  retrying while the upstream is still down, with a bounded backoff rather than a tight loop;
* never restart a healthy plan because one probe failed;
* serialise heals against user moves (`move_gate`) and re-read the snapshot under the gate;
* import and compile NaiveProxy through the same domain/importer/compiler path as every other
  protocol;
* report Mieru/Juicity as recognised-but-unsupported, not as a generic malformed link.

Must not:

* add a second scheduler or a new dependency;
* make the TUI draw path wait on a probe;
* stop or restart anything when `desired` is absent (the user stopped the runtime);
* claim Mieru/Juicity support that the pinned engines do not have.

## 3. Plan and done-criteria

| # | Task | Done when |
| --- | --- | --- |
| 1 | `neko-runtime::upstream` probe | an HTTPS request through the applied SOCKS address, two endpoints, bounded, redacted detail; pure address/verdict helpers tested |
| 2 | generic supervisor in `neko-control` | probes the applied Primary on a cadence, two strikes, suspend reset, cooldown/backoff; re-applies `desired` when applied state is empty/failed; serialised with `move_gate`; no restart when `desired` is absent |
| 3 | regression tests | pure tests for backoff, strike verdict, unspecified-address rewrite; no network in tests |
| 4 | NaiveProxy domain | `ProtocolKind::Naive`, `ServerSpec::Naive(NaiveSpec)`, `RequiredBackend::SingBox`, endpoint/source arms |
| 5 | NaiveProxy import | `naive+https://` / `naive+quic://` URI, sing-box JSON, Clash, legacy Neko JSON; normalizer validation; canonical URI + dedupe |
| 6 | NaiveProxy compile | sing-box outbound with `type: "naive"`, credentials, required TLS, `quic`; tests pin the JSON |
| 7 | Mieru/Juicity | detector recognises their schemes; parser refuses with a message naming the protocol and the pinned engine |
| 8 | artefacts | ADR, CHANGELOG block, this doc, iteration report |
| 9 | checks | fmt, check, test, static verifier; clippy by attribution |

## 4. Code map

* `crates/neko-runtime/src/upstream.rs` — new probe (no process, no secret).
* `crates/neko-control/src/app.rs` — `spawn_runtime_supervisor`, pure recovery helpers.
* `crates/neko-domain/src/chain.rs` — one new supervision event name.
* `crates/neko-domain/src/server.rs` — `Naive` protocol/spec.
* `crates/neko-import/src/protocols/uri.rs` — `naive+https`/`naive+quic`; explicit Mieru/Juicity refusal.
* `crates/neko-import/src/structured.rs` — sing-box/Clash/legacy Naive.
* `crates/neko-import/src/{normalize,canonical,export,detector}.rs`.
* `crates/neko-runtime/src/singbox/compiler.rs` — Naive outbound.

## 5. State

- [x] working doc created
- [x] probe module — `crates/neko-runtime/src/upstream.rs`
- [x] generic supervisor — `spawn_upstream_supervisor` / `supervise_upstream` / `heal_upstream`
- [x] Naive domain/importer/compiler
- [x] AnyTLS domain/importer/compiler (added beyond the original plan; see §7.2)
- [x] Mieru/Juicity refusal (and `ssr://`, `tg://` on the same reasoning)
- [x] tests
- [x] ADR / CHANGELOG / report
- [x] checks

## 6. Check log

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo check --workspace --all-targets --locked` | pass |
| `cargo check --workspace --all-targets --locked --all-features` | pass |
| `cargo test --workspace --locked --no-fail-fast` | see §7.3 — one real defect found and fixed; six environmental |
| `scripts/verify-static.py` | 234 passed, 0 failed, 1 warn — identical to `HEAD` (measured in a throwaway worktree at `30d3691`) |
| clippy | by attribution, see §7.4 |

## 7. Added after the original plan

### 7.1 A `WGx` sidecar is asked the question its own link can answer (`ADR-0154`)

The supervisor of §1 could not simply reuse `ADR-0144`'s probe, because that probe demands
Cloudflare's `warp=on|plus` answer and a plain WireGuard link is a WireGuard *server*, not a
Cloudflare WARP *device*. Asking it `warp=on` condemns a working tunnel and restarts it forever —
and `WGx` is the node kind the user's report names, so the new supervisor would have inherited the
loop on the day it began probing sidecars.

The question is now decided once per sidecar (`WarpSecrets::requires_warp_probe()`) and **stored on
the `Live` record**, so the verdict that admits a variant at start and the question that judges that
same sidecar later cannot disagree. `live_ports` returns the flag alongside the port.

**Answer to the open question about `l`:** a `WGx` node's latency test is *already* the ordinary one.
`AppService::test_latency` → `ensure_sidecar_for` → `warp_socks_port` → `tester.run` →
`synthetic_socks_spec` → the ordinary sing-box measurement. Not the WARP sweep (which `ADR-0113`
removed). Verified, no change needed.

### 7.2 AnyTLS (`ADR-0153`)

Added alongside NaiveProxy while widening coverage: a TLS-only multiplexed protocol the pinned
sing-box builds as `type: "anytls"`. `anytls://` was implemented but **not listed in the detector**,
so a pasted link fell through to the Base64 path and was reported as garbage — the same class of
defect as the missing NaiveProxy schemes.

### 7.3 One real defect in this iteration's own new test

`detector::tests::anytls_and_named_refusals_are_uri_lines` asserted that
`vless://…\nanytls://…` is `ImportFormat::Mixed`. It is `Uri`: `Mixed` is the shape whose **first**
line is not a URI, and the line-walk is only reached when the whole input does not start with a known
scheme. The assertion encoded a wrong expectation, so it was corrected to assert `Uri` for the
leading-scheme list and `Mixed` for a list behind a `#` comment — the pair now covers both paths a
newly added scheme has to be found on.

Six other failures are **environmental and pre-existing**: `ps failed: Operation not permitted
(os error 1)` in `neko-platform` (4) and `neko-runtime::warp::engine` (2). The sandbox denies `ps`.
`engine.rs`'s only change in this iteration is two `None` fields in a test fixture, which cannot
affect a permission error.

### 7.4 ADR numbering

Four records, because the code cites four distinct decisions:

| ADR | Decision |
| --- | --- |
| `ADR-0151` | the applied plan is asked whether its own upstream still answers |
| `ADR-0152` | NaiveProxy is a node kind the pinned sing-box builds |
| `ADR-0153` | AnyTLS is a node kind, not a Trojan variant |
| `ADR-0154` | a `WGx` sidecar is asked the question its own link can answer |

The working draft cited `ADR-0153` for both AnyTLS **and** the `WGx` probe split. The `WGx`
references (4 sites: `warp.rs` ×3, `app.rs` ×1, plus `warp_node.rs`) were **repointed** to
`ADR-0154` rather than left pointing at a record about a different subject.
