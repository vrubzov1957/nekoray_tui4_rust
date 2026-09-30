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
real `zapretd` (upstream v0.2.0, built by `just zapret-dev-setup`) was installed, bootstrapped, and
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

### 3.1 Resolved — the probe was measuring `rustls`, and `rustls` is not what the desync is tuned for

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
for some hosts. The reason is the one this section guessed: the desync (`fake`, `tlsrec`, `segment`)
is tuned against a browser/`curl` ClientHello, and rustls's ClientHello — different ciphers, extensions
and length — is split at a different offset. `general-alt9` is `raw-required`, so this is the path that
matters.

**Decided, and decided by measurement — see ADR-0050.** The options listed here were: measure another
strategy, pin the probe to the platform TLS stack, or record the divergence and accept the rustls
path. The second was taken, on evidence that arrived later and from a different direction: a user's
Windows box running `general-alt9` served all nine endpoints to a `curl` probe and to our own exit
(`127.0.0.1:2081`), while the product's probe through that same exit reported 6/9 with exactly the
three YouTube SNIs cut. `sing-box`'s debug log from inside the exit showed the SOCKS inbound and the
outbound connection to `www.youtube.com:443` starting, and then only `connection upload finished` — no
server bytes. A `ClientHello` the engine cannot split is indistinguishable, from the probe's side,
from a blocked endpoint, which is why the divergence read as a strategy failure.

`reqwest` is now built with `native-tls` (SecureTransport / SChannel / OpenSSL — what `curl` uses),
and the same exit scores **9/9 in twelve runs out of thirteen**. The probe's description in a report
names the stack it is linked against, so the limit is stated rather than hidden: a verdict is a verdict
about *this client through this exit*.

**The `l` caveat is closed with it.** The sharper version of the concern recorded here — that a sweep
row reading `6/9 Y+D` meant "six of nine endpoints answered **over the rustls path**" — no longer
holds. The other defects §3 lists were closed separately and are recorded in
`docs/architecture/zapret-tester-ctl-ref.md`: the budget is spent once (the body is drained inside
what is left of it), the probes run in parallel, the DPI signature is reported through
`ProbeFailureKind`, the stored `detail` carries `source()` via `error_chain`, and the budget is the
reference's 5 s rather than 8 s. Two of the seven are deliberate divergences rather than open items:
`--connect-timeout` is **not** mirrored, because `reqwest`'s `connect_timeout` also bounds the TLS
handshake and a 3 s budget there killed a healthy `gateway.discord.gg` handshake (the reasoning is on
`PROBE_TIMEOUT`), and the endpoint set is still the nine-endpoint MVP rather than everything in
`targets.txt`.

---

## 4. The TUI integration the product still owes

The target behaviour, as specified:

- A **`z` button at the top** of the TUI. Purple when the subsystem is live, plain otherwise.
- `z` **enables**: install/bring up the daemon if needed, and make a **virtual group `Zapret`**
  appear **first in the group list, next to `default`**.
- **That entry is the only `Zapret` thing in the group list** (ADR-0062). The import creates a *stored*
  `GroupKind::Zapret` row because `zapret_strategies.group_id` is a `NOT NULL` foreign key — that row is
  the raw tier's **storage partition**, not a group, and it must never be listed beside the user's own
  groups. `AppService::groups` and `AppService::bootstrap` filter it out through
  `GroupKind::is_user_group`, and every group mutation refuses it; `nekotui zapret catalog` is the
  surface that lists partitions, because it is the raw tier's own.
- Inside it: the installed strategies. **Only the strategies come from `just`/the installer** —
  nothing else about the group is provisioned externally. No strategies installed ⇒ an empty list,
  which is a legitimate state and must render as one.
- **`Enter` on a strategy activates it.** `Enter` on the active one disables it. `Enter` on another
  **switches atomically** — never "stop, then maybe start".
- **`l` tests the strategies from the cursor down** — "does this strategy work, and how much of it"
  (§9.4). It is a *sweep* rather than a probe, and it cannot be anything else: the probe is an
  ordinary HTTPS request through the OS stack, so it measures whatever datapath is currently steering
  and cannot address a strategy. Testing one without activating it would report the incumbent's result
  under the candidate's name. Each row's result is `x/y` endpoints answered plus the services that
  answered in full, persisted so it can be read back later (ADR-0040).
