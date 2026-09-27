# zapret — open work, measured findings and the TUI integration spec

**Status:** working document. It records what was *measured* on a real macOS machine on 2026-09-27,
what is broken because of it, and the integration the product still owes. It is not an ADR: no
decision here is binding until it moves into one.

Companion documents:

| Document | Role |
|---|---|
| `docs/architecture/zaprs-implementation-foundation-handbook-v1.md` | normative requirements |
| `docs/architecture/zapret-bootstrap-z4.md` | the macOS slice this document extends |
| `docs/zapret-dev-runbook.md` | how to run it on a dev machine |

---

## 1. What is now proven on a real machine

The Z4 exit criterion — "the macOS daemon is reached and observed working" — was demonstrated. A
real `zapretd` (upstream v0.2.0, built by `just zapret-setup`) was installed, bootstrapped, and
activated `general-alt9`:

```text
transport  divert,  auto          # chosen after the proxy transport failed its own probe
desyncs    95        matched 101  degraded 0   errors 0
pf         anchor com.apple/nekotui-zapret, enabled, 13 rule lines
caps       inject seq drop_original per_packet_ttl fooling ip_id udp ipv6_exthdr frag segment tlsrec
```

With the datapath up, `www.youtube.com`, `youtu.be` and `i.ytimg.com` answer a direct `curl` in
under 0.6 s; with the datapath down they time out. **The subsystem unblocks YouTube on this host.**

---

## 2. Defect A — `use` is not `start`, and that is why "the strategy fell off"

**Symptom.** YouTube works after `Enable`. Later — after any `Stop`, a daemon restart, or a session
that ended badly — `Enable` reports the engine `running` *with* `last error: the daemon is up but its
datapath is not active, so nothing is being desynchronised`, and nothing is unblocked. Re-enabling
does not help. The machine is unprotected while the product claims a strategy is active.

**Root cause.** Upstream keeps two flags, and only one of them is about traffic:

| Flag | Meaning | Set by |
|---|---|---|
| `enabled` | the user wants the datapath | `start` sets it true, `stop` sets it false |
| `running` | the datapath is actually steering | the datapath goroutine |

`use` switches the strategy and touches **neither**. Measured directly:

```text
$ {"cmd":"use","args":{"name":"nekotui-active"}}     # after a stop
<- {"strategy":"general-alt9","restarted":false,
    "warnings":["the datapath is not running, so this takes effect when it starts (`zaprctl start`)"]}
```

So `ZapretdEngine::start_inner` — which sends `use` and then only *reads* `status` — can never bring
a stopped datapath back. `zapret`'s own `start` command is the one that does:

```go
// cmd/zapretd/daemon.go
func (d *Daemon) Start(transport string) error {
    if d.isEnabled() && d.isRunning() { return nil }   // idempotent
    d.setEnabled(true)
    deadline := time.Now().Add(datapathStartWait)      // 12s
    for time.Now().Before(deadline) { if d.isRunning() { return nil }; sleep(100ms) }
    return fmt.Errorf("the datapath did not come up: %s", lastErr)
}
```

**Fix.** `ZapretCtlClient` gains `start`, and `start_inner` becomes **stage → ensure the job →
`use` → `start`**, taking the status from the `start` reply (upstream answers `start` with the whole
status, so this costs no extra round trip). A `start` that fails propagates the daemon's own reason
instead of leaving the slot `running` with a note.

**Second symptom this explains.** The *first* `Enable` of a session reported the same degraded note
even though the datapath came up 323 ms later:

```text
18:40:19.610 activated strategy general-alt9
18:40:19.933 datapath divert is running (auto)     # 323ms after `use` returned
```

`start` blocks until `running` is true, so both symptoms disappear with the same change. No
client-side polling or grace period is needed — the daemon already has one, bounded at 12 s, and our
control timeout is 15 s.

---

## 3. Defect B — the tester does not test the way the reference tester does

The reference is `Flowseal/zapret-discord-youtube` `utils/test zapret.ps1` + `utils/targets.txt`
(checked out at `/Users/user/Dev/zapret-discord-youtube`). It has two suites; both drive **`curl`**.

