# Iteration 62 — a SOCKS5 client of the product resolves the destination name on the right side of the tunnel

**Status:** `SUCCESS` (both reported halves fixed and measured on the maintainer's live Windows
machine; workspace tests, `fmt`, and the static verifier green).
**Base:** `c43d4b5` (merge of iteration 61 into `main`; the tree was clean).
**Branch:** none — the changes are in the working tree, uncommitted.
**Working document:** `docs/working/nekotui-rs-iteration-62-working.md`
**Records:** `ADR-0164` (a SOCKS5 client of a WARP node resolves the name through the tunnel),
`ADR-0165` (the product starts the native Windows carrier, and `ensure_daemon` returns the carrier that
answered).
**Artifact:** none rebuilt. The measurements ran against the maintainer's `just run-package` bundle
that was already running; the fix is verified by running the **product's own plan config plus the
exactly emitted rule** on that same machine (below).

---

## 1. The assignment, and where it ended

The report: after iterations 60/61, on Windows YouTube did not work through the product's SOCKS5 ports
— neither the WARP group (`127.0.0.1:2080`, WireGuard with the Xray backend) nor a zapret exit
(`127.0.0.1:2081`). TUN mode worked, `2ip.ru` worked, macOS was fine. The maintainer suspected the
ownership change of 60/61 and the LAN-share port work of 59–61.

| # | Task | State |
| --- | --- | --- |
| 1 | Establish by measurement what actually fails over SOCKS5 | **done** — §2; the failure is a name, not a tunnel |
| 2 | Decide whether 59–61 caused it | **done** — refuted with evidence (§2.1); the defect is older and structural |
| 3 | A SOCKS5 client of a WARP node must reach a name the local resolver cannot answer | **done** — `ADR-0164`; measured `www.youtube.com` → 200 |
| 4 | The same for an AUX that is a WARP bridge | **done** — own resolver + own rule per sidecar AUX |
| 5 | The zapret container path: why a desynced host breaks | **done** — `ADR-0165`; the exit was on Docker Desktop; measured 200 on the native carrier |
| 6 | Nothing that worked regresses | **done** — ordinary plans byte-for-byte; 1567 tests, 0 failed |
| 7 | Artefacts | **done** — two ADRs, CHANGELOG, two architecture notes, working document, this report |

---

## 2. Diagnosis

### 2.1 Not the ownership change, and not the LAN-share ports

