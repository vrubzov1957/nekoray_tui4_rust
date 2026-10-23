# Iteration 62 — a SOCKS5 client of a WARP node resolves the destination name inside the tunnel

**Started:** 2026-10-24
**Base:** `c43d4b5` (merge of iteration 61 into `main`); the tree was clean at the start.
**Assignment source:** the maintainer's report after 60/61 — on Windows, YouTube does not work through
the product's SOCKS5 ports, neither through the WARP group's tunnel (WireGuard with the Xray backend,
port 2080) nor through a zapret exit (port 2081). TUN mode works. Simple sites (`2ip`) work through
SOCKS. macOS is unaffected. The maintainer suspects the ownership change of 60/61 and the LAN-share
port work of 59–61.

---

## 1. The assignment, split, with a criterion per item

| # | Item | Done when |
| --- | --- | --- |
| 1 | Establish what actually fails on Windows over SOCKS5, by measurement, not by the report | A table of `client → port → host → result` from the live machine, with the exact curl/sing-box/xray/nginx-free command lines |
| 2 | Decide whether 59–61 caused it (ownership, LAN-share ports) | Each of the two suspected changes is either confirmed as the cause with evidence, or excluded with evidence |
| 3 | Make a SOCKS5 client of a WARP node reach a host whose name the local resolver cannot answer | `curl -x socks5h://127.0.0.1:2080 https://www.youtube.com/` returns 200 on the live machine **and** a unit test pins the emitted config |
| 4 | The same for an AUX that is a WARP bridge | Compiler test: the AUX config carries a tunneled resolver + resolve rule scoped to its own inbound |
| 5 | The zapret container path: find why a desynced host breaks | Measured attribution: carrier, strategy argv, packet path; a doc/report statement that names the cause and the limit |
| 6 | Nothing that worked regresses | `chain_golden.rs` byte-for-byte assertions hold; ordinary (non-sidecar) nodes render unchanged; workspace tests green |
| 7 | Artefacts | ADR, CHANGELOG, handbook, working document, iteration report |

## 2. Code map

| Path | Role in this iteration |
| --- | --- |
| `crates/neko-runtime/src/singbox/compiler.rs` | **the fix** — primary/AUX sing-box config: inbounds, outbounds, DNS, route rules |
| `crates/neko-runtime/src/coordinator.rs` | bridges the primary spec to its Xray sidecar; must record that bridge in `sidecar_nodes` |
| `crates/neko-runtime/src/warp/xray_wg.rs` | the WARP sidecar's own Xray config (the process that resolves a name too early) |
| `crates/neko-runtime/src/xray/mod.rs` | `synthetic_socks_spec`, sidecar lifecycle |
| `crates/neko-runtime/tests/chain_golden.rs` | the byte-for-byte contract that must survive |
| `crates/neko-runtime/src/zapret/{exit,carrier,lan_relay}.rs` | the zapret container: its sing-box document, the carrier choice, the LAN forwarder |
| `crates/neko-control/src/app.rs` | `load_runtime_specs`: which connection got a sidecar (`sidecar_nodes`) |

## 3. Hypotheses about the SOCKS failure, and what measurement said

All measurements were taken on the maintainer's Windows machine with their `just run-package` build
running: sing-box `primary-1.json` on `127.0.0.1:2080`, its Xray sidecar on `127.0.0.1:62405`, the
zapret exit (container `nekotui-zapret-exit-2081`, published `127.0.0.1:2081`) up, TUN off.