- `z` again **tears everything down**: strategies off, daemon off, the virtual group disappears, and
  if it held the focus the focus moves to its neighbour. The `z` button stops glowing purple.

### 4.1 What is done — the backend is complete and tested

`neko-control` and `neko-api` are **finished** as of this document:

- `AppService::{zapret_catalog, zapret_engine, zapret_enable, zapret_disable,
  start_zapret_test_from}`, each building a `ZapretService` over the same `AppService` handles.
  `enable`/`disable` reach the engine only through `RuntimeHandle::zapret_apply`, so §1 п.11's TUN
  exclusion is enforced on this path too. `ZapretService::enable` was relaxed from `&mut self` to
  `&self` — nothing on the activation path touches the §9.4 tester — which is what lets a shared
  handle call it.
- Five routes — `GET /v1/zapret/catalog`, `GET /v1/zapret/engine`, `POST /v1/zapret/enable`,
  `POST /v1/zapret/disable`, `POST /v1/zapret/test` — with the paths named once as
  `wire::ZAPRET_*_PATH` so `server.rs` and `client.rs` cannot disagree about them, and
  `Client::{zapret_catalog, zapret_engine, zapret_enable, zapret_disable, start_zapret_test_from}` on
  both the embedded and remote arms. The fifth answers with an `OperationSnapshot` rather than a
  report: a sweep restarts the engine once per strategy and is minutes long, so it is started and
  watched through `Event::OperationProgress`/`Event::OperationFinished` and cancelled through
  `cancel_operation` like every other test.
- `ZapretCatalog`, `ZapretGroup` and `ZapretEnableOutcome` are `Serialize`/`Deserialize`, and a
  round-trip test covers the catalog (including the empty case, which is how "nothing installed"
  stays distinguishable from "broken").

So "every zapret operation is reachable only through `just`" is **no longer true**, and has not been
since the CLI landed: `nekotui zapret {status,import,list,enable,stop,test,capture}` is the same
service the UI will call, and now so is the HTTP API. What `just` adds is only the *environment* —
`NEKOTUI_HOME`, the `NEKOTUI_ZAPRET_*` engine paths and the proxy binaries — plus the corpus paths.
Nothing about the raw tier is reachable *only* from `just`.

### 4.2 What is left — the view, and it is not small

