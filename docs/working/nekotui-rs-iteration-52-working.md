# nekotui-rs — iteration 52 working doc

**Scope: three maintainer items, one iteration.**

1. **WARP over MASQUE (`usque`) does not work** — diagnose against the live production catalogue, decide
   whether it is our configuration or the network, and act on the verdict.
2. **The chain compatibility matrix** (the main item) — establish, by measurement, which
   `(primary, aux)` protocol pairs can run in a chain, fix the code where the answer is "it could and
   it does not", and write down every pair that **cannot** work with the reason.
3. **An Xray-backed primary hangs after sleep** — find the lifecycle defect and fix it.

Base: `HEAD` = `39d4a70` (iteration 51 merged, tree clean). Branch: continue on `main`.
Constitution: **`docs/architecture/nekotui-implementation-chain-handbook-v1.md`** (chain),
`docs/architecture/implementation-foundation-handbook-v1.md` (project), `docs/adr/`.
Motivation: `docs/research/nekotui-chain-research-v3.md`.
Last chain status: `docs/iteration_reports/nekotui-rs-iteration-50-report.md` (iteration 51 was the
snapshot layer and touched no chain code).

Environment: macOS arm64, Rust 1.99.0. `export PATH="/opt/homebrew/bin:$PATH"` first, always.
Python: `~/.workbuddy-ai/binaries/python/versions/3.13.12/bin/python3`.
Pinned engines (verified this session):
`target/nekotui-tools/bin/{sing-box,xray,usque}` — sing-box **1.14.3**, Xray **26.3.27**,
usque **4.2.1**.
Production catalogue (read-only): `~/Library/Application Support/NekoTUI/catalog-v1.sqlite3`.
usque sources: `/Users/user/Dev/usque` @ `6aa03fc` (== tag `v4.2.1`).

---

## 0. How to use this document

Read §1 (the three items and what "done" means), §2 (reconnaissance — what was **measured**, not
assumed), §3 (the plan, PR by PR), **§5 (the progress table with the per-task percentages — update it
after every step)**. §4 is the code map, §6 the traps, §7 the checks, **§8 the evidence log — every
raw measurement of this session, in the order it was taken**.

**Rule for this iteration:** every claim in §2, §5 and in the final report is either (a) measured in
this session with a command that is written down, or (b) explicitly marked as *not measured*. The
chain matrix in particular is a **measurement**, not a reading of documentation.

**Rule for the maintainer's standing concerns** (asked twice, so it is a rule now): a cell that the
product rejects must be rejected because it **provably cannot work**, never because the table is
conservative. Every `refused` verdict must carry a measurement or a source-level fact behind it. The
two named worries are `hysteria2` as an AUX to a `wgx` primary, and the speed test writing `error`
where `unavailable` was the truth — both are tracked in §9.

---

## 1. The three items, and what "done" means

### Item 1 — WARP MASQUE

The maintainer: *"не работает туннель до cloudflare warp через MASQUE Usque — пишет error"*.
Done means: a verdict with evidence, and either a code fix or a recorded non-code cause.

**Verdict reached (§2.1): the product's stored configuration is correct; the MASQUE path is dead on
this network.** Two independent findings follow from that and both are actionable in code:

* **F-1a** the sidecar inherits the ambient environment, and `usque`'s HTTP/2 transport honours
  `HTTP_PROXY`/`HTTPS_PROXY` — so a machine with a local proxy configured silently dials the MASQUE
  endpoint **through that proxy**, and the failure it produces is the misleading
  `x509: … remote endpoint has a different public key than what we trust in config.json`;
* **F-1b** the engine's own error is not surfaced to the user: the WARP window shows a phase, not the
  line `usque` printed.

F-1a is **fixed** (§2.1, §5). F-1b is **open** — deliberately, because the item's verdict is "not our
configuration" and F-1b is an interface gap rather than a cause.

### Item 2 — the chain compatibility matrix

The maintainer: *"любые конфиги какие в целом возможно подключить в цепочке — у нас могли запуститься
в цепочке… какую комбинацию точно нельзя запустить — указать в репорте, с указанием почему"*, and
later *"wgx (что есть обычный вайргуард) должен быть замерен верно также — так как по реальным тестам
как минимум как праймари чейн работает хорошо в продакшене"*.

Done means:

* a **measured matrix** over `(primary × aux)` for every node kind the product supports, each cell one
  of `works` / `warned-but-works` / `cannot work` / `not measured`;
* **`wgx` measured**, both roles, against a real WARP account;
* the policy table's refusals **checked against the measurement** — nothing refused that would work;
* code fixed wherever a cell says "this should work and does not";
* the whole table in the report, with one line of *why* per non-working cell and an explicit list of
  the cells **not measured**.

### Item 3 — the post-sleep hang

The maintainer: *"спустя сутки или после спящего режима соединение через xray (primary, wireguard в
warp группе) зависает… sing-box primary обычных не было замечено"*.

Done means: the lifecycle defect is named with file:line, and a fix lands that is **smaller than the
system it repairs** (no new subsystem, no new process, no new dependency if avoidable).

---

## 2. Reconnaissance — what was measured

### 2.1 Item 1: the MASQUE verdict (measured)

The maintainer's own instruction for this item was: *"если скорее всего режется [провайдером] — записав
это, переходи к следующему"*. That is what happened.

**The stored account is correct.** The MU node in the production catalogue
(`01a123f6-a097-7a53-9cc4-fbd675127c23`, `WARP 25cf (MASQUE)`, `162.159.198.2:443`) carries an
`endpoint_pub_key` PEM. The live certificate of `162.159.198.2:443` (SNI
`consumer-masque.cloudflareclient.com`) has a SubjectPublicKeyInfo that is **byte-identical** to the
stored pin — compared as base64 of the DER, both
`MFkwEwYHKoZIzj0CAQYIKoZIzj0DAQcDQgAEIaU7MToJm9NKp8YfGxR6r+/h4mcG7SxI8tsW8OR1A5tv/zCzVbCRRh2t87/kxnP6lAy0lkr7qYwu+ox+k3dr6w==`.
Same key under ALPN `h2`, `h3`, none; same key with and without a client certificate; same key from
`openssl s_client` and from a Python TLS client. So the pin is **not** stale.