| # | Hypothesis | Test | Result |
| --- | --- | --- | --- |
| H1 | The tunnel is broken | `curl -x socks5://127.0.0.1:2080 --resolve www.youtube.com:443:142.251.151.4 https://www.youtube.com/` | **200 in 0.64 s** — the tunnel carries YouTube |
| H2 | The name cannot be resolved locally | `nslookup www.youtube.com`, `Resolve-DnsName` | **NXDOMAIN** from 8.8.8.8 *and* from the Windows resolver; `i.ytimg.com`, `googlevideo.com`, `2ip.ru` resolve |
| H3 | The SOCKS path resolves the name locally instead of remotely | `curl -x socks5h://127.0.0.1:2080 https://www.youtube.com/` (domain) vs. the same IP | domain → TLS failure in ~15 ms; IP → **200**. Directly against the sidecar (`62405`): identical, so sing-box is not the resolver |
| H4 | sing-box forwards the domain to the sidecar | Xray sidecar `engine.log` | `accepted tcp:www.youtube.com:443 [warp-in -> warp]` — the domain reaches Xray |
| H5 | Xray's `wireguard` outbound resolves with the OS resolver | source of the pinned `v26.3.27`: `proxy/wireguard/client.go` `h.dns.LookupIP(...)`; `core/xray.go` falls back to `localdns.New()` when the config has no `dns` block | confirmed: the sidecar has no `dns` block, so the name is resolved **outside** the tunnel, by the poisoned local resolver |
| H6 | An unresolvable name is exactly what we see | `curl -x socks5h://127.0.0.1:62405 https://nonexistent-xyz123.example/` | same 15 ms reset as YouTube — i.e. YouTube is treated as a name that does not exist |
| H7 | TUN works because it hijacks DNS | config `primary-1.json` + `compiler.rs` (`hijack-dns`, `remote` DoH over the proxy) | confirmed by construction: TUN gives the browser a real IP, the sidecar then only sees an IP |
| H8 | `sniff`/`hijack-dns` exist only for `tun-in` | `grep -n "hijack-dns" compiler.rs` | only `tun-in`; the SOCKS inbound has no resolver of its own |

**Conclusion (items 1–2):** the failure is *not* the ownership change of 60/61 and not the LAN-share
port work of 59/60 — neither touches the config the SOCKS listener is served from. The defect is older
and structural: **a SOCKS5 client's destination name is resolved by the WARP sidecar with the local
resolver**, so a name the network poisons cannot be reached even though the tunnel can reach it. It
surfaced now because this network poisons `www.youtube.com` (NXDOMAIN) while `2ip.ru` resolves. macOS
is unaffected because its resolver answers.

## 4. What the fix must look like (decided after measuring the alternatives)

Xray cannot resolve a name *through its own* WireGuard outbound: its DNS transports dial with
`internet.DialSystem` (`app/dns/nameserver_doh.go`), i.e. outside the tunnel, and the pinned build has
no per-server dialer hook. A `dns` block in the sidecar would therefore leak the query out of the
physical interface — wrong for a tunnel product, and dead on a network that blocks the resolver.

So the name must be resolved **by sing-box, through the tunnel**, before the bridge is dialled:

```json
{"inbound":["socks-in"],"action":"resolve","server":"remote","strategy":"prefer_ipv4"}
```

`remote` is the DoH server `compile_dns` already emits (`https://1.1.1.1/dns-query`, `detour: proxy`,
so the query rides the tunnel), and `detour: proxy` → the sidecar is a dial to a **literal IP**, so
there is no recursion. Measured with the pinned sing-box 1.14.3 against the live sidecar:

| Config | Result |
| --- | --- |
| socks outbound with `domain_resolver: remote` | name still forwarded — **does not fix it** |
| route rule `{"action":"resolve","server":"remote"}` first | `router: resolved [142.251.15x.4 …]`, `outbound connection to 142.251.155.4:443`, **200** |
| …with a user `domain` rule after it | `match[1] domain=2ip.ru => reject` — `resolve` is non-terminating, so user domain rules keep matching. Measured. |

That last row is why the rule may stand **first**: it changes the dialled address, not the match
surface.

## 5. Plan and status

