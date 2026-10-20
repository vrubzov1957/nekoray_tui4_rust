# ADR-0151 — the applied plan is asked whether **its own upstream** still answers, and is re-applied when it does not

**Status:** Accepted (iteration 56).
**Date:** 2026-10-21
**Related:** `ADR-0134` (a supervisor notices an exited sidecar), `ADR-0144` (a live sidecar is asked
whether it is still a tunnel), `ADR-0154` (the question is the one the link can answer),
`ADR-0117`/`ADR-0113` (a WARP node is an ordinary row whose sidecar is a prerequisite),
`ADR-0059` (one AUX pool, one owner).

---

## Context

**The report.** When the upstream link goes away — a router reboot, a Wi-Fi change, an ISP drop —
the connection does not come back on its own:

> «когда chain режим включен — перезагружаем роутер, primary (в тесте на wgx — wireguard через
> xray) не может подключиться и все иное лежит что работало через primary. Но вероятно это у всех
> режимах и если и не chain такие проблемы есть»

The maintainer's own observation names the machine that already works: the sleep/hang watchdog
recovers a suspended or hung tunnel correctly, and the log says so. The gap is therefore not
"recovery is missing" — it is **"recovery cannot see this failure"**.

**What the existing supervisors can and cannot see.**

| Supervisor | Question | Sees a dead upstream? |
| --- | --- | --- |
| `ADR-0134` | has the sidecar process exited? | no — nothing exits |
| `ADR-0144` | does the sidecar's SOCKS port still carry a WARP request? | only for a WARP node |
| (none) | does the applied Primary still reach a real server? | — |

`sing-box` stays alive, its SOCKS listener keeps accepting, and the remote server has been
unreachable for an hour. Every health signal the product has is about the **local** process, so the
plan reads `Running` forever.

There is a second, worse shape in the same loop. The sidecar supervisor begins:

```rust
let applied_keys: Vec<String> = snapshot.applied.connections…;
if applied_keys.is_empty() { return; }
```

`detect_runtime_exit` **clears** `applied.connections` when the Primary exits, and a failed apply
leaves it empty too. The supervisor therefore returns at exactly the moment a restart is most
needed: a plan that died while the router was rebooting is never retried.

**Why not extend `ADR-0144` instead.** Its question is deliberately WARP-specific — it demands
Cloudflare's `warp=on|plus` answer, which only a WARP egress can give. A VLESS, Trojan,
Shadowsocks, Hysteria2, TUIC, NaiveProxy or AnyTLS node has no such answer. Extending it would mean
either a per-protocol special case in the supervisor or a second question; the second question is
this ADR.

## Decision

**The applied Primary's own local SOCKS listener is asked for an HTTPS response through itself, and
the plan is re-applied when that stops working.** One question, asked of one address, covering every
node kind, chain mode and TUN:

* **every node kind** — the question is about bytes leaving a local port, not about a protocol;
* **chain mode** — the Primary is the chain's first hop, so a dead first hop fails the request;
* **TUN** — the Primary is the TUN bridge's exit;
* **a WARP node** — the Primary's outbound dials the sidecar, so a dead sidecar fails it too.

### The probe (`crates/neko-runtime/src/upstream.rs`)

* the proxy is spelled `socks5h://` so **DNS happens remotely** — a local resolver would prove the
  local resolver works;
* redirects are **not followed** — a captive portal is not a tunnel;
* **any** HTTP status is success. Once a response exists, the path to a real server carried bytes in
  both directions; the status is then a fact about the endpoint. Treating `403` as "the link is
  down" would reconnect a working tunnel because a CDN disliked the exit address. Only transport,
  TLS and timeout failures are verdicts;
* **two** endpoints are tried, the second only when the first fails at the transport layer, so one
  blocked host cannot become a reconnect loop and the ordinary cost is one request;
* a wildcard listener (`0.0.0.0`, which LAN sharing binds) is dialled on its own loopback; a
  concrete address is left alone;
* the report carries **no URL and no credential** — it is logged, and a proxy error can quote a URL.

### The schedule

| Quantity | Value | Why |
| --- | --- | --- |
| tick | 2 s | cheap; only reads a snapshot |
| probe interval | 20 s | a probe costs a real request through the tunnel |
| strikes | 2 | one failure is what a congested link or a bad CDN second looks like |
| heal cooldown | 15 s, doubling, capped at 300 s | a router can take minutes to come back |
| suspend detection | 30 ticks of wall clock | shared with the sidecar loop |

The retry ladder is **bounded, not abandoned**: the cap keeps trying for as long as the user's
`desired` plan exists. Five minutes rather than "never", because the router may be rebooting or the
laptop may have moved to a network needing a captive-portal login, and the product must still
reconnect by itself when either becomes reachable.

### The heal

1. **Also on `Missing`.** A plan that is desired but has no applied Primary — a process exited, or an
   apply failed and left `applied` empty — is healed on the same ladder. This is the case the old
   early `return` abandoned.
2. **Serialised.** The heal takes `move_gate`, so it cannot race a user's own move.
3. **Re-read under the gate.** The decision was made from a snapshot up to one probe old; applying
   it to a newer plan would restart a node the user just chose. A `generation` mismatch makes
   "someone else already healed this" a no-op.
4. **The generation never moves backwards** — `max(desired, applied) + 1` — so a failed apply is not
   a second attempt at the same plan.
5. **The ladder is reset by a probe, not by an apply.** An apply can succeed while the router is
   still down, and that must not look like recovery. Only a successful probe clears `failed_heals`.
6. **Nothing is healed when `desired` is `None`** — the user stopped the runtime. An AUX-only plan is
   likewise not supervised: it is valid and has no first hop to probe or restart.

## Consequences

**Positive.** The reported failure — a router reboot under chain mode with a `WGx` Primary — is now
recovered by the same mechanism that already recovers a suspend, and it is recovered in every mode
rather than in the mode that was reported. The two supervisors share one wall-clock suspend
detector, so a wake is handled the same way for both.

**Cost.** One HTTPS request per 20 s while a plan is applied, and at most two per probe when the
first endpoint fails. The request leaves through the tunnel, so it is counted against the user's
link; that is what buys a real answer instead of a local one.

**Accepted limits.**

* A heal is a **re-apply of the user's existing `desired` plan**. The supervisor never chooses a
  different node — picking a server is the user's decision, and a product that silently switched
  nodes after a reboot would be harder to debug than one that reconnects the node that was chosen.
* The probe proves the **current** Primary's path. A plan whose AUX hop is dead but whose Primary
  answers is not detected; that remains `ADR-0144`'s question for the sidecars that have one.
* A network where both probe endpoints are blocked while the tunnel works will heal a working plan.
  Two independent endpoints make this unlikely; it is not impossible, and it is the reason the
  ladder is capped rather than aggressive.