| | Flowseal "standard" | Flowseal "DPI checkers" | ours (`tester.rs`) |
|---|---|---|---|
| request | `curl -I` (HEAD) | `curl -X POST --data-binary @64KiB --range 0-65535` | `GET` + `Range: bytes=0-65535` |
| per host | HTTP/1.1, TLS1.2, TLS1.3 | HTTP/1.1, TLS1.2, TLS1.3 | one request |
| total budget | 4 s | 5 s | **8 s** |
| connect budget | `--connect-timeout 2` | `--connect-timeout 3` | **none** |
| parallelism | up to 16 runspaces | up to 16 runspaces | **sequential** |
| success | `curl` exit 0, any status | same | any status |
| blocked | — | `up>0 && down==0 && time>=timeout && exit!=0` → `LIKELY_BLOCKED` | a timeout is `Failed`, never `Cut` |

Concrete defects, in the order they matter:

1. **The budget is spent twice.** `probe` applies `timeout` to the request and then a *fresh*
   `timeout` to `drain`, so one probe can take 2× the documented budget. `ZapretTestConfig::timeout`
   is documented as "applied to the whole request including the body read".
2. **No connect budget.** A host whose connect hangs burns the whole budget in `connect` instead of
   failing fast and being labelled `Connect`/`Dns`.
3. **Probes run sequentially**, so nine targets cost the sum of their budgets — up to 72 s today —
   where the reference costs one round in parallel.
4. **The DPI signature is not reported.** The reference's `LIKELY_BLOCKED` is exactly "the budget was
   spent with nothing coming back"; we label that `failed`. The overall verdict happens to agree
   (`Unreachable`), but the per-endpoint line — the thing a user reads — does not say what happened.
5. **The stored `detail` is useless.** `reqwest::Error`'s `Display` is
   `error sending request for url (…)`; the cause (`operation timed out`) lives in `source()` and is
   dropped. A report line cannot be diagnosed from.
6. **The timeout is longer than the reference's** (8 s vs 4/5 s), which makes every wrong answer
   slower to arrive.
7. **The target list is a subset.** `updates.discord.com`, `www.gstatic.com` and
   `cdnjs.cloudflare.com` are in `targets.txt` and not in `MVP_TARGETS`; the four `PING:` entries are
   ICMP-only and are a separate mechanism.

### 3.1 Open question — rustls and the desynced path

Measured with the datapath **up**, same moment, both direct (no proxy):

```text
our probe (reqwest + rustls)   www.youtube.com  ERR timeout 8s
                               youtu.be         ERR timeout 8s
                               redirector.googlevideo.com  ERR timeout 8s
                               discord.com, i.ytimg.com, google.com, cloudflare.com  OK
curl (LibreSSL)                all four YouTube hosts  200/303/404 in <0.6s
python ssl (OpenSSL)           all five hosts          OK in <0.2s
```

With the datapath **down**, all three agree: YouTube and Discord are blocked, Google and Cloudflare
are not. So the probe is not broken in general — it diverges **only on the desynced path**, and only
for some hosts. The likely reason is that the desync (`fake`, `tlsrec`, `segment`) is tuned against a
browser/curl ClientHello, and rustls's ClientHello — different ciphers, extensions and length — is
split at a different offset. `general-alt9` is `raw-required`, so this is the path that matters.

**Not yet decided.** Options: measure another strategy (does `general` behave the same?), pin the
probe to the platform TLS stack (`native-tls`) so it fingerprints like curl, or record the divergence
and accept that the probe measures the rustls path. Until it is decided, a `cut`/`unreachable`
verdict on a Google host should not be taken as proof that the strategy failed — the runbook says so.

---

## 4. The TUI integration the product still owes

Today every zapret operation is reachable only through `just` recipes or `nekotui zapret …`
subcommands. The target behaviour, as specified:

- A **`z` button at the top** of the TUI. Purple when the subsystem is live, plain otherwise.
- `z` **enables**: install/bring up the daemon if needed, and make a **virtual group `Zapret`**
  appear **first in the group list, next to `default`**.
