# nekotui-rs — iteration 52 report (the chain compatibility matrix, the two defects it found, and the tunnel that was alive but dead)

**Status: PARTIAL.** All three items are answered and every code change is implemented, tested and gated.
The partial status is one gap and it is the same gap in two places: **the live half of item 3 and the
live half of the `wgx` row both need a stand**, and this machine is not one. Nothing was left
half-applied, and §7 names every unmeasured thing with the command that would measure it.

**§9 measures readiness as numbers.** §10 is the answer to the maintainer's explicit request — *every
combination that provably cannot run in a chain, with the reason for each* — and it is the section to
read first if you only read one.

**Added after the first pass (§11).** A follow-up report — *after `f` restores a snapshot, the `m`
window shows `AUX 127.0.0.1:2081` with nothing after it and `unknown` in the chain map, while the
connection works* — was fixed inside this same iteration. §11 carries it, with its own Files and Checks
tables; §2, §4 and §5 are left as they were written and are **not** retro-edited, per this project's rule
for a late-discovered defect.

Base: `HEAD` = `39d4a70` (iteration 51 merged, tree clean). Branch: `main`.
Specification: `nekotui-implementation-chain-handbook-v1.md` (the constitution),
`nekotui-chain-research-v3.md` (motivation), `docs/working/nekotui-rs-iteration-52-working.md` (the
working doc, which carries the reconnaissance, the per-task percentages and the evidence log `E-1`…`E-34`).
Decisions: `ADR-0143` (the ambient proxy) and `ADR-0144` (the liveness probe).

Environment: macOS arm64, Rust 1.99.0, `export PATH="/opt/homebrew/bin:$PATH"`.
Pinned engines, all three used by the measurements: sing-box `1.14.3`, Xray `26.3.27`, usque `4.2.1`
(commit `6aa03fc`), at `target/nekotui-tools/bin/`.

---

## 1. What was done

### 1.1 Item 1 — the MASQUE (`Usque`) tunnel: **not our config**

The task was to find the one `Usque` node in the production catalogue
(`~/Library/Application Support/NekoTUI/catalog-v1.sqlite3`), connect through it directly, and decide
whether the failure is ours. Four measurements, each of which would have caught a different class of
"ours":

| # | Question | Method | Result |
|---|---|---|---|
| E-1 | is the stored pin the real one? | TLS to `162.159.198.2:443`, SNI `consumer-masque.cloudflareclient.com`; SPKI DER compared against `endpoint_pub_key` | **byte-identical** |
| E-2 | is it an ALPN or client-cert problem? | the same handshake across `h2`, `h3`, no ALPN, ± a client certificate (six combinations) | identical in all six |
| E-3 | is the stored registration stale? | a **fresh** registration (`POST /v0a4471/reg`, `PATCH …/reg/<id>`, `key_type=secp256r1`) through the local proxy | the same failure |
| E-4 | does `h3` work? | `usque socks` (default transport) | handshake hang → `http3: parsing frame failed: timeout: no recent network activity` |
| E-5 | does `h2` work? | `usque --http2` | TLS completes, `connect-ip` answers **HTTP 200**, `Connected to MASQUE server` — and **no traffic crosses** |

**Verdict: the tunnel is cut by the network or the provider, not by the product.** A MASQUE tunnel that
is recognisable to DPI is dropped on the path, and every measurement has that shape: the handshake is
refused or the tunnel establishes and then carries nothing. The maintainer's own note anticipated this
(*"если распознаваемый извне dpi детекторами — может резаться реально провайдером"*), and the
measurements agree with it.

**One thing in this area *was* ours, and it is fixed (§1.5).** `usque --http2` builds its transport with
`http.ProxyFromEnvironment`, so on a host with `HTTPS_PROXY` set it dials the **proxy** instead of
Cloudflare and reports `remote endpoint has a different public key than what we trust in config.json` — a
sentence that names the WARP account and is about a proxy the user forgot about. That was a false
negative the product produced, it is measured (E-6), and `ADR-0143` is the fix.

**Not done, deliberately: F-1b.** Surfacing the engine's own last error to the user instead of a generic
start failure is a UX improvement, not a correction — the cause is not ours — and this iteration was
instructed not to overcomplicate. It is recorded in §8 rather than attempted.

### 1.2 Item 2 — the chain compatibility matrix: **196 of 196 cells carry traffic**

The rig is `scripts/chain-matrix.py` (~900 lines), **not product code**, and the maintainer explicitly
allowed that (*"можно и через раст, или для простоты через питон"*). It was built the way a measurement
has to be built:

* It transcribes the product's chain builders and **`--self-check` compares them** against the real ones,
  so the rig measures the product's shape and not a shape of its own invention.
* Every cell is preceded by a **control**: the same node measured **outside** a chain. A cell whose
  control fails is reported `not-run`/`not measured`, never as a failure of the cell.