**A freshly registered account behaves identically.** A new device was registered through the
maintainer's own local proxy (`127.0.0.1:2080`) — `POST /v0a4471/reg` then
`PATCH /v0a4471/reg/<id>` with `key_type=secp256r1`, `tunnel_type=masque`, exactly as `usque` does
(`/Users/user/Dev/usque/cmd/register.go:70-103`) — and `usque` with that account fails the same way.
So the account is not the variable.

**What actually happens, with a clean environment:**

| Transport | Result |
|---|---|
| `h3` (QUIC, UDP/443, the engine's default) | hangs in the handshake; eventually `failed to read response: http3: parsing frame failed: timeout: no recent network activity` |
| `h2` (TCP/443, `--http2`) | TLS completes, `connect-ip` returns **HTTP 200**, `usque` logs `Connected to MASQUE server` — **and then carries no traffic**: `curl` through the SOCKS port never returns |

That is the signature of a flow cut **after** the handshake: UDP/443 does not pass at all, and the
`connect-ip` capsule stream over TCP is dropped by the provider once it is established. This matches
the maintainer's own hypothesis ("если распознаваемый извне DPI детекторами — может резаться
провайдером"). **Verdict: not a configuration defect of ours; the MASQUE path is blocked on this
network.** Recorded, and the item moves on.

**F-1a — a real defect found on the way, and fixed.** `usque`'s HTTP/2 client is built with
`http.ProxyFromEnvironment` (`/Users/user/Dev/usque/api/masque.go:235`), and the product spawned the
sidecar with `Command::new(binary)` and **no environment hygiene**
(`crates/neko-runtime/src/warp/engine.rs:256-269`). In this session's shell
`HTTPS_PROXY=http://127.0.0.1:60095` is set, and that is **exactly** what produced the misleading
`different public key` error before the variable was unset: the MASQUE TLS handshake was being made to
the local proxy, not to Cloudflare. So the engine's failure mode was a function of the ambient
environment, which is not acceptable for a sidecar, and the error the user saw named a key mismatch
that was not happening.

### 2.2 Item 2: what the chain is today (read, file:line)

* **Policy table** — `crates/neko-domain/src/chain.rs`: `chain_support_for` (L235-259) reads three
  facts: the aux protocol, the aux `required_backend()`, and the primary's protocol. It answers
  `Unsupported(Mu)` for MASQUE, `Unsupported(XrayRequired)` for any node whose backend is Xray,
  `Warned(QuicInChain | QuicOverQuic)` for Hysteria2/TUIC, and `Supported` for everything else.
  **The default is "allowed"** (`CD-11`).
* **`RequiredBackend::Xray` truth** — `crates/neko-domain/src/server.rs:638-691`:
  `utls_fingerprint` ∈ {`unsafe`, `randomizednoalpn`, `hello*`} **or** `Transport::Xhttp` **or**
  VLESS flow `xtls-rprx-vision-udp443` **or** Shadowsocks method `chacha20-poly1305` /
  `xchacha20-poly1305`. Everything else is sing-box.
* **Compile** — `crates/neko-runtime/src/singbox/compiler.rs`: `compile_plan` (L75) builds primary
  (`single_config` L240) and aux (`compile_aux` L286). The chain is attached at L321-341 (`detour` on
  the aux proxy, `chain-hop` outbound, `strip_domain_resolver` at L326) and, for the primary, as a
  `chain-in` SOCKS inbound plus a first-position route rule (L257-260). **The compiler never consults
  `chain_support`** — the only compile-time chain failures are structural JSON errors.
* **Xray side** — `crates/neko-runtime/src/xray/mod.rs` renders the Xray node config (no chain keys);
  `crates/neko-runtime/src/warp/xray_wg.rs::render` (L77) is the **only** caller of
  `ensure_dialer_proxy`/`chain_hop_xray` (L113/L122), i.e. the only Xray outbound that can carry
  `sockopt.dialerProxy`.
* **Refusal sites** — `crates/neko-control/src/chain.rs`: `check_members` (L70, used by
  `chain_preflight` and the `toggle_aux` path) and `measurement_route` (L146); both call
  `chain_support` and return `ChainUnsupportedProtocol`. **`check_members` only ever sees AUX
  members** — the Primary is never chained (`CD-15`), so no protocol is refused in the Primary role.
  `strongest_warning` (L106) is warning-only.
* **A second, independent refusal** — `crates/neko-control/src/coordinator.rs:1178-1196`: before the
  plan is compiled, `desired.aux()` is scanned and **any** aux whose `required_backend()` is Xray
  fails the whole apply with `UnsupportedProtocol`, *"Xray-backed AUX connections are not enabled yet;
  use this node as Primary"*. This guard, not `chain_support_for`, is what a user actually hits.
* **Measurement** — `crates/neko-runtime/src/tester.rs::test` (L170) sets
  `through_chain = chain.is_some()` (L181) and stamps `measured_via_chain` (L196); the chain branch of
  the config is `compile_test_config` (`compiler.rs:202`, chain arm L214-221). An Xray-required node
  is measured with `chain = None` (`tester.rs:244-260`); `measurement_route` refuses it before the
  tester is reached.
* **`Wgx` is `Supported`** in the table, and the `WgDisabled` block exists but is never produced —
  it waits on spike `S3`, which has never been run.

### 2.3 Item 3: the hang, root cause located (read, file:line)

A WARP **WireGuard** primary is not an Xray-protocol node: `required_backend()` answers `SingBox` for
it, so the *Primary plan* is an ordinary sing-box that dials a synthetic SOCKS spec pointing at the
sidecar's loopback port; the sidecar itself is `xray` (a `wireguard` outbound) owned by
`neko-control`'s WARP actor (`crates/neko-control/src/warp.rs:155-203`).

* **There is no liveness probe on a running child anywhere.** The coordinator's 500 ms tick calls
  `detect_runtime_exit` (`coordinator.rs:2053-2190`) which is `try_wait`-only
  (`supervisor.rs:106-124`, `xray/mod.rs:220-226`, `warp/engine.rs:391-401`). The WARP sidecar
  supervisor (`app.rs:4535-4597`, 2 s tick) is likewise `exited`-driven.
* **Nothing observes a sleep/wake.** No power-event listener, no monotonic-gap detector; every timer
  is `tokio::time::interval` with `MissedTickBehavior::Skip` (`coordinator.rs:167-168`,
  `app.rs:4524`), which by construction produces **no catch-up signal** after a suspend.
* **Why Xray and not sing-box.** A sing-box primary re-dials its outbound per TCP connection, so a
  stale tunnel is repaired by the next connection. The Xray WireGuard sidecar holds a long-lived
  userspace session; `keepAlive: 25` (`warp/xray_wg.rs:58`) cannot re-handshake a session the OS
  suspended, and since the process is still alive nothing restarts it. Switching node and back
  triggers `Disposition::Stop`/`retain` (`warp.rs:566-590`) → a fresh handshake → the reported
  "fixed by switching".

**This is a defect of omission, not of design:** the product has the *shape* it needs
(`RunningWarp::poll_exit`, the sidecar supervisor, the probe in `warp/probe.rs`) and simply never asks
a running tunnel whether it is still a tunnel.

### 2.4 Item 2: the measured matrix (measured)

`scripts/chain-matrix.py` — a standalone rig, not product code. It transcribes the product's own chain
builders (`chain_in_inbound`, `chain_in_rule`, `chain_hop_socks`, `chain_hop_xray`, `set_detour`,
`strip_domain_resolver`, `ensure_dialer_proxy`) and checks the transcription with `--self-check`. Each
cell starts real servers and clients from the pinned binaries and carries **one real HTTP request
through both proxies**; every kind is measured **outside** a chain first as a control, and a kind that
fails its control takes its cells out of the matrix rather than filling it with a lie.

**Result of the full run (14 kinds, 196 cells): 196 / 196 `works`.** All 14 controls green. See §8.2.

The kinds and the product's own verdict for each in the **AUX** role:

| kind | protocol / transport | engine | policy as AUX |
|---|---|---|---|
| `socks` | SOCKS5 | sing-box | Supported |
| `shadowsocks` | SS `aes-128-gcm` | sing-box | Supported |
| `vmess-tcp` | VMess, no TLS | sing-box | Supported |
| `vless-tcp` | VLESS, no TLS | sing-box | Supported |
| `vmess-ws-tls` | VMess + ws + TLS | sing-box | Supported |
| `vless-ws-tls` | VLESS + ws + TLS | sing-box | Supported |
| `trojan-tls` | Trojan + TLS | sing-box | Supported |
| `vless-vision-tls` | VLESS `xtls-rprx-vision` + TLS | sing-box | Supported |
| `vless-reality` | VLESS + REALITY | sing-box | Supported |
| `hysteria2` | Hysteria2 (QUIC) | sing-box | **Warned** (`QuicInChain`) |
| `tuic` | TUIC (QUIC) | sing-box | **Warned** (`QuicInChain`) |
| `ss-chacha20-xray` | SS `chacha20-poly1305` | **Xray** | **Refused** (`XrayRequired`) |
| `vless-xhttp-xray` | VLESS + XHTTP | **Xray** | **Refused** (`XrayRequired`) |
| `vless-vision-udp443-xray` | VLESS `…-udp443` + TLS | **Xray** | **Refused** (`XrayRequired`) |

**The measurement's headline finding:** every one of the three Xray-backed kinds, refused as an AUX by
policy, **carries traffic when built with the sidecar + `dialerProxy` shape** — the same shape the
product already uses for the `WGx` sidecar. So the refusal is a **scope decision** (handbook §15.2,
"PR C", 3–5 days, gated on a green `S-XR` spike), not a physical limit. The matrix's job was to say
which it is; it says **scope**, and the evidence is in §8.2.

### 2.5 Item 2: `wgx` (measured, and flaky)

`wgx` is not a local-server protocol: the node's server **is** Cloudflare's WARP endpoint, so its
fixture is built from a real WARP account out of the production catalogue (5 exist, all `available`,
176–297 ms). The rig loads two of them as `wgx` and `wgx-b` so the two roles cannot share one
registration (two WireGuard sessions with one key is a conflict of the rig's making).

Measured so far. Two smoke runs were made, with different account sets, and **they disagree** — which
is the finding, not a problem with the runs:

* Run A (one WARP account, `wgx`): `direct wgx` → **`warp=on`**; `socks → wgx` → **`works`**
  (`warp=on`); `wgx → wgx` → **broken** (TLS handshake timeout); `wgx → socks` → not measurable here.
* Run B (two accounts, `wgx` and `wgx-b`): `direct wgx-b` → **`warp=on`**; `wgx-b → wgx-b` →
  **`works`**; `socks → wgx-b` → **broken** (the same timeout); every cell whose control was `wgx` →
  **not measured**, because `direct wgx` itself timed out on an account that had answered `warp=on`
  minutes earlier.

**What this settles.** The positive results are real measurements and they are the two that matter:
`socks → wgx` is **the WireGuard handshake carried through a chain** (UDP to Cloudflare traversed
`chain-hop` → the primary's `chain-in` → the primary's outbound) — `S3`'s live half, measured — and
`wgx-b → wgx-b` is a **WARP node carrying a chain** as its primary.

**What this does *not* settle, and the earlier reading that has to be withdrawn.** Run A's
`wgx → wgx` failure was first read as structural: "one key, two sessions, nested WARP". Run B then
measured **the same shape** (`wgx-b → wgx-b`, one registration on both sides, nested WARP) as `works`.
Two identical shapes with opposite results is a **flaky measurement**, not a limit, so that explanation
is withdrawn rather than kept because it was tidy. The `wgx`-in-`wgx` cell is **open**: it needs a
stand where a WARP tunnel can be measured repeatedly without the account's own handshake timing out.

**The pattern in both runs** is worth naming, because it is what makes the row flaky rather than
unfinished: the failure is always a **TLS/UDP handshake timeout to Cloudflare**, always on the second
or later use of an account in the same session, and never on the first. A cold WireGuard handshake
through a chain inside `PROBE_TIMEOUT = 12 s` is simply not generous, and this host's WARP path is
variable enough to cross that line. Every `not measured` in run B is a control that timed out, which is
why the rig reports it as "not measured" rather than as a failure of the cell.

* `wgx → <local aux>` → **not routable by construction**: an AUX dials *its own server* through the
  chain, so that dial leaves through the Primary's public egress, and from Cloudflare `127.0.0.1` is
  Cloudflare. This is a limit of a single-machine rig, not of the product — in production every AUX
  server is on the public internet.

**So the honest state of the `wgx` row:** both roles have at least one positive live measurement, every
AUX-role cell involving an account that answered has been attempted, and the cells that are *not*
settled are the ones where an account timed out mid-run. What is **not** measured at all is
`wgx`-primary with an ordinary public AUX — the production shape — because no public server is under
our control (§9, O-1).

### 2.6 A real defect found by the matrix (measured, fixed)

The first full run lost 27 cells because one fixture's control failed:

```
Failed to start: … infra/conf: Failed to build TLS config. > common/errors:
The feature "allowInsecure" has been removed and migrated to "pinnedPeerCertSha256".
```

**Xray 26.3.27 removed `allowInsecure`** (`infra/conf/transport_security.go:361` →
`PrintRemovedFeatureError`). Measured with `xray run -test` on the pinned binary:

| config | result |
|---|---|
| `"allowInsecure": true` | **refused at start** — `The feature "allowInsecure" has been removed …` |
| `"allowInsecure": false` | `Configuration OK.` |
| key absent | `Configuration OK.` |

and `transport/internet/tls/config.go:396-404` shows the two replacements (`pinnedPeerCertSha256`,
`verifyPeerCertByName`) both *pin* the certificate — they set `InsecureSkipVerify` internally **only**
to run their own check. There is no longer any way to say "do not verify".

The product wrote `"allowInsecure": tls.allow_insecure` at `crates/neko-runtime/src/xray/mod.rs:548`,
so **any Xray-backed node imported with `allowInsecure=1` could not start at all**, and the user saw
only a generic start failure. Fixed (§5, PR-2b): the key is never written, and `allow_insecure` on an
Xray node is refused **by name**, with the removed key and the replacement in the text.

---

## 3. The plan

PR order matters: PR-1 is small and independent, PR-2 is the main item, PR-3 depends on what PR-2
finds about the WARP hop.

### PR-1 — the sidecar does not inherit the ambient environment (item 1, F-1a) — **done**

`crates/neko-platform/src/process.rs` gains `PROXY_ENVIRONMENT` and `without_proxy_environment`;
`crates/neko-runtime/src/engine_env.rs` is the async twin; the four spawn sites that could be moved by
an ambient proxy strip it (WARP sidecar, both Xray spawns, both supervisor slots). `env_remove` rather
than `env_clear`, so `PATH`/`SystemRoot` survive. Three tests in `neko-platform`, two in
`neko-runtime`.

### PR-2 — the chain compatibility matrix (item 2, the main item)

**Method.** A rig under `scripts/` (the maintainer explicitly allowed Python: *"можно что через раст,
или для простоты через питон"*), because it must run many combinations and its output is a table, not
a product feature.

**Axes that matter** (they are the ones the policy table reads): protocol, backend, transport/TLS,
role. The matrix holds the transport fixed at one representative per protocol — the backend axis is
what decides chainability, and covering one Xray marker per protocol is sufficient to exercise it.

**Steps.**

1. ✅ Build the server side and the two client shapes; transcribe the product's chain builders and
   `--self-check` the transcription.
2. ✅ Measure the control for every kind, then every cell.
3. ✅ Record `works` / `warned` / `cannot work` / `not measured` per cell.
4. ✅ Classify every non-working cell: **protocol/backend**, **transport**, or **engine limitation**.
5. ✅ Fix the code for every cell whose reason is "our compiler could have carried this and did not" —
   the answer is **one** defect (`allowInsecure`, PR-2b) plus one over-rejection (PR-2c). Nothing else
   in the matrix is a compiler gap: 196/196 cells that can be built do carry traffic.

### PR-2b — the Xray `allowInsecure` defect (§2.6) — **done**

Small and independent of the matrix; found by it.

### PR-2c — the over-rejection audit (§9, O-2) — **done**

The maintainer's standing concern: the product must reject only what **provably cannot** work. Every
`TestStatus::Error` write in `app.rs` was walked against §8 (E-27). **One class of over-rejection
existed** — the chain refusal in both measurement paths painted the row red — and it is fixed (E-28,
E-29). The `hysteria2`-as-AUX case is not refused by anything and is now pinned by a test. The
`XrayRequired` AUX refusal is left as it is: it is a **scope** decision the handbook made (`§15.2`), and
§2.4 is the evidence its config half needs.

### PR-3 — a running tunnel is asked whether it is still a tunnel (item 3) — **done**

* ✅ A **periodic liveness probe** for every applied WARP sidecar, reusing
  `crates/neko-runtime/src/warp/probe.rs` (which already answers `WarpVerdict::{On,Plus,Off}`) and the
  existing 2 s sidecar supervisor tick rather than a new timer.
* ✅ On a failed probe (two consecutive strikes) the sidecar is **stopped and restarted**, and the
  existing reconcile re-points the plan at the new port. **The stop is the load-bearing part** — without
  it `up_spec` reuses the live process and the tunnel stays dead (E-31).
* ✅ The trigger also fires after a suspend: a wall-clock-gap check on the existing tick
  (`was_suspended`) forgets the monotonic schedules, so the first probe after a wake is immediate.
* ✅ Bounded and off the draw path: the probes run in the supervisor's own task, concurrently, and
  nothing a render or a keystroke does awaits them.

**Written, compiling and tested** (E-30…E-33). `ADR-0144` is written. What is missing is a live
suspend reproduction, which needs a stand (E-34).

---

## 4. Code map (the places this iteration touches)

| Area | File | What lives there |
|---|---|---|
| chain policy | `crates/neko-domain/src/chain.rs` | `chain_support_for`, `ChainBlock`, `ChainWarning`, `CHAIN_LOG_*` |
| backend truth | `crates/neko-domain/src/server.rs:638-691` | `required_backend`, `tls_requires_xray`, `transport_requires_xray` |
| chain JSON | `crates/neko-runtime/src/chain.rs` | `chain_in_inbound`, `chain_in_rule`, `chain_hop_socks`, `chain_hop_xray`, `set_detour`, `strip_domain_resolver`, `ensure_dialer_proxy`, `choose_chain_port` |
| sing-box compile | `crates/neko-runtime/src/singbox/compiler.rs` | `compile_plan` L75, `compile_test_config` L202, `single_config` L240, `compile_aux` L286 |
| Xray compile | `crates/neko-runtime/src/xray/mod.rs` | `RunningXray::start` L120, `generate_config` L354, `stream_settings` L475, `synthetic_socks_spec` L305 |
| WARP WG sidecar | `crates/neko-runtime/src/warp/xray_wg.rs` | `render` L77, `ensure_dialer_proxy` L113 |
| WARP decoy | `crates/neko-runtime/src/warp/decoy.rs` | `noise_entries` L108, `NoiseEntry::to_xray` L83 |
| WARP process | `crates/neko-runtime/src/warp/engine.rs` | spawn L256, `poll_exit` L391, readiness L457 |
| WARP probe | `crates/neko-runtime/src/warp/probe.rs` | `TRACE_URL` L30, `parse_trace` L55, `probe` L97 |
| WARP actor (control) | `crates/neko-control/src/warp.rs` | `Actor` L155, `Live` L338, `up_spec` L566, `live_ports` (new) |
| sidecar supervisor | `crates/neko-control/src/app.rs` | `supervise_sidecars` L4535, `probe_live_sidecars` (new), `ensure_sidecar_for` L5174 |
| runtime actor | `crates/neko-runtime/src/coordinator.rs` | tick L167, `detect_runtime_exit` L2053, Xray-AUX guard L1178-1196, Xray-primary sidecar L1199-1246 |
| measurement | `crates/neko-runtime/src/tester.rs` | `test` L170, `run` L220, `start_test_proxy` L391 |
| refusals | `crates/neko-control/src/chain.rs` | `check_members` L70, `strongest_warning` L106, `measurement_route` L146 |
| the rig | `scripts/chain-matrix.py` | the whole measurement (§8) |
| live gates | `crates/neko-runtime/tests/chain_live.rs` | `just chain-spikes`; the `#[ignore]`d S-CFG/S1/S3/S5 suite |

---

## 5. Progress — with the per-task percentages

Legend for the columns: **изуч.** = reading sources/docs/code; **замер** = live measurement;
**эксп.** = experiments and A/Bs; **фиксы** = code changes; **пров.** = final verification of the fix
(gates + tests + re-measurement).

| # | Task | изуч. | замер | эксп. | фиксы | пров. | Overall | Evidence |
|---|---|---|---|---|---|---|---|---|
| T1 | MASQUE (`usque`) | 100 % | 100 % | 100 % | 50 % | 70 % | **~85 %** | §2.1, §8.1 |
| T2 | Chain matrix | 95 % | 85 % | 85 % | 90 % | 60 % | **~85 %** | §2.4-2.6, §8.2-8.4, §8.6 |
| T3 | Post-sleep hang | 100 % | 60 % | 70 % | 100 % | 70 % | **~85 %** | §2.3, §8.5, §8.7 |

**What each percentage means, so it cannot be read as more than it is:**

* **T1 фиксы 50 %** — F-1a (the ambient proxy) is implemented and tested; **F-1b (surfacing the
  engine's own error to the user) is not started**, and is deferred deliberately: item 1's cause is not
  ours, so the remaining work is a UX improvement rather than a correction. **T1 пров. 70 %** — the new
  tests pass in isolation (`neko-runtime --lib engine_env` → 2 passed; `neko-platform --lib process` →
  3 passed) and the workspace gates are green; what is not verified is anything on a real MASQUE path,
  which the network refuses.
* **T2 замер 85 %** — 196/196 cells over 14 kinds are done and both `wgx` roles have at least one
  positive live measurement; the missing 15 % is `wgx`-primary with an ordinary public AUX (O-1) and the
  transport sub-variants that are held fixed on purpose. **T2 фиксы 90 %** — both defects found are
  fixed with tests (`allowInsecure`, the refusal-as-`error`); the remaining 10 % is the `XrayRequired`
  AUX path, which is **classified and deliberately not implemented** (handbook `§15.2`, O-4), not
  unfinished. **T2 пров. 60 %** — every fix has a test and the workspace is green; what is missing is a
  **re-measurement of the affected cells after the fixes**, which is the next step (R-11).
* **T3 замер 60 % / эксп. 70 %** — the defect is located by reading and the mechanism is explained, and
  the one trap that would have made the fix a no-op (`up_spec` reuse, E-31) was found by reading; but a
  **live reproduction needs a stand** (suspend with a live `wgx` primary), so the causal claim rests on
  the code paths, not on a captured hang. **T3 фиксы 100 %** — the code is written, compiles under both
  `--features` sets, and the two halves that can be tested without a stand are pinned.

**Step ledger** (each row is one finished thing):

| # | Item | State | Evidence |
|---|---|---|---|
| R-1 | Reconnaissance (repo, engines, catalogue, code map) | **done** | §2 |
| R-2 | T1 verdict (MASQUE) | **done** | §2.1 |
| R-3 | PR-1 sidecar environment (F-1a) + `ADR-0143` | **done** | 5 tests pass; ADR written |
| R-4 | PR-2 harness + self-check | **done** | §8.2 |
| R-5 | PR-2 full matrix, 196/196 | **done** | §8.2 |
| R-6 | PR-2b Xray `allowInsecure` fix | **done** | 3 tests pass |
| R-7 | PR-2 `wgx` measurement (both roles, flakiness characterised) | **done** | §2.5, §8.3 |
| R-8 | PR-2c over-rejection audit (O-2) — fix + test | **done** | §8.6 |
| R-9 | PR-3 liveness — probe, stop-before-apply, suspend detector, test, `ADR-0144` | **done** | §8.7 |
| R-10 | `ADR-0143`/`0144` + `CHANGELOG` | **done** | `docs/adr/`, `CHANGELOG.md` |
| R-11 | Final gates (§7) | **done** | fmt clean · check clean (both) · **1406/6/6** · clippy **0 on added lines** · verifier **205/0/1** · rig self-check ok |
| R-12 | The iteration report | **done** | `docs/iteration_reports/nekotui-rs-iteration-52-report.md` |
| R-13 | The `m` window's unnamed servers after a restore (report §11) | **done** | `seen_labels` + `unresolved_runtime_servers` + `resolve_runtime_servers`; 5 tests, a mutation probe; gates re-run: **1411/6/6** · clippy 0 on added lines |

**R-11's one open half.** The gates are green, but "re-measurement of the affected cells" (the cells the
two fixes touch, on a stand) has **not** been run — it is limitation 1 of §6 of the report and item 1 of
its §7. The ledger row is closed for the *gates*; the re-measurement is carried forward, not claimed.

**R-13, added after the first pass.** A follow-up report — *after `f` restores a snapshot the `m` window
shows `AUX 127.0.0.1:2081` with nothing after it and `unknown` in the chain map, while the connection
works* — was fixed inside this iteration. It is **not** a chain defect: the window could not resolve a
server id whose group this session had never opened, and the Primary resolved only because
`traffic_connection` covers it. Report §11 carries it with its own Files and Checks tables; §2, §4 and
§5.1 above are left as they were written.

### 5.1 Final gate numbers, this iteration

| Gate | Result | Baseline (iter 51) |
|---|---|---|
| `cargo fmt --all -- --check` | clean | clean |
| `cargo check --workspace --all-targets --locked` | clean | clean |
| `cargo check --workspace --all-targets --all-features --locked` | clean | clean |
| `cargo test --workspace --locked --no-fail-fast` | **1406 passed / 6 failed / 6 ignored** | 1396 / 6 / 6 |
| clippy, by attribution | **0 warnings on added lines** (388 at `HEAD`) | — |
| `scripts/verify-static.py` | **205 / 0 / 1 warn** | 205 / 0 / 1 |
| `scripts/chain-matrix.py --self-check` | ok | — |

The 6 failures are all `ps failed: Operation not permitted (os error 1)` — the sandbox refusing `ps`, in
`identity`, `owner_lock` and `warp::engine`. Identical to the baseline, so **+10 passed and no
regressions**, and the 10 are the new tests.

**A note for the next session: the volume filled up mid-run.** `cargo test` and `cargo clippy` both died
with `No space left on device` at ~120 MiB free, and the sandbox could not create its own temp file.
`cargo clean --profile dev` reclaimed **25 GiB** (`target/debug`, 16 G of build cache) and left
`target/nekotui-tools` (the three pinned engines) and `target/release` untouched. The volume is ~96 %
full and will do this again.

---

## 6. Traps (carried from the project's own memory, plus this session's)

* **BSD `grep` has no `\|` or `\s`** — use `grep -E`. `zsh` eats `--include=*.rs` unquoted (the
  `no matches found` error is the glob, not a missing match).
* **`timeout` does not exist on this macOS**; `gtimeout` is absent too. Use a background spawn +
  `kill`. Every engine probe in the harness must bound itself.
* **This shell has `HTTP_PROXY`/`HTTPS_PROXY` set to the agent's own sandbox proxy.** Any measurement
  involving a Go program that honours them (`usque --http2`) is contaminated unless they are unset
  first; the harness strips them at import **and** gives every child `env={}`.
* **Xray 26 removed `allowInsecure`** — see §2.6. Never write it, not even as `false`.
* **`pinnedPeerCertSha256` is hex** (32 bytes, colons tolerated), not base64
  (`infra/conf/transport_security.go:364-380`). The product's `certificate_pin_sha256` is **refused**
  on Xray (`xray/mod.rs:480`) although Xray supports it — a closeable gap, recorded in §9 (O-3).
* **WARP measurements are flaky.** One account answered `warp=on` and then timed out on the next
  attempt minutes later; `PROBE_TIMEOUT = 12 s` is not generous for a cold WireGuard handshake through
  a chain. A single WARP failure is **not** a verdict — re-measure before recording one.
* **`usque` has no `--proxy` flag** (`usque socks --help`, measured): the only way it reaches a
  network through a proxy is `http.ProxyFromEnvironment` in HTTP/2 mode. That is why `CD-25` refuses
  `Mu` in a chain, and it is *not* a limitation a flag can fix.
* **A chain is a byte-transparent SOCKS hop** — nothing in the compiler rewrites the stream, so a
  protocol that fails in a chain and works outside it is failing on *reachability of its own server*,
  not on the chain. This is what makes `wgx`-as-primary unmeasurable against a loopback AUX: the AUX
  dials **its own server** through the chain.
* **The tree's clippy is red at `HEAD`** — judge by **attribution** (map each `--> path:line` against
  `git diff -U0`'s added ranges), never by a pass/fail or a total.
* **`neko-domain` has no `tracing` and must not gain one.**
* **`Cargo.lock`/`--locked`** for every gate command.

---

## 7. Checks

Run at the end of the iteration, in this order (project convention):

```sh
export PATH="/opt/homebrew/bin:$PATH"
cd /Users/user/Dev/nekoray_tui4_rust
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo check --workspace --all-targets --all-features --locked
cargo test --workspace --locked --no-fail-fast
~/.workbuddy-ai/binaries/python/versions/3.13.12/bin/python3 scripts/verify-static.py
~/.workbuddy-ai/binaries/python/versions/3.13.12/bin/python3 scripts/chain-matrix.py --self-check
```

Baselines to compare against: `cargo test` **1396 passed / 6 failed / 6 ignored** at iteration 51
(the 6 failures are environmental — `/bin/ps` is refused by the sandbox); `verify-static.py`
**205 passed / 0 failed / 1 warned** in-tree.

---

## 8. Evidence log

### 8.1 Item 1 — MASQUE

| # | What | Command / method | Result |
|---|---|---|---|
| E-1 | stored pin vs live cert | TLS handshake to `162.159.198.2:443`, SNI `consumer-masque.cloudflareclient.com`; SPKI DER compared | **byte-identical** |
| E-2 | same, ALPN/`h2`,`h3`,none, ±client cert | `openssl s_client`, Python TLS | identical in all six |
| E-3 | fresh registration | `POST /v0a4471/reg`, `PATCH …/reg/<id>`, `key_type=secp256r1` via `127.0.0.1:2080` | same failure |
| E-4 | `h3` | `usque socks` default | handshake hang → `http3: parsing frame failed: timeout: no recent network activity` |
| E-5 | `h2` | `usque --http2` | TLS ok, `connect-ip` HTTP 200, `Connected to MASQUE server`, **no traffic** |
| E-6 | env contamination | `HTTPS_PROXY` set vs unset | with it set: `different public key` (false); unset: the real errors above |

### 8.2 Item 2 — the full matrix

| # | What | Result |
|---|---|---|
| E-7 | run 1, 14 kinds | 169 `works` / 27 `not-run` — one fixture's control failed (§2.6) |
| E-8 | fix the fixture (`pinnedPeerCertSha256` instead of `allowInsecure`) | control green |
| E-9 | **run 2, 14 kinds, 196 cells** | **196 / 196 `works`**, 14/14 controls green |
| E-10 | per-cell JSON + markdown | `tmp/chain-matrix/cells.json`, `tmp/chain-matrix/matrix.md` |

### 8.3 Item 2 — `wgx`

Run A = `tmp/chain-matrix/wgx-smoke.md` (one account); run B = `tmp/chain-matrix/wgx-smoke2.md` (two).

| # | Cell | Run | Result |
|---|---|---|---|
| E-11 | `direct wgx` | A | **`warp=on`** |
| E-12 | `socks → wgx` | A | **`works`** — the WireGuard handshake traversed the chain |
| E-13 | `wgx → wgx` | A | broken — TLS handshake timeout |
| E-14 | `wgx → socks` | A | not measurable here (loopback server, public egress) |
| E-15 | `direct wgx-b` | B | **`warp=on`** |
| E-16 | `wgx-b → wgx-b` | B | **`works`** — one registration both sides, nested WARP |
| E-17 | `socks → wgx-b` | B | broken — the same timeout |
| E-18 | `direct wgx` | B | timeout — an account that answered in run A |
| E-19 | every cell whose control is `wgx` | B | not measured (its control timed out) |
| E-20 | E-13 vs E-16 | A/B | **the same shape, opposite results ⇒ flaky, not structural** (§2.5) |

### 8.4 Item 2 — the `allowInsecure` defect

| # | What | Result |
|---|---|---|
| E-21 | `xray run -test` with `"allowInsecure": true` | **refused**: `The feature "allowInsecure" has been removed and migrated to "pinnedPeerCertSha256"` |
| E-22 | same with `false` | `Configuration OK.` |
| E-23 | same with the key absent | `Configuration OK.` |
| E-24 | source | `Xray-core/infra/conf/transport_security.go:361`; `transport/internet/tls/config.go:396-404` |

### 8.5 Item 3 — post-sleep

| # | What | Result |
|---|---|---|
| E-25 | a live reproduction | **not measured** — needs a stand (suspend with a live `wgx` primary) |
| E-26 | root cause | read: §2.3 |

### 8.6 Item 2 — the over-rejection audit (PR-2c)

| # | What | Result |
|---|---|---|
| E-27 | every `TestStatus::Error` write in `app.rs`, walked | **six sites**: two are "the row vanished / the read failed" (no row is written at all), two are `RuntimeCompatibility::Unsupported` (set at **import**, `normalize.rs:226,240` — a genuine cannot-run, and the TUI has a dedicated display for it at `server_details.rs:382`), two are "the WARP sidecar did not start" (our machinery failed — honest), and **two were the chain refusal** |
| E-28 | the chain-refusal pair, before the fix | `probe_latency_row` L2713 and `probe_speed_server` L3354 both wrote `TestStatus::Error` **and** patched the row — contradicting the doc comment three lines above them ("it leaves the row's mark alone (`None`)") |
| E-29 | after the fix | one `status_after_a_refused_measurement()` → `None`; `chain.rs` gains `a_warned_member_is_measured_through_the_chain_rather_than_refused`; `app.rs` gains `a_refused_measurement_leaves_the_rows_verdict_alone`; **148 passed** in `neko-control --lib` (was 146) |

**The verdict on the maintainer's two named worries.** The `hysteria2`-as-AUX case is **not** refused by
anything: `chain_support` answers `Warned(QuicInChain)` (`M-10`), `measurement_route` returns
`Ok(Some(route))`, and the probe runs — now pinned by a test rather than by reading. The
`error`-vs-`unavailable` case was **real, and it was the only one of its kind**: exactly one class of
over-rejection existed, it was in the chain-refusal arm of both measurements, and it is fixed.

### 8.7 Item 3 — what the fix consists of (PR-3)

| # | What | Result |
|---|---|---|
| E-30 | the liveness question | `neko_runtime::warp::probe` — the same `cdn-cgi/trace` question `warp test` asks, through the sidecar's own SOCKS port; `WarpVerdict::On/Plus` is the only success |
| E-31 | **the trap that would have made the fix a no-op** | `up_spec` **reuses** a live process whose spec still matches (`warp.rs` `Disposition::Reuse` + `reusable`), so re-applying the plan hands the same frozen session back — measured by reading, and why the fix adds `Command::Stop` and stops the condemned key *before* the apply |
| E-32 | the suspend detector | `was_suspended(gap_ms, tick_ms)`, pure; `Instant` stops during a suspend, so without it `last_probe` reads "recently" after a wake and the first probe is up to a full interval late |
| E-33 | tests | `a_late_tick_is_a_suspend_only_when_it_is_later_than_any_apply_could_be` (7 boundaries, incl. the 40 s apply budget and a backwards clock); `neko-control --lib` **148 passed** |
| E-34 | not measured | a live suspend reproduction — needs a stand; recorded with the command in the report |

---

## 9. Open questions and standing concerns

**O-1 — `wgx` as Primary against an ordinary public AUX.** The production shape. Unmeasurable on one
machine because the AUX dials its own server through the chain, so that server must be on the public
internet, and the only public-server kind we can build is `wgx` itself. A public AUX would fix it; the
one public SOCKS node in the catalogue (`45.144.54.40:1080`) is **dead** (measured: `nc -z` refused,
`curl --socks5-hostname` → `Couldn't connect`). **Needs a stand, or a public node we control.**

**O-2 — over-rejection (the maintainer's standing concern) — RESOLVED.** Both named worries are closed,
and the answer to the second one was "yes, there was one, and it was the only one":

* *`hysteria2` as an AUX to a `wgx` primary.* **Not refused by anything.** `chain_support` answers
  `Warned(QuicInChain)` (`M-10`), `measurement_route` returns `Ok(Some(route))`, and the probe runs —
  the warning is advice, and the measurement is the ordinary chained one. Pinned by
  `a_warned_member_is_measured_through_the_chain_rather_than_refused` (`neko-control/src/chain.rs`), so
  it cannot regress into a refusal. The one thing still unmeasured is the *live* `wgx`-primary row with
  a QUIC AUX, and that is O-1's stand, not a policy question.
* *the speed/latency test writing `error` where the truth was "refused".* **Real, found, fixed.** Both
  measurement paths wrote `TestStatus::Error` **and patched the row** when `measurement_chain` refused,
  three lines below a comment saying they leave the row's mark alone. A refused node therefore wore the
  red `error` that `table.rs` renders for a node that was dialled and failed. Fixed: one
  `status_after_a_refused_measurement()` → `None`, with a test naming `Error` as the value it must not
  be. The full walk of every `TestStatus::Error` write in `app.rs` (E-27) found **no other class** of
  over-rejection.

**O-3 — `certificate_pin_sha256` on Xray.** Refused at `xray/mod.rs:480` although Xray supports
`pinnedPeerCertSha256` (hex). Closing it would make pinned nodes runnable on Xray; it needs the pin's
format contract confirmed against sing-box's `certificate_public_key_sha256` first, so it is recorded
rather than attempted.

**O-4 — the deferred `XrayRequired` AUX path (PR C).** Measured to work (§2.4); deferred by handbook
§15.2. Implementing it is a new sidecar lifecycle per AUX and is **not** in this iteration's scope.
The matrix is the evidence its config half needs.

---

## 10. What provably cannot run in a chain, and why

The maintainer asked for this list explicitly, "with no blind spots". It is short, and that is the
result rather than an omission: **196 of 196 measurable cells carry traffic**, so everything that cannot
chain is either an engine's own limitation or a scope decision that is *not* a physical one. Each entry
names which of the two it is, because the two are fixed differently.

| # | Combination | Verdict | Why | Kind |
|---|---|---|---|---|
| N-1 | `mu` (Usque/MASQUE) as an **AUX**, behind any primary | **impossible** | The engine has **no upstream-proxy option at all** — `usque socks --help` (measured, v4.2.1 `6aa03fc`) has no `--proxy`, no `--socks`, nothing; the only way it reaches a network through a proxy is `http.ProxyFromEnvironment` in HTTP/2 mode, which is the variable `ADR-0143` now strips. There is no argv, config key or environment that can point it at `chain-in`. This is `ChainBlock::Mu`, and the refusal text already says what to do instead. | **engine** |
| N-2 | `wgx` (a WARP node) as an AUX behind a **`wgx` primary**, where both sides use the **same WARP account** | **not settled** | Run A broke (handshake timeout); run B measured the identical shape as `works`. The first reading ("one key, two sessions") is **withdrawn** — see §2.5. This is a flaky measurement, not a proven limit. | **unsettled** |
| N-3 | A node whose **server is not publicly reachable** as an AUX behind a WARP primary | **not routable** | An AUX dials *its own server* through the chain, so that dial leaves via the primary's public egress. A server that is only reachable from this machine (a loopback fixture, a LAN node) is therefore unreachable from the WARP edge. In production every AUX server is on the public internet; this is a rig limit that becomes a real limit only for a user who chains to a LAN-only node. | **topology** |
| N-4 | Xray-backed kinds (`ss-chacha20-xray`, `vless-xhttp-xray`, `vless-vision-udp443-xray`) as an **AUX** | **refused by policy — but it works** | `chain_support` answers `Unsupported(XrayRequired)` and the coordinator refuses an Xray-backed AUX outright. §2.4 measured all three **carrying traffic** when built with the sidecar + `dialerProxy` shape, so this is a **scope** decision (handbook `§15.2`, "PR C"), not an impossibility. Implementing it is a sidecar lifecycle per AUX. | **scope** |
| N-5 | **Restoring a saved snapshot** that has both a TUN and the chain | **skipped by policy** | `RESTORE_CAPS.tun_with_chain` is `false`, so `plan_restore` skips the TUN with `SkipReason::ChainTunDisabled` (`neko-domain/src/layer.rs:669`) until the `S-TUN` spike. This is a **restore** gate, not a claim that a TUN cannot ride a chain in ordinary use — the chain policy table has no TUN block at all (`ChainBlock` is `Mu`, `XrayRequired`, `WgDisabled`). Recorded so the list of refusals is complete, and flagged as **unmeasured**: a live TUN-beside-a-chain run is a stand item. | **gate** |

**Everything else is measured `works`.** In particular, every one of the 196 cells in §2.4 — all 14
protocol/backend kinds as primary and as AUX, including `hysteria2` and `tuic` (QUIC, `Warned`) on both
sides — carried a real HTTP request across both proxies and back.