> **Built.** This section is kept as the design record; the decisions it was planned from are in
> ADR-0035 (the control), ADR-0036 (the view in the navigation order), ADR-0037 (presence follows
> the plane), ADR-0039 (the counter, the exclusion's predicate width, and the async transition) and
> ADR-0040 (the `l` sweep, the persisted degree, and the remembered strategy).
> Two departures from the target behaviour above were taken deliberately and are recorded rather
> than silent: the entry is present **iff** the plane is live (so `z`-off *does* make it disappear
> and hand focus to its neighbour, as §4 asks — ADR-0037 reversed ADR-0036 decision 2 to get there),
> and the bar **names** the entry (`Z/74`) rather than numbering it as a position in `groups`, which
> is what `i/n` produced a `1/75` from.
>
> Two things §4 does not ask for and the built UI does anyway, both because the alternative is worse:
> `z`-on activates a strategy (the engines are configured *from* a strategy document, so a
> strategy-less mode does not exist to enable) and it re-activates **the one the user last chose**
> rather than the first row; and `l` is refused while TUN holds the packet path, because every step
> would then be measuring TUN.

The remaining work is entirely in `neko-tui`, and the reason it is a slice of its own is that the
virtual group is not a rendering detail: it is a new member of the **navigation order**.

- `UiState.groups` is a `Vec<GroupSummary>` and every group operation is an index into it —
  `current_group_index()`, `switch_group`, `switch_group_index`, the group bar's `i/n` counter, the
  group-manager modal in `reducer.rs`, and `[`/`]`. Roughly 60 call sites touch that model.
- A virtual member therefore needs the order to become something like
  `GroupRef::{Zapret, Real(GroupId)}` with a derived `[Zapret] + groups` sequence, rather than a
  fabricated `GroupSummary` — fabricating one would give the virtual group a `GroupId` that no
  `groups` row backs, which is exactly the collision the "must not be a `groups` row" rule exists to
  prevent.
- The table has to render **strategies** rather than servers while the virtual group is current
  (`table::server_table` builds from `state.catalog`, which is servers), and `Action::SelectConnect`
  has to branch to activate/deactivate/switch instead of connecting.
- The `z` control is the easy part: a fourth entry in `render::runtime_buttons` with
  `ControlKind::Toggle` and `theme::PURPLE` as its active colour, plus `Action::Zapret` in
  `action.rs`/`input.rs` (`z` is currently unbound) and a handler in `app.rs`.

Design notes that follow from the code as it stands:

- The group is **virtual**: it is not a row in `groups` and must not be written to
  `catalog-v1.sqlite3`. The catalogue's `zapret` group (created by `zapret import`) holds the
  *strategies*; the TUI's `Zapret` entry is a **view** over `ZapretEngineSnapshot` plus that
  catalogue, composed in the TUI layer. Writing a group row would make it survive a `z` toggle and
  collide with the importer's group.
- The runtime plane already exists and already owns a slot: `RuntimeSlot::Zapret`, with its own
  `watch` channel, its own `Command::{ZapretApply, ZapretStop}` and its own `SlotStates` entry. The
  TUI work is a **view + key binding** over the API above, not new runtime plumbing.
- `z`'s "off" must be `zapret_disable`, which sends `stop` **on every stop** — that is what clears a
  datapath left steering by a previous session (§2).
- "Live" for the `z` button should be `state.zapret.enabled` derived from the **engine snapshot plus
  the observed slot**, not from the persisted active row alone: §2's whole defect was a product that
  claimed a strategy was active while nothing was being desynchronised. `runtime_slot_ready` already
  has the right shape for this and `RuntimeSlot::Zapret` is already wired into it.
- **As built, "live" is two predicates rather than one**, and the distinction is load-bearing. What
  the button *paints* is `zapret_active()` (engine snapshot ‖ observed-ready slot), because a
  strategy that is merely being started is not yet a state worth claiming. What the TUN exclusion
  *decides on* is `zapret_plane_held()` (applied slot ‖ `Starting`/`Running`/`Stopping`), because a
  plane between two states still has the packet path — and the backend refuses coexistence on
  exactly that. Using the painting predicate for the decision is what made the confirmation modal
  absent in the one window it exists for (ADR-0039 decision 1). The same pair exists for TUN
  (`tun_active()` / `tun_plane_held()`).
- **The transition itself must not run on the render thread.** `zapret_enable`/`zapret_disable` and
  `toggle_tun` each mean a privileged process or a control socket, so awaiting one inside the event
  loop freezes input and repaint for its whole duration (ADR-0039 decision 3).

---

## 5. TUN coexistence and SOCKS — what was asked, and what the code actually does

Two questions were raised: *can zapret run at the same time as the TUN, and if so does target traffic
still go through the TUN when zapret is off?* and *traffic arriving through a SOCKS inbound must never
be touched by zapret — it should always go through the VPN.*

### 5.1 TUN coexistence — answered, and the answer is "no, by decision"

`tun_and_raw_tier_are_mutually_exclusive()` returns `true` on **every** platform, macOS included
(ADR-0030). It is a policy value, not a capability one: the exclusion predicate has a permissive
branch that stays implemented and tested, because split-tunnel TUN plus `--allow-vpn`/`--iface` is a
real upstream-supported combination and that is where a future relaxation goes.

The reason it is refused rather than allowed is upstream's own gate, measured against the pinned
`naladwepo/zapret-for-mac` v0.2.0: `internal/transport/divert/divert.go:436-446` refuses to start
when a tunnel interface holds the IPv4 default route unless `--allow-vpn` accepts the breakage, and
`transport=auto` then silently falls back to the **proxy** transport — which cannot honour
`fake`/`rst`/`seqovl`. Our TUN profile compiles `auto_route: true`, so it *is* that case. Allowing
coexistence would therefore have licensed exactly the silent degradation §9.3 forbids.

**The second half of the requirement holds by construction.** With zapret off there is nothing of
ours left on the packet path: on Linux teardown is `delete table inet nekotui-zapret`, the whole
table, and on macOS `stop` clears `enabled` and flushes the daemon's own pf anchor. So "turn zapret
off and target traffic goes through the TUN" needs no extra mechanism — the TUN's routing decision
is untouched by anything we install.

### 5.2 SOCKS — the requirement is only *incidentally* satisfied today, and one corpus window breaks it

`capture.rs`'s module doc claims "only outbound packets are steered… the rule hooks `postrouting` and
matches `dport`, so it steers the packets *this host sends*". The claim is right about the direction
and **wrong about the set**, and the gap matters for exactly the SOCKS case that was asked about.

The rule is:

```
add rule inet nekotui-zapret output <proto> dport { <window ports> } queue num <n> bypass
```

Three things follow, none of which the existing tests can see — they assert only that the hook is
`postrouting` and not `prerouting`/`input`, which is necessary but nowhere near sufficient:

1. **A reply to a local client is steered whenever the client's port is in the window.** The rule
   matches on `dport` alone, and for an inbound-originated flow our *reply* is a locally-generated
   packet whose `dport` is the client's ephemeral port. It is therefore in scope whenever the client
   happened to bind a source port the window names.

2. **The committed corpus makes that happen today — on UDP.** Every one of the 22 strategies carries
   the same window:

   ```
   [window]
   tcp = ["80", "443", "2053", "2083", "2087", "2096", "8443", "12"]
   udp = ["443", "19294-19344", "50000-50100", "12"]
   ```

   (`"12"` is `GAME_FILTER_DISABLED_PORTS`, the placeholder upstream's `service.bat` writes when the
   game filter is off.) The UDP range **`50000-50100` sits inside the ephemeral range on both
   targets**: Linux is 32768–60999 and macOS is 49152–65535. So a UDP reply this host sends to a
   local client whose source port lands in that 101-port window is handed to `nfqws`, which applies
   `--dpi-desync=fake --dpi-desync-repeats=6` to it. That is not a SOCKS-only exposure — it is any
   local UDP flow — but a SOCKS5 `UDP ASSOCIATE` relay is squarely in it.

3. **Enabling the game filter makes the window "everything".** `GAME_FILTER_DEFAULT_PORTS` is
   `1024-65535`, so a user who turns the game filter on in `service.bat` gets
   `tcp dport { 80, 443, …, 1024-65535 }` — the entire ephemeral range, and therefore *every* TCP
   packet this host sends, replies to local clients included. The importer supports that setting
   deliberately (`GameFilter::enabled_tcp`/`enabled_both`, and a `GameFilterDisabled` warning when it
   is off), so this is a reachable state and not a hypothetical.

4. **The outbound leg of a SOCKS-proxied flow cannot be excluded by port at all.** Our proxy process
   connecting to `www.youtube.com:443` and a browser connecting to `www.youtube.com:443` produce the
   same `(this host, dport 443)` pair. No port-shaped rule separates them. Excluding SOCKS-origin
   traffic needs a match the rule does not have — the proxy's **uid** (`meta skuid`), a **socket
   mark**, or a dedicated egress interface (`oifname`) — and today it has none of them.

So the honest answer to "does zapret stay out of SOCKS traffic?" is: **partly, and by luck.** The
inbound leg is safe because it never reaches `postrouting` at all. Everything else is in scope, and
the concrete harm above is real rather than theoretical.

Options, none of them decided:

| Option | Effect | Cost |
|---|---|---|
| Exclude replies to local clients (`ip daddr != <local>` / `fib daddr type != local`) | Fixes (1)–(3) exactly: only traffic leaving toward a remote peer is steered | One clause in the rule; needs the local-address set, which is not currently a parameter |
| Exclude our own listeners by source port (`tcp sport != { <socks ports> }`) | Precise for (1) and for our own reply traffic; the ports are already in `RuntimeSnapshot` | Threads the SOCKS listen ports into `capture.rs`, which does not have them today |
| Restrict to `ct state new` | Looks right and is **wrong**: `--dpi-desync=fake,hostfakesplit` acts on the ClientHello, which is not the flow's first packet, so this would feed `nfqws` only the SYN | Would silently disable most desyncs |
| Match the proxy's uid or a socket mark | The only option that addresses (4) | Needs a distinct uid or a marking layer; neither exists |
| Keep zapret and any proxied path mutually exclusive, as the TUN already is | Honest and cheap; makes the guarantee structural instead of incidental | Loses the "both at once" case the question was asking for |

**Until one is chosen, a strategy's window is a statement about ports, not about flows**, and a
`cut`/`unreachable` verdict — or a local UDP connection behaving oddly while a strategy is enabled —
should be read with that in mind. `WindowSpec`'s missing direction field (handbook gap
`window-direction`) is the same gap seen from the other side: the IR cannot express *which* flows a
window is about, so `capture.rs` can only render the ports it is given.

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