* `works` means a real HTTP request crossed **both** proxies and came back — not "the process started".
* It strips the ambient proxy variables at import and gives every child `env={}` (the same defect as
  §1.5, met from the other side).

**The result** (`tmp/chain-matrix/matrix.md`, 14 kinds × 14 kinds = 196 cells, 14/14 controls green):

| primary \ aux | socks | shadowsocks | vmess-tcp | vless-tcp | vmess-ws-tls | vless-ws-tls | trojan-tls | vless-vision-tls | vless-reality | hysteria2 | tuic | ss-chacha20-xray | vless-xhttp-xray | vless-vision-udp443-xray |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| **all 14, each as primary** | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ |

Every cell of every row is `works`. The three Xray-backed kinds are included and **measured**, built the
way the product builds them outside a chain — a sidecar plus `dialerProxy` — and that is what makes §10's
N-4 a *scope* statement rather than a physical one.

### 1.3 Item 2 — the `wgx` row, measured in both roles

`wgx` is ordinary WireGuard carried by the Xray sidecar, and the maintainer asked for it explicitly
because production says it works well in a chain. Two smoke runs were made with different WARP account
sets, and **they disagree**, which is itself the finding:

| # | Cell | Run | Result |
|---|---|---|---|
| E-11 | `direct wgx` | A | **`warp=on`** |
| E-12 | `socks → wgx` | A | **`works`** — the WireGuard handshake traversed the chain |
| E-13 | `wgx → wgx` | A | broken — TLS handshake timeout |
| E-15 | `direct wgx-b` | B | **`warp=on`** |
| E-16 | `wgx-b → wgx-b` | B | **`works`** — one registration both sides, nested WARP |
| E-17 | `socks → wgx-b` | B | broken — the same timeout |
| E-18 | `direct wgx` | B | timeout — on an account that answered in run A |

**What settles.** The two positive results are the two that matter and they are real measurements:
`socks → wgx` is **the WireGuard handshake carried through a chain** (UDP to Cloudflare traversed
`chain-hop` → the primary's `chain-in` → the primary's outbound) — `S3`'s live half, measured — and
`wgx-b → wgx-b` is a **WARP node carrying a chain as its Primary**.

**What does not, and a reading this iteration had to withdraw.** Run A's `wgx → wgx` failure was first
explained as structural — "one key, two sessions, nested WARP". Run B then measured **the identical
shape** as `works`. Two identical shapes with opposite results is a **flaky measurement**, not a limit,
and the explanation is withdrawn rather than kept because it was tidy. The `wgx`-in-`wgx` cell is
**open**, and §10 lists it as open rather than as broken.

**The pattern, which is what makes the row flaky rather than unfinished**: the failure is always a
handshake timeout to Cloudflare, always on the second or later use of an account in the same session,
never on the first. A cold WireGuard handshake through a chain inside `PROBE_TIMEOUT = 12 s` is not
generous, and this host's WARP path crosses that line. A single WARP failure is **not** a verdict, and
the rig reports the affected cells as "not measured" rather than as failures.

### 1.4 Item 2 — the two defects the matrix found

**Defect 1 — `allowInsecure`, which made Xray-backed nodes unstartable.** The first full run lost 27
cells to one fixture's failing control:

```
Failed to build TLS config. > The feature "allowInsecure" has been removed and migrated to "pinnedPeerCertSha256".
```

Measured on the pinned binary with `xray run -test` (E-21…E-23): `"allowInsecure": true` is **refused at
start**, `false` and *absent* are `Configuration OK.` Xray 26 removed the key
(`infra/conf/transport_security.go:361` → `PrintRemovedFeatureError`), and its replacements
(`pinnedPeerCertSha256`, `verifyPeerCertByName`) both **pin** the certificate — they set
`InsecureSkipVerify` internally only to run their own check
(`transport/internet/tls/config.go:396-404`). There is no longer any way to say "do not verify".

The product wrote `"allowInsecure": tls.allow_insecure` (`crates/neko-runtime/src/xray/mod.rs:548`), so
**any Xray-backed node imported with `allowInsecure=1` could not start at all** and the user saw only a
generic start failure. Fixed: the key is never written, and `allow_insecure` on an Xray node is refused
**by name**, naming the removed key and the replacement that is not equivalent. Two tests, and both
directions of the refusal are asserted.

**Defect 2 — a policy refusal painted the node red.** This is the maintainer's standing concern, and the
answer is that there *was* one and it was the **only** one. Both measurement paths wrote
`TestStatus::Error` **and patched the row** when `measurement_chain` refused — three lines below a
comment saying *"A refusal here is the policy table's, and it leaves the row's mark alone (`None`)"*.
`table.rs` renders `Error` as a red **`error`**, so a node refused *because it cannot chain* wore the
colour of a node that had been dialled and failed. A user asking "why was this node refused" was shown a
broken node instead of a plan that cannot carry it.