| Step | State |
| --- | --- |
| Reconnaissance + field measurements (§3) | **done** |
| Working document | **done** (this file) |
| Primary: emit the resolve rule when the primary is a sidecar bridge | **done** — `singbox/compiler.rs`, `REMOTE_DNS_TAG`/`DNS_STRATEGY`, `remote_doh` |
| AUX: same, with a tunneled resolver whose `detour` is that AUX's own bridge | **done** — `compile_aux` |
| Coordinator: record the primary's bridge in `sidecar_nodes` (one place decides) | **done** — `apply` pushes the id where it bridges |
| Tests: primary rule, AUX rule, ordinary plan unchanged | **done** — three tests, plus `chain_golden` unchanged |
| Zapret container path (§6) | **done** — root cause measured, fixed in `ensure_daemon` (§6.1) |
| ADR + CHANGELOG + handbook + report | **done** — `ADR-0164`, `ADR-0165`, CHANGELOG, two architecture notes, `docs/iteration_reports/nekotui-rs-iteration-62-report.md` |
| Full gates (`fmt`, workspace tests, static verifier) | **done** — 1590 tests / 0 failed, 235 static checks / 0 failed |
| Commit-message text in the repository root (`ITERATION-62-COMMIT.txt`), not committed | **done** — requested by the maintainer; it is a work file, not part of the tree's contract |

## 6. The zapret container path (separate defect, same report)

Measured through `127.0.0.1:2081` (the running `nekotui-zapret-exit-2081`, strategy
`general ALT9 [flowseal]`):

| Host | Direct | Through 2081 | In a desync hostlist? |
| --- | --- | --- | --- |
| `www.google.com` | 200 | **200** | no |
| `2ip.ru` | 404 | **404** | no |
| `fonts.googleapis.com` | 200 | **TLS error** | yes (`list-google.txt`) |
| `www.gstatic.com` | 204 | **TLS error** | yes |
| `www.youtube.com` | — | **TLS error** | yes |
| `discord.com` | — | **TLS error** | yes (`list-general.txt`) |

So the exit's *resolution* is fine (it answers a domain, and its `singbox.json` resolves over DoT
1.1.1.1:853 — `exit.rs`'s measured decision) and its *non-desynced* traffic is fine. Every host the
strategy desynchronises ends in `SEC_E_MESSAGE_ALTERED` / `SEC_E_DECRYPT_FAILURE`: the **server** built
its handshake from a different transcript, i.e. the "fake" segment was accepted by the real endpoint
instead of being dropped by it. The argv is the upstream flowseal strategy, byte for byte, so the
strategy is not what changed.

Two facts about the carrier, read from the machine:

* the container is in the **Docker Desktop** engine (`docker info` → `docker-desktop`, engine id
  `28bddfe0-…`), not in the native `dockerd` the product's own carrier rules name
  (`ADR-0150`, `zapret-container-carrier-verdict.md` §3/§8: Desktop terminates the container's TCP in
  userspace, so a desync inside the container never reaches the wire);
* the native carrier's socket `/run/nekotui-docker/docker.sock` does not exist, and the product's
  `detect_wsl` rejects Desktop correctly — then falls back to the `docker` on `PATH`, which **is**
  Desktop, and starts the exit there without a word.

Attribution (measured, not assumed): the exit is running on a carrier the project's own documents say
cannot forward a desync, and the observable is exactly "the fake reached the server".

### 6.1 The attribution, proved, and the fix

The same bundle was then started on the **native** daemon the ecosystem tier prepares, and measured
from the same Windows client:

| Host | Docker Desktop (2081) | native WSL dockerd (2085) |
| --- | --- | --- |
| `www.youtube.com` | TLS error | **200** (0.59 s) |
| `i.ytimg.com` | TLS error | **204** |
| `fonts.googleapis.com` | TLS error | **200** |
| `2ip.ru` | 404 | **404** |

The argument is closed: the strategy, the bundle, the image and the client are identical; only the
carrier differs. Docker Desktop is not a carrier for a desyncing exit on Windows.