- Inside it: the installed strategies. **Only the strategies come from `just`/the installer** —
  nothing else about the group is provisioned externally. No strategies installed ⇒ an empty list,
  which is a legitimate state and must render as one.
- **`Enter` on a strategy activates it.** `Enter` on the active one disables it. `Enter` on another
  **switches atomically** — never "stop, then maybe start".
- `z` again **tears everything down**: strategies off, daemon off, the virtual group disappears, and
  if it held the focus the focus moves to its neighbour. The `z` button stops glowing purple.

Design notes that follow from the code as it stands:

- The group is **virtual**: it is not a row in `groups` and must not be written to
  `catalog-v1.sqlite3`. The catalogue's `zapret` group (created by `zapret import`) holds the
  *strategies*; the TUI's `Zapret` entry is a **view** over `ZapretEngineSnapshot` plus that
  catalogue, composed in the TUI layer. Writing a group row would make it survive a `z` toggle and
  collide with the importer's group.
- The runtime plane already exists and already owns a slot: `RuntimeSlot::Zapret`, with its own
  `watch` channel, its own `Command::{ZapretApply, ZapretStop}` and its own `SlotStates` entry. The
  TUI work is a **view + key binding** over `ZapretService`, not new runtime plumbing.
- `z`'s "off" must be `ZapretService::disable`, which sends `stop` **on every stop** — that is what
  clears a datapath left steering by a previous session (§2).

---

## 5. To verify — TUN coexistence and SOCKS

Two questions were raised and are **not** answered yet:

1. **Does zapret coexist with the TUN plane?** The handbook §1 п.11 exclusion is currently enforced
   in both directions, which is the *conservative* choice. On macOS the transports are structurally
   different (`divert`/`proxy` vs a `utun`), so coexistence may be possible there while it is not on
   Linux (`nfqws` + a TUN both own the routing decision). If coexistence is allowed, the requirement
   is that **with zapret off, traffic to the target hosts must go through the TUN** — i.e. turning
   zapret off must not leave the machine relying on it.
2. **Traffic arriving through a SOCKS inbound must never be touched by zapret.** A SOCKS inbound is
   already a proxied flow; desyncing it would corrupt a connection that is not being blocked. This
   needs to be checked in the steering rule, not in the strategy: the pf window is built from the
   strategy's ports, so an inbound SOCKS connection to a window port *is* currently in scope.

Both are questions about `zapret/capture.rs` and the exclusion predicate, and both are cheaper to
answer with a test than with a run.

---

## 6. How to reproduce any of this

```sh
# the daemon's own view, without the product
python3 - <<'PY'
import socket, json
s = socket.socket(socket.AF_UNIX); s.connect("/var/run/nekotui-zapretd.sock")
s.sendall(json.dumps({"cmd":"status","args":None}).encode() + b"\n")
print(s.recv(1 << 20).decode())
PY

# `use` does not start a stopped datapath — this is Defect A, in one command
#   {"cmd":"use","args":{"name":"nekotui-active"}}   -> warning says so
#   {"cmd":"start"}                                  -> the datapath comes up

# the reference tester's semantics
sed -n '106,120p;158,265p;687,760p' "/Users/user/Dev/zapret-discord-youtube/utils/test zapret.ps1"

# direct vs proxied — the sandbox sets HTTPS_PROXY, which makes curl lie about the datapath
env -u HTTP_PROXY -u HTTPS_PROXY -u http_proxy -u https_proxy \
  curl -sS -o /dev/null -w '%{http_code} %{time_total}\n' https://www.youtube.com
```

**Trap worth remembering:** this agent session runs behind a proxy
(`HTTPS_PROXY=http://127.0.0.1:62679`). Any `curl` without `env -u` measures *that proxy*, not the
machine's datapath, and reports nine healthy endpoints while the machine is fully blocked. The
product's `HttpsProbe::new` calls `.no_proxy()` for exactly this reason and is correct to do so.