Fixed with one `status_after_a_refused_measurement()` → `None`, used by both sites so they cannot
diverge, and a test that names `Error` as the value it must not be. The refusal is still reported — by
`chain_measurement_guard`, by the enable pre-flight, and by the log line each arm writes — because it is
the **operation's** to report and never the row's.

**And the walk that makes it a claim rather than a hope.** Every `TestStatus::Error` write in `app.rs`
was examined (E-27). Six sites: two are "the row vanished / the read failed" (no row is written at all),
two are `RuntimeCompatibility::Unsupported` (set at **import**, `neko-import/src/normalize.rs:226,240` —
a genuine cannot-run, with a dedicated display at `neko-tui/src/server_details.rs:382`), two are "the
WARP sidecar did not start" (our own machinery failed — honest), and **two were the chain refusal**.
Exactly one class of over-rejection existed, and it is gone.

**The `hysteria2`-as-AUX worry is closed without a change.** Nothing refuses it: `chain_support` answers
`Warned(QuicInChain)` (`M-10`), `measurement_route` returns `Ok(Some(route))`, and the probe runs. The
warning is advice about performance and the measurement is the ordinary chained one — now pinned by
`a_warned_member_is_measured_through_the_chain_rather_than_refused`, so "may be slower" cannot regress
into a red `error` for a node that works.

### 1.5 Item 3 — a live tunnel is asked whether it is still a tunnel

The report was: *after about a day, or after the machine wakes from sleep, a connection through an
Xray-backed Primary (a WireGuard node in the WARP group) hangs; switching node and back fixes it;
sing-box Primaries do not show it.*

**The mechanism, from the code.** A WARP node is not dialled directly: it is a local **sidecar** holding
a long-lived session — a userspace WireGuard session through the pinned Xray (`wgx`), or a MASQUE/HTTP-3
session through `usque` (`mu`) — with a loopback SOCKS port the plan dials. `ADR-0134` gave that
lifecycle one watcher, `try_wait`, which finds a sidecar whose **process** has exited. After a suspend
the process is **alive** and the session is not: `try_wait` returns `Ok(None)`, `exited` reports
nothing, the snapshot keeps saying the plan is applied, and every connection through the node hangs.
"Switching node and back" is the user finding the restart nothing was performing. A sing-box Primary
does not show it because it re-dials per TCP connection — there is no long-lived session to go stale,
which is exactly why the report distinguishes the two engines.

**The fix, four parts, one of which is the load-bearing one.**

1. **Ask the tunnel, not the operating system.** Every applied sidecar is asked the question `warp test`
   already asks: an HTTPS request to `cdn-cgi/trace` **through the sidecar's own SOCKS port**, whose
   answer must say `warp=on|plus`. A TCP connect to the port succeeds against a sidecar whose tunnel is
   dead, and a request that merely succeeds proves only that something answered.
2. **Two questions, two clocks.** `exited` every 2 s tick; the probe every `SIDECAR_PROBE_INTERVAL`
   (20 s), only for the sidecars `exited` did not condemn, and with `SIDECAR_PROBE_STRIKES` (2)
   consecutive failures before it acts — one `Unreachable` is what a congested link or a radio still
   coming back after a wake looks like.