Iteration 60 changed the *control layer* (probe slot allocation, the host-engine fallback gate, the
group's presence predicate); iteration 59 changed the console owner and added the LAN publisher.
Neither touches the sing-box config a SOCKS listener is served from, and the reported failure
reproduces with the listener bound to `127.0.0.1` and `share_lan` off. The regression is not theirs.

What actually happened is older and structural, and it became visible when this network started
answering `www.youtube.com` with NXDOMAIN.

### 2.2 The WARP half: a name resolved outside the tunnel (`ADR-0164`)

| Probe (live machine, `127.0.0.1:2080`) | Result |
| --- | --- |
| `curl -x socks5://… --resolve www.youtube.com:443:142.251.151.4` | **200** in 0.64 s — the tunnel is fine |
| `curl -x socks5h://… https://www.youtube.com/` | TLS failure in ~15 ms |
| `nslookup www.youtube.com` / `Resolve-DnsName` | **NXDOMAIN**; `i.ytimg.com`, `2ip.ru` resolve |
| the same through the sidecar directly (`:62405`) | identical — sing-box is not the resolver |
| the sidecar's log | `accepted tcp:www.youtube.com:443 [warp-in -> warp]` — the **name** reaches Xray |
| the same with a name that exists nowhere | identical reset |

Xray's `wireguard` outbound resolves a destination name with the core DNS client
(`proxy/wireguard/client.go`, pinned `26.3.27`), and that client is the OS resolver when the config has
no `dns` block (`core/xray.go` → `localdns.New()`). A `dns` block cannot fix it without leaking the
query: Xray's DNS transports dial through `internet.DialSystem` (`app/dns/nameserver_doh.go`), i.e.
outside the tunnel. TUN never showed the defect because `hijack-dns` + the `remote` DoH server resolve
the name for the application, so the sidecar only ever sees an address.

**Fix.** For a node whose plan entry is a bridge to a sidecar this process owns, sing-box now resolves
the destination first, through the DoH server it already emits (`detour: proxy`), with a
non-terminating rule scoped to that listener:

```json
{"inbound":["socks-in"],"action":"resolve","server":"remote","strategy":"prefer_ipv4"}
```

An AUX that is a bridge gets its own resolver (`aux-remote-N`, `detour: aux-proxy-N`) and its own rule;
an ordinary node still receives the **name** so the far end resolves it.

### 2.3 The zapret half: the exit was on Docker Desktop (`ADR-0165`)

Through `:2081` (strategy `general ALT9 [flowseal]`, argv byte-identical to upstream):

| Host | Direct | Through `:2081` | In a hostlist |
| --- | --- | --- | --- |
| `www.google.com` | 200 | **200** | no |
| `2ip.ru` | 404 | **404** | no |
| `fonts.googleapis.com` | 200 | **TLS error** | yes |
| `www.gstatic.com` | 204 | **TLS error** | yes |
| `www.youtube.com` | — | **TLS error** | yes |

`SEC_E_MESSAGE_ALTERED` / `SEC_E_DECRYPT_FAILURE` means the *server* built its handshake from a
different transcript — the "fake" segment was accepted by the real endpoint instead of being dropped.
The exit was running in **Docker Desktop's** engine (`docker info` → `docker-desktop`), which the
project's own records exclude as a carrier because it terminates the container's TCP in userspace. The
native socket the carrier rules name (`/run/nekotui-docker/docker.sock`) was not running.

Proved by changing nothing but the carrier — same bundle, image, strategy, client:

| Host | Docker Desktop (`:2081`) | native WSL `dockerd` (`:2085`) |
| --- | --- | --- |
| `www.youtube.com` | TLS error | **200** |
| `i.ytimg.com` | TLS error | **204** |
| `fonts.googleapis.com` | TLS error | **200** |
| `2ip.ru` | 404 | **404** |

**Fix.** `Carrier::ensure_daemon` now starts the native `dockerd` on Windows too (inside a running WSL2
distribution, at the ecosystem tier's own socket, `setsid nohup`, 30 × 1 s poll), and returns
`Option<Carrier>` — the carrier that answered — so the caller stops asking the Desktop it merely
detected whether the exit image is built. Nothing is started by a read, only by the path that starts an
exit (`ADR-0044`, `ADR-0150`).

---

## 3. Changed and new files

| Path | Change |
| --- | --- |
| `crates/neko-runtime/src/singbox/compiler.rs` | `REMOTE_DNS_TAG`/`DNS_STRATEGY`; `remote_doh(tag, detour)` as the one definition of the encrypted resolver; `compile_plan` computes `primary_is_sidecar`; `single_config` emits the `resolve` rule for that bridge; `compile_aux` emits a per-bridge resolver + `resolve` rule; three tests and the `ConnectionShape` fixture |
| `crates/neko-runtime/src/coordinator.rs` | the primary's bridge is recorded in `sidecar_nodes` where it is made, so the compiler sees the fact |
| `crates/neko-runtime/src/zapret/carrier.rs` | `NATIVE_DOCKERD_SOCKET`, `dockerd_bootstrap_script`, `ensure_wsl_daemon`, `running_wsl_distros`; `ensure_daemon` → `Option<Self>` and the Windows arm; one test |
| `crates/neko-control/src/zapret.rs` | both `ensure_daemon` callers rebind to the carrier that answered |
| `scripts/verify-static.py` | the “primary DNS remote resolver detours through proxy” invariant follows the value into `remote_doh` instead of the literal it used to sit beside |
| `docs/adr/ADR-0164-…-resolves-the-name-through-the-tunnel.md` | **new** |
| `docs/adr/ADR-0165-the-product-starts-the-native-windows-carrier.md` | **new** |
| `docs/working/nekotui-rs-iteration-62-working.md` | **new** — measurements, hypotheses, plan, check log |
| `docs/architecture/nekotui-warp-integration-supplement-v2.md` | the sidecar's name resolution and where it is now decided |
| `docs/architecture/zapret-container-router-handbook.md` | the Windows carrier, measured: Docker Desktop vs. the native WSL `dockerd` |
| `CHANGELOG.md` | iteration 62 block |
| `docs/iteration_reports/nekotui-rs-iteration-62-report.md` | this report |
| `ITERATION-62-COMMIT.txt` (repository root) | **new, deliberately untracked** — the commit message text, requested by the maintainer; nothing is committed |

---

## 4. Verification

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | **pass** |
| `cargo check --workspace --all-targets --locked` | **pass** |
| `cargo test --workspace --locked --no-fail-fast` | **pass** — 1567 passed, 0 failed, 8 ignored across every suite (the 10 environmental failures earlier iterations recorded — `identity`/`owner_lock`, `warp::engine`, `zapret::lan_relay` — all pass on this machine now) |
| `cargo test -p neko-runtime --lib singbox::` | 26 passed |
| `cargo test -p neko-runtime --test chain_golden` | 9 passed — the byte-for-byte chain contract holds |
| `cargo test -p neko-runtime --lib zapret::carrier` | 25 passed |
| `python scripts/verify-static.py` | 235 passed, 0 failed, 1 standing warning (build caches present) |

### 4.1 Live verification of the WARP half

The product's own `primary-1.json` (its live plan, sidecar on `62405`) plus **the exact rule the
compiler now emits**, run on port `2082` with the bundled sing-box 1.14.3 against the live WARP
tunnel:

| Request through `socks5h://127.0.0.1:2082` | Result |
| --- | --- |
| `https://www.youtube.com/` | **200** in 0.64 s |
| `https://i.ytimg.com/generate_204` | **204** |
| `https://2ip.ru/` | 404 (unchanged) |

The log shows the DoH query going out through the socks outbound to `1.1.1.1:443` and the connection
then dialled to a real Google address (`142.251.156.4:443`) — the name resolved inside the tunnel.

### 4.2 Live verification of the zapret half

The same exit bundle was started on the native `dockerd` the product now brings up, published on
`127.0.0.1:2085`, with the identical bundle mount and capabilities: `www.youtube.com` **200**,
`i.ytimg.com` **204**, `fonts.googleapis.com` **200**, `2ip.ru` 404. The test container was removed
after the measurement.

### 4.3 Manual steps for the maintainer (what a packaged build still needs)

1. `just package-windows`, then `just run-package`.
2. With the WARP group on the Primary, `curl -x socks5h://127.0.0.1:2080 https://www.youtube.com/`
   from the browser — YouTube must open; `2ip.ru` must still work.
3. Start a zapret exit (`+` on a strategy). The first start on a cold WSL distribution may spend up to
   ~35 s bringing the native carrier up; `docker -H unix:///run/nekotui-docker/docker.sock ps` must
   show the exit, and `netstat` on the host must show its published port. The same browser check must
   pass.
4. Restart the PC and repeat 3: the exit start must bring the carrier up itself — no `just`, no
   `scripts/zapret-ctr.ps1`.
5. `shift+<n>` on 14 more AUX slots beside a running test: each exit is one container and the test's
   probe stays on the top slot (`2095`).

---

## 5. What was not done, and the limits

* **A Desktop-only machine still starts a Desktop exit.** Detection now starts the native carrier on
  the start path, but a machine where that cannot come up (no WSL2, no installed daemon) still falls
  back to the `docker` on `PATH`, and such an exit will not desynchronise. Refusing it outright is a
  separate decision with a real cost (it removes the only carrier some machines have); it is recorded
  as the next step in `ADR-0165` rather than decided there. The honest statement in the report is that
  a Desktop exit is not a working exit on Windows.
* **The 59–61 suspicion is refuted, not “fixed”.** Nothing in those iterations was reverted: the
  measurements show they are not the cause, and reverting working code to satisfy a hypothesis would
  be worse than the bug.
* **The WARP half lives in sing-box's plan.** A node measured through `compile_test_config` is
  unchanged: its probe hosts resolve locally, so a measurement never showed this defect and still does
  not cover it. A measurement through a poisons-like name is not part of the probe set.
* **The zapret strategy argv is untouched.** If a strategy itself is wrong, no product change fixes it;
  both halves of this report were fixed at the layer that was wrong.
* **Environment notes (honest, because the machine was used for measurements):** a native `dockerd`
  was started inside the Ubuntu WSL distribution and is **left running** — it is exactly the carrier the
  product now brings up itself, and stopping it would return the machine to the broken state. The
  distribution's own `docker.service` took `/var/run/docker.sock` back after `wsl --terminate Ubuntu`
  during the carrier investigation; Docker Desktop answers on its Windows pipe as before and its WSL
  integration was restarted by the maintainer. No product configuration, store or exit bundle was
  edited — only read. `dist/` was not rebuilt, so it does not carry this iteration's fix.

---

## 6. What matters for the next iteration

1. **A bridge resolves its own names.** Any new outbound that is a local bridge to a process we own
   must appear in `sidecar_nodes`; the compiler uses that list to decide resolution, and a bridge it
   does not name silently keeps the poisoned path.
2. **Never resolve for an ordinary node.** The domain is the far end's to resolve (`CD-08`, `ADR-0131`);
   the `resolve` rule is scoped to a listener, not to the plan.
3. **`ensure_daemon` returns a carrier, not a boolean.** A start that switches carriers must hand the
   new one back, or the image and bundle are asked of the wrong daemon.
4. **Never write a distribution's default docker socket.** It belongs to Docker Desktop's integration;
   the product's daemon has its own path and a test that keeps it there.
5. **The Desktop fallback is the open question.** A user on a Desktop-only machine gets an exit that
   answers and cannot desynchronise. Decide it deliberately: refuse with guidance, or keep the fallback
   and say so in the interface.
6. Next free ADR number: **0166**.