So the product has to do two things it did not do, and both are code (`ADR-0165`):

1. **Start the native `dockerd` itself** when an exit is started and nothing native answers — the
   maintainer's requirement is that the user opens NekoTUI and manages everything from it, with the
   one-time preparation script being the only thing they ever run. `Carrier::ensure_daemon` was
   macOS-only, so on Windows the answer was always "not answering".
2. **Return the carrier that answered.** Starting the native daemon switches away from the runtime
   that was detected; a `bool` left the caller asking Docker Desktop whether the exit image is built
   (`ADR-0165` D2). `ensure_daemon` now returns `Option<Carrier>`.

The exit is the only thing that starts; a read never does (`ADR-0044`, `ADR-0150`), and the bound is
30 × 1 s of polling after a bounded bootstrap.

## 7. Decisions, risks, what must not break

* **Do not touch `tun-in`.** TUN already resolves through `remote` and works; the fix is scoped to the
  inbound whose traffic reaches a bridge.
* **Do not resolve for ordinary nodes.** A VLESS/Vmess/Trojan node must keep receiving the *name* so the
  remote end resolves it — resolving locally would be a regression in exactly the direction the project
  already refused (`ADR-0131`'s spirit, `CD-08`).
* **`chain-in` stays first** (`CD-06`); the resolve rule is scoped to `socks-in` so it cannot touch a
  chained AUX's name.
* **`chain_golden.rs`** asserts byte-for-byte equality between chain-off and chain-on for the same
  plan; the change is a function of "is this node a bridge", so both sides move together.
* Risk: `remote` DoH is `1.1.1.1` over the tunnel; if the tunnel cannot reach Cloudflare, no name
  resolves. That is the same resolver TUN already uses, so it is not a new dependency.

## 8. Check log

| Command | Result |
| --- | --- |
| `curl -x socks5://127.0.0.1:2080 --resolve www.youtube.com:443:142.251.151.4 https://www.youtube.com/` | 200, 0.64 s |
| `curl -x socks5h://127.0.0.1:2080 https://www.youtube.com/` | TLS failure, 0.015 s (before the fix) |
| `nslookup www.youtube.com` | NXDOMAIN |
| sidecar log | `accepted tcp:www.youtube.com:443 [warp-in -> warp]` |
| sing-box 1.14.3 test config with `resolve` | resolved to real Google IPs, 200 |
| same, with a `domain` reject rule after the resolve | still matched by domain (`resolve` is non-terminating) |
| `curl -x socks5h://127.0.0.1:2081` on desynced hosts | TLS error (`SEC_E_MESSAGE_ALTERED`) for every one |
| the product's own `primary-1.json` + the emitted resolve rule, run on `2082` | **`www.youtube.com` 200**, `i.ytimg.com` 204, `2ip.ru` 404 |
| `cargo test -p neko-runtime --lib singbox::` | 26 passed |
| `cargo test -p neko-runtime --test chain_golden` | 9 passed (byte-for-byte contract holds) |
| `cargo test -p neko-runtime --lib zapret::carrier` | 25 passed |
| same exit on the native WSL dockerd, published on `2085` | **YouTube 200**, `i.ytimg.com` 204, `fonts.googleapis.com` 200, `2ip.ru` 404 |

## 9. Repository hygiene

The measurements started two throw-away sing-box/Xray processes on ports `19080`/`19081` under
`/tmp/xt` (outside the tree); both were killed. No file of the tree was written by a measurement. A
native `dockerd` was started once inside the WSL distribution to read the carrier's state; it was
stopped again, and Docker Desktop's `docker-desktop-user-distro proxy` (whose `/var/run/docker.sock`
that attempt had displaced) was relaunched and answers `Docker Desktop 4.96.3` again. The product's
own configuration was never edited: `primary-1.json`, `singbox.json` and the exit bundle were only
read.