3. **A silent sidecar is stopped before the re-apply — and without this the whole mechanism is a no-op.**
   `up_spec` **reuses** a live process whose spec still matches (`Disposition::Reuse`, guarded by
   `reusable`), and a liveness failure is precisely the case where the spec did **not** change and the
   tunnel did. Re-applying the plan would hand the same frozen session straight back. So the supervisor
   stops exactly the keys the probe condemned — a new `Command::Stop` on the sidecar actor, the
   counterpart of `Retain` (which kills everything unnamed: right for a sweep, wrong for a heal, and it
   would catch a test's sidecar in the blast radius) — and the apply that follows starts a fresh process.
4. **A suspend is visible from inside the process.** `Instant` is the monotonic clock, which **stops
   while the machine is asleep**. So after a wake the supervisor fired on time and read its own
   `last_probe` table as saying "probed three seconds ago", because the hours away are not monotonic
   seconds: a liveness probe added without noticing this would have been correct and still a full
   interval late, every time, in exactly the case it was written for. The supervisor now reads a
   wall-clock gap of more than `SUSPEND_DETECTION_FACTOR × tick` (30 × 2 s = 60 s) as "the machine was
   away" and **forgets** the monotonic schedules, so the first probe after a wake is immediate. The
   threshold is chosen against the product's own apply budget — one command is allowed 40 s, so a tick
   spanning an apply can be 40-odd seconds late with nothing wrong — and a false positive costs one probe
   request while a false negative is the bug.

**The repair is bounded and stated**: immediate first probe, one more strike interval, then an ordinary
`apply_runtime` — so the tunnel is rebuilt within about half a minute of a wake, and within twenty
seconds of a sidecar that goes silent while the machine is awake. A failed probe is reported through
§9's existing `CHAIN_LOG_SIDECAR_RESTARTED` with `reason = "the tunnel stopped carrying traffic"`, so one
query still finds every restart and the reason field separates a liveness restart from a spec-hash or
epoch one.

**`mu` is covered by the same loop.** Both sidecar kinds come from `secrets_from_spec`, both are keyed by
node id, and both are in the applied plan's connection list. The report was about the Xray-backed kind
because that is the one with a WireGuard session; the MASQUE session has the same shape.

### 1.6 Item 1's own half, and `ADR-0143`

`PROXY_ENVIRONMENT` in `neko-platform` holds the eight names Go reads, in both spellings
(`HTTP_PROXY`/`http_proxy`, `HTTPS_PROXY`/`https_proxy`, `ALL_PROXY`/`all_proxy`,
`NO_PROXY`/`no_proxy` — `NO_PROXY` because it is a *modifier* of the same decision). Two helpers read
that one list: `neko_platform::process::without_proxy_environment` for synchronous children and
`neko_runtime::engine_env::without_proxy_environment` for `tokio` ones — the split is forced by the crate
graph (`neko-platform` is the synchronous layer and does not depend on `tokio`), and the async helper
reads the platform constant so the two cannot drift. `env_remove`, not `env_clear`: on Windows a child
with no `SystemRoot` or `PATH` can fail to load its own DLLs, and every engine here is dynamically
linked. Applied at every spawn site — the sing-box supervisor, the Xray sidecar, the WARP sidecar.

---

## 2. Changed and new files

### Modified

| File | What changed |
|---|---|
| `crates/neko-platform/src/process.rs` | `PROXY_ENVIRONMENT` + `without_proxy_environment`; 3 tests, the control first |
| `crates/neko-runtime/src/engine_env.rs` **(new)** | the async twin, reading the platform constant; 2 tests |
| `crates/neko-runtime/src/lib.rs` | `pub mod engine_env;` |
| `crates/neko-runtime/src/supervisor.rs` | strips the proxy environment at the slot spawn |
| `crates/neko-runtime/src/warp/engine.rs` | strips it at the WARP sidecar spawn |
| `crates/neko-runtime/src/xray/mod.rs` | **the `allowInsecure` fix**: the key is never written; `allow_insecure` is refused by name with the removed key and its non-equivalent replacement; 2 tests + a `tls_vless(allow_insecure)` fixture |
| `crates/neko-control/src/chain.rs` | `a_warned_member_is_measured_through_the_chain_rather_than_refused` — a `Warned` member is measured, not refused |
| `crates/neko-control/src/app.rs` | `status_after_a_refused_measurement()` and its two call sites (the refusal no longer writes `Error`); `probe_live_sidecars`; `was_suspended`; the suspend branch in `spawn_sidecar_supervisor`; `SIDECAR_PROBE_INTERVAL`, `SIDECAR_PROBE_STRIKES`, `SUSPEND_DETECTION_FACTOR`; 2 tests |
| `crates/neko-control/src/warp.rs` | `Command::LivePorts` + `Actor::live_ports` + the handle method; `Command::Stop` + `Actor::stop_keys` + the handle method; `retain` now shares the one stop loop |
| `CHANGELOG.md` | the iteration-52 entry |

### New

| File | What it is |
|---|---|
| `scripts/chain-matrix.py` | the measurement rig (not product code); `--self-check` verifies the transcription |
| `docs/working/nekotui-rs-iteration-52-working.md` | the working doc: reconnaissance, per-task percentages, the evidence log `E-1`…`E-34`, the step ledger `R-1`…`R-12` |
| `docs/adr/ADR-0143-an-engine-child-does-not-inherit-the-ambient-proxy.md` | the decision and the measurement behind it |
| `docs/adr/ADR-0144-a-live-sidecar-is-asked-whether-it-is-still-a-tunnel.md` | the liveness decision, including the reuse that makes the stop mandatory |

**Ten new tests** in total: 3 (`neko-platform`), 2 (`neko-runtime`/`engine_env`), 2
(`neko-runtime`/`xray`), 2 (`neko-control`/`app`), 1 (`neko-control`/`chain`).

---

## 3. Architectural decisions

* **`ADR-0143`** — an engine child does not inherit the ambient proxy. One list in the platform crate,
  two helpers, `env_remove` not `env_clear`, applied at every spawn. The rule is stated narrowly and on
  purpose: the list is the set of variables *measured* to move a dial, not a guess at every variable
  that could, and the next one arrives with its own measurement.
* **`ADR-0144`** — a live sidecar is asked whether it is still a tunnel. `exited` asks the operating
  system, the probe asks the tunnel; two strikes, not one; the condemned sidecar is **stopped** before
  the re-apply because `up_spec` would otherwise reuse it; and a suspend is detected off the wall clock
  because the monotonic clock stops while the machine is asleep.
* **The refusal is the operation's to report, never the row's.** A node refused because it cannot chain
  is not a node that cannot work, and the row's result column carries evidence about the node. This is
  the general rule the defect in §1.4 broke.

---

## 4. Checks

Run after the last edit, in the project's order. Every number is from this iteration.

| Check | Command | Result |
|---|---|---|
| formatting | `cargo fmt --all -- --check` | **clean** |
| check, default features | `cargo check --workspace --all-targets --locked` | **clean** |
| check, all features | `cargo check --workspace --all-targets --all-features --locked` | **clean** |
| tests | `cargo test --workspace --locked --no-fail-fast` | **1406 passed / 6 failed / 6 ignored** |
| clippy, by attribution | `cargo clippy --workspace --all-targets --locked` | **0 warnings on added lines** (388 pre-existing at `HEAD`) |
| static verifier | `python3 scripts/verify-static.py` | **205 passed / 0 failed / 1 warned** |
| rig self-check | `python3 scripts/chain-matrix.py --self-check` | **ok** — the transcription matches the product's builders |

**Baselines and what moved.** Iteration 51 was `1396 / 6 / 6`; this iteration is `1406 / 6 / 6`, so
**+10 passed and no regressions** — and the 10 are exactly the new tests listed in §2. The 6 failures are
environmental and identical to the baseline: every one is `ps failed: Operation not permitted (os error
1)` (`identity`, `owner_lock`, `warp::engine`), which the sandbox refuses. The static verifier is
unchanged at `205 / 0 / 1` — the one warning is the repository-hygiene notice about `dist`/`target`/`.git`
and is expected in a working tree.

**Clippy, judged the way this project judges it.** The tree is **red at `HEAD`** (388 `-->` sites), so
pass/fail says nothing. The check is attribution: every `--> path:line` in the output was mapped against
`git diff -U0`'s added ranges for that path, and the added set is **empty**. The first pass found five
warnings on added lines (`format_push_string`/`write_with_newline` in a test helper, `doc_markdown` on
one word, two `elidable_lifetime_names`, one `collapsible_if`); all five were fixed rather than allowed,
and the re-run is clean.

---

## 5. Exact commands to build, run and verify

```sh
export PATH="/opt/homebrew/bin:$PATH"
cd /Users/user/Dev/nekoray_tui4_rust

# This iteration's own pieces.
cargo test -p neko-platform --lib process
cargo test -p neko-runtime --lib engine_env
cargo test -p neko-runtime --lib xray
cargo test -p neko-control --lib

# The full gate.
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo check --workspace --all-targets --all-features --locked
cargo test --workspace --locked --no-fail-fast
cargo clippy --workspace --all-targets --locked      # judge by attribution, not by exit code
python3 scripts/verify-static.py
python3 scripts/chain-matrix.py --self-check

# The measurement, if it is ever re-run (needs the pinned engines and, for the wgx row, two WARP
# accounts in tmp/chain-matrix/warp-nodes.json, mode 0600).
python3 scripts/chain-matrix.py --kinds socks,vless-tcp,hysteria2 --out tmp/chain-matrix/cells.json
```

---

## 6. Known limitations

1. **The `wgx`-as-Primary-against-an-ordinary-public-AUX cell is not measured** — the production shape.
   It is unmeasurable on one machine because an AUX dials *its own server* through the chain, so that
   server has to be on the public internet, and the only public-server kind this rig can build is `wgx`
   itself. The one public SOCKS node in the catalogue (`45.144.54.40:1080`) is **dead** (measured:
   `nc -z` refused, `curl --socks5-hostname` → `Couldn't connect`). Needs a stand or a public node.
2. **`wgx → wgx` is open, not broken** (§1.3). Two runs of the identical shape disagreed.
3. **The post-sleep repair is not reproduced live.** It needs a stand where a machine is suspended with
   a live `wgx` Primary. The two halves that can be pinned without one are pinned, and the causal claim
   rests on the code paths.
4. **A live TUN beside a chain is unmeasured.** `RESTORE_CAPS.tun_with_chain` is `false`, so a *restore*
   of such a snapshot skips the TUN with `SkipReason::ChainTunDisabled`; whether a TUN can ride a chain
   in ordinary use is the `S-TUN` spike and was not run here.
5. **The transport axis is held at one representative per protocol.** The backend axis is what decides
   chainability, so one Xray marker per protocol exercises it; a second transport per protocol would
   multiply the cells without changing the answer.
6. **F-1b is not done** — the engine's own last error is still not surfaced to the user (§1.1).
7. **`XrayRequired` as an AUX is still refused by policy** (§10, N-4), and that is a deliberate scope
   decision rather than an unfinished one.

---

## 7. What the next iteration should do

1. **Re-measure the cells the two fixes touch**, on a stand: the three Xray-backed kinds as AUX *and* as
   primary after the `allowInsecure` fix, and a chained measurement of a node the policy refuses (to see
   the row keep its verdict rather than go red). This is `R-11`, the only open ledger row besides the
   report itself.
2. **Close `wgx`-in-`wgx`** with a repeated measurement, and settle whether the flakiness is the account,
   the `12 s` budget, or this host's path — the rig already distinguishes "not measured" from "broken",
   so it is a matter of enough attempts.
3. **The `S-TUN` spike**, which is the last thing standing between `RESTORE_CAPS.tun_with_chain` and
   `true`.
4. **`chain.*` events** (report 49 §11.3) — still the oldest open item in the chain subsystem, and the
   reason a user's "why did my chain do nothing" question is answered by the footer rather than by the
   log.
5. **PR C — the Xray-backed AUX.** §1.2 is the config half of its evidence; what remains is a sidecar
   lifecycle per AUX, which is a design change and not a bug fix.
6. **F-1b**, if the maintainer wants the MASQUE failure to be self-explaining.

---

## 8. Overall readiness

### 8.1 By the three items of this iteration — ≈ 90 %

| Item | Ready | What is missing |
|---|---|---|
| 1 — MASQUE | **85 %** | the verdict is measured and the one part that was ours is fixed; F-1b (the engine's own error) is not started, and nothing else about this tunnel is ours to fix |
| 2 — the matrix | **85 %** | 196/196 measured, both `wgx` roles measured, both defects found and fixed with tests; missing: the `wgx`-primary/public-AUX row, `wgx`-in-`wgx`, and a re-measurement after the fixes |
| 3 — post-sleep | **85 %** | located, explained, fixed, tested in both testable halves; missing: the live reproduction |

### 8.2 By chain functionality — ≈ 97 % of the MVP, ≈ 70 % of a shippable 0.2.0

The matrix moved the first number up by making it a **measurement** rather than a survey: chain mode is
no longer "we believe every protocol chains" but "196 of 196 cells carried traffic, and the three things
that do not chain are named with their reasons". The second number is dominated by the same two items it
has been dominated by since iteration 49 — **Шаг 5 (hardening/chaos/manual Linux)** and **the
two-platform smoke** — which together are the whole remaining gap to 0.2.0 and both of which need a
stand.

### 8.3 What is left, in the order it should be taken

1. The stand: re-measurement, `wgx`-in-`wgx`, the post-sleep reproduction, `S-TUN`, Шаг 5, the
   two-platform smoke. Six items, one prerequisite.
2. `chain.*` events — the only *code* item in this list that is not a stand item.
3. PR C and F-1b — both optional, both scoped, neither a defect.

---

## 9. Late section — the two questions the maintainer asked, answered directly

**"Only what genuinely cannot work must be rejected."** Checked, and the answer is that exactly one
class of over-rejection existed: the chain refusal in both measurement paths wrote `TestStatus::Error`
and patched the row (§1.4). It is fixed, tested, and the walk that produced the claim is recorded (E-27).
Every other `error` a row can carry is either "the node's spec cannot be built by the pinned engine"
(set at import, with its own display) or "our own machinery failed to start".

**"`hysteria2` as an AUX: the warning is fine, but if it can be launched, the tests must launch it
correctly rather than give `error`."** It can, and it does: nothing refuses it, the route is returned,
and the probe runs. That is now a test rather than a reading.

**"WARP edge cases that are hard to measure: record what is known and flag the rest."** §1.3 records
both runs in full, §6 flags the three unsettled cells, and §10 lists the one `wgx` cell as **open**
rather than broken — including the reading this iteration withdrew when the second run contradicted it.

---

## 10. What provably cannot run in a chain, and why

Requested explicitly, "with no blind spots". The list is short, and that is the result rather than an
omission: **196 of 196 measurable cells carry traffic**, so everything that cannot chain is either an
engine's own limitation or a scope decision that is *not* physical. Each entry says which, because the
two are fixed differently.

| # | Combination | Verdict | Why | Kind |
|---|---|---|---|---|
| **N-1** | `mu` (Usque/MASQUE) as an **AUX**, behind any primary | **impossible** | The engine has **no upstream-proxy option at all** — `usque socks --help` (measured, v4.2.1 `6aa03fc`) offers no `--proxy`, no `--socks`, nothing; its only path to a network through a proxy is `http.ProxyFromEnvironment` in HTTP/2 mode, which is the variable `ADR-0143` now strips. No argv, config key or environment can point it at `chain-in`. This is `ChainBlock::Mu`, and the refusal text already names the alternative (a WireGuard node). | **engine** |
| **N-2** | `wgx` as an AUX behind a **`wgx` primary**, both sides on the **same WARP account** | **open — not settled** | Run A broke (handshake timeout); run B measured the identical shape as `works`. The first explanation ("one key, two sessions") is **withdrawn** — see §1.3. A flaky measurement, not a proven limit. | **unsettled** |
| **N-3** | A node whose **server is not publicly reachable** as an AUX behind a WARP primary | **not routable** | An AUX dials *its own server* through the chain, so that dial leaves via the primary's public egress. A server reachable only from this machine (a loopback fixture, a LAN node) is therefore unreachable from the WARP edge. In production every AUX server is on the public internet; this becomes a real limit only for a user chaining to a LAN-only node. | **topology** |
| **N-4** | The three Xray-backed kinds (`ss-chacha20-xray`, `vless-xhttp-xray`, `vless-vision-udp443-xray`) as an **AUX** | **refused by policy — but it works** | `chain_support` answers `Unsupported(XrayRequired)` and the coordinator refuses an Xray-backed AUX outright. §1.2 measured all three **carrying traffic** built the way the product builds them outside a chain (a sidecar plus `dialerProxy`), so this is a **scope** decision (handbook `§15.2`, "PR C") and not an impossibility. Implementing it is a sidecar lifecycle per AUX. | **scope** |
| **N-5** | **Restoring a saved snapshot** that has both a TUN and the chain | **skipped by policy** | `RESTORE_CAPS.tun_with_chain` is `false`, so `plan_restore` skips the TUN with `SkipReason::ChainTunDisabled` (`neko-domain/src/layer.rs:669`) until the `S-TUN` spike. This is a **restore** gate, not a claim that a TUN cannot ride a chain in ordinary use — the chain policy table has no TUN block at all (`ChainBlock` is `Mu`, `XrayRequired`, `WgDisabled`). Flagged **unmeasured**: a live TUN-beside-a-chain run is a stand item. | **gate** |

**Everything else is measured `works`.** In particular every one of the 196 cells of §1.2 — all 14
protocol/backend kinds as primary and as AUX, including `hysteria2` and `tuic` (QUIC, `Warned`) on both
sides — carried a real HTTP request across both proxies and back.

---

## 11. Late section — the `m` window could not name a restored snapshot's servers

**Reported after the first pass**, from a screenshot taken on the owner's build:

> *"in the connections modal (`m`) it sometimes does not show which servers are connected — at the top
> there is nothing at all, and in the chain it says `unknown`, though the addresses should be there. The
> connections work fine (through the ports opposite which it is empty, like 2081, the connection goes
> correctly through the chain as it should). It happens, for example, if you restore an old snapshot with
> `f`."*

**It is one defect seen from two sides, and it is not a chain defect.** The window resolves a server id
through the catalogue — which holds **one** group's rows — and, as a fallback, through what this session
has already seen (`seen_endpoints`, added for the earlier `unknown`-Primary report). A snapshot stores
**ids**: `RuntimeSnapshot.applied.connections`, `ChainSnapshot.primary` and `ChainSnapshot.members` are
all `ServerId`s, and no endpoint travels with them. After `f`, the groups those ids belong to may never
have been opened since the process started, so neither source could answer. The Primary was the one row
that *did* resolve — `traffic_connection` covers it, because the graph header needs it — and the AUX was
the one that did not. **That asymmetry is why the report reads like a chain bug.**

The screenshot is the evidence, and it is unambiguous once cropped: `PRIMARY 127.0.0.1:2080 →
162.159.192.10 [RU, Moscow] (WARP)` on one line and `AUX 127.0.0.1:2081` on the next — the port is
printed, the designation is empty — with `You → 102.159.192.10:2408 → unknown → destination` above it.

### What changed

| File | What changed |
|---|---|
| `crates/neko-tui/src/state.rs` | `seen_labels: HashMap<ServerId, TrafficConnectionMeta>` — the **second** session memory, because a host and a port are not a label; `remember_endpoint()` and the free `insert_remembered_server()`, the single place both memories are written; `unresolved_runtime_servers()` — the ids the runtime names that this session cannot name itself, deduplicated across connections, the chain Primary and its hops; `group_label()` — one composer for a group's display name, replacing four copies of the same fallback; `connection_meta()` — one composer for the header's metadata, shared with the `m` window's remembered labels. `remember_endpoints()` now writes through the same single place. |
| `crates/neko-tui/src/modal/mod.rs` | `slot_designation()` falls back to `seen_labels` between the catalogue and the Primary's live snapshot, so a slot row names a server whose group is not on screen. |
| `crates/neko-tui/src/app.rs` | `ensure_traffic_connection_meta()` keeps the Primary's header metadata **and** remembers the row it read; the new `resolve_runtime_servers()` wraps it and resolves every remaining id through the existing `server_details` call. All three call sites (bootstrap, `RuntimeChanged`, `ProfilesChanged`) now go through it. |
| `CHANGELOG.md` | a new subsection under the iteration-52 entry |

### Why it is shaped this way

* **It runs where the runtime snapshot lands, not on the draw path and not on the keystroke path.** The
  runtime event is rare, and the Primary's metadata was already resolved there by a bounded
  `server_details` call — so this adds one compact read per id the session has never seen and nothing at
  all to a frame. `m` still opens without awaiting anything, which is the property that window was
  fixed for.
* **The Primary is read once, not twice.** `ensure_traffic_connection_meta` now remembers the row it
  fetched, so the general pass that follows sees it as already resolved.
* **Two memories, written in one place.** The chain map asks for `host:port`; the slot row asks for
  `endpoint [country, city] (group)`. A resolver that filled one and forgot the other would leave the
  same server half-named — the reported defect's exact shape, one section lower down — so
  `insert_remembered_server()` is the only writer.
* **An unreadable id is skipped, not invented.** A server deleted since the snapshot was taken leaves
  the hole it really has, which is what `slot_designation`'s contract already promised.

### Checks

Re-run after the last edit of §11, in the project's order.

| Check | Command | Result |
|---|---|---|
| formatting | `cargo fmt --all -- --check` | **clean** |
| check, default features | `cargo check --workspace --all-targets --locked` | **clean** |
| check, all features | `cargo check --workspace --all-targets --all-features --locked` | **clean** |
| tests | `cargo test --workspace --locked --no-fail-fast` | **1411 passed / 6 failed / 6 ignored** |
| clippy, by attribution | `cargo clippy --workspace --all-targets --locked` | **0 warnings on added lines** (388 pre-existing at `HEAD`) |
| static verifier | `python3 scripts/verify-static.py` | **205 passed / 0 failed / 1 warned** |

**`1406 → 1411`, and no regressions.** The +5 are the new tests below; the 6 failures are the same
environmental `ps failed: Operation not permitted (os error 1)` in `identity`, `owner_lock` and
`warp::engine` as in §4. The clippy log was re-generated after the last edit and its mtime checked
against the sources' — the stale-log trap this project has been bitten by before.

### The tests, and the probe that proves they are not vacuous

| Test | Where | What it pins |
|---|---|---|
| `a_restored_plan_names_the_servers_it_could_not_before` | `state::endpoint_cache_tests` | the predicate (`unresolved_runtime_servers`) on **both** sides of the round trip, for the applied connections **and** the chain's Primary and hops |
| `one_resolved_row_fills_both_memories` | `state::endpoint_cache_tests` | that one call fills the endpoint **and** the label, and that the group name is trimmed as the header prints it |
| `a_group_that_cannot_be_named_falls_back_to_its_id` | `state::endpoint_cache_tests` | the one `group_label` fallback: absent group, blank name, named group |
| `a_restored_aux_is_named_once_the_session_has_resolved_it` | `modal::tests` | the **reported symptom**, on the rendered row: `AUX 0.0.0.0:2081 · LAN` before the resolution and `AUX 0.0.0.0:2081 → edge2.example.com [NL] (All Config Premium) · LAN` after — with the Primary named throughout, which is the asymmetry of the report |
| `an_aux_from_another_group_is_resolved_rather_than_unknown` | `modal::chain_map_render_tests` | the chain map's half: `You → 203.0.113.10:443 → 198.51.100.7:8443 → destination`, and no `unknown` anywhere |

**The probe.** The label write in `insert_remembered_server()` was temporarily disabled and the suite
re-run: `a_restored_aux_is_named_once_the_session_has_resolved_it` and
`one_resolved_row_fills_both_memories` **failed**, while
`an_aux_from_another_group_is_resolved_rather_than_unknown` **passed** — which is the two halves being
covered separately and on purpose (the chain map needs the endpoint, the slot row needs the label). The
probe was reverted and the suite re-run green.

### What is *not* covered here, stated rather than implied

The screenshot shows the port with an empty tail. If the maintainer also sees a genuinely **empty
block** — no `PRIMARY`/`AUX` rows at all — that is a different predicate: `connection_rows` filters on
`runtime_slot_ready`, which requires the slot to be applied `Running` **and** observed ready, so a
connection whose readiness has not been observed yet is not drawn. That is the documented contract (the
header reads the same predicate) and it was **not** changed here, because the evidence for it is absent
and changing it would make the window claim a connection it cannot corroborate. **Ask for a second
screenshot if that is what was seen**; it is a different fix.
