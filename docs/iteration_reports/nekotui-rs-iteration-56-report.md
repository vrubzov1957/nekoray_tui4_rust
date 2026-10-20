# Iteration 56 — the plan survives a dead upstream, and NaiveProxy has a home

**Status:** `SUCCESS`
**Base:** `30d3691` (clean tree at start). No commits made — the work is left uncommitted, as in the
preceding iterations.
**Working document:** `docs/working/nekotui-rs-iteration-56-working.md`
**Records:** `ADR-0151`, `ADR-0152`, `ADR-0153`, `ADR-0154`

---

## 1. The assignment, and where each part ended

| # | Task | State |
| --- | --- | --- |
| 1 | A lost upstream link (router reboot) must reconnect — in chain mode and without it | **done** (`ADR-0151`, `ADR-0154`) |
| 2 | The importer must understand NaiveProxy, Mieru, Juicity and pack correctly into sing-box where a backend supports it | **done** (`ADR-0152`) |
| 3 | Widen coverage among popular protocols supported by sing-box and Xray | **done** — NaiveProxy + AnyTLS (`ADR-0152`, `ADR-0153`) |

The tree I inherited already contained nearly all of the code; its working document's checklist was
unticked, so every claim below was re-verified against the code rather than against the document.

---

## 2. Task 1 — recovery from a lost upstream

### 2.1 Why the existing watchdog could not see the failure

The maintainer's own note is the diagnosis: the sleep/hang watchdog already recovers a hung tunnel
correctly, so recovery exists — the problem is that it **cannot see** an upstream that disappeared.
Every health signal the product had was about the **local** process:

| Supervisor | Question | Sees a dead upstream? |
| --- | --- | --- |
| `ADR-0134` | has the sidecar process exited? | no — nothing exits |
| `ADR-0144` | does the sidecar's SOCKS port still carry a WARP request? | only for a WARP node |
| (none) | does the applied Primary still reach a real server? | — |

`sing-box` stays alive, its listener keeps accepting, and the remote server has been unreachable for
an hour. The plan reads `Running` forever.

There was a second, worse defect in the same loop. The sidecar supervisor began
`if applied_keys.is_empty() { return; }`, and `detect_runtime_exit` **clears**
`applied.connections` when the Primary exits — so it returned at exactly the moment a restart was most
needed. A plan that died while the router was rebooting was never retried.

### 2.2 What was built

The applied Primary's **own local SOCKS listener** is asked for an HTTPS response through itself
(`crates/neko-runtime/src/upstream.rs`). One question covers every node kind, chain mode (the Primary
is the chain's first hop), TUN (the Primary is the bridge's exit) and WARP nodes (whose Primary dials
the sidecar).

Design points that are load-bearing rather than cosmetic:

* `socks5h://` so **DNS happens remotely** — a local resolver would prove the local resolver works;
* redirects **not** followed — a captive portal is not a tunnel;
* **any** HTTP status is success. Once a response exists the path carried bytes both ways; the status
  is then a fact about the endpoint. Treating `403` as a dead link would reconnect a working tunnel
  because a CDN disliked the exit address;
* **two** endpoints, the second only tried when the first fails at the transport layer, so one
  blocked host cannot become a reconnect loop and the ordinary cost is one request;
* a wildcard listener (`0.0.0.0`, which LAN sharing binds) is dialled on its own loopback;
* the report carries no URL and no credential — it is logged, and a proxy error can quote a URL.

**The heal** (`supervise_upstream` / `heal_upstream`): 2 s tick, 20 s probe interval, 2 strikes,
15 s → 300 s doubling cooldown. It also heals `Missing` — desired but not applied, which is the case
the old early `return` abandoned. It is serialised with `move_gate`, re-reads the snapshot under the
gate, no-ops on a generation mismatch, and never moves the generation backwards. **The ladder is
reset by a successful probe, not by a successful apply** — an apply can succeed while the router is
still down. Nothing is healed when `desired` is absent.

### 2.3 The blocker found underneath: a `WGx` sidecar cannot answer `warp=on` (`ADR-0154`)

`ADR-0144`'s probe demands Cloudflare's `warp=on|plus`. That is right for MASQUE and **wrong for a
plain WireGuard link**, which is a WireGuard *server*, not a Cloudflare WARP *device*. Asking it
`warp=on` condemns a working tunnel, restarts it, and asks again — forever. `WGx` is the node kind the
report names, so the new supervisor would have inherited the loop the day it began probing sidecars.

The question is now decided **once** per sidecar (`WarpSecrets::requires_warp_probe()`) and stored on
the `Live` record, so the verdict that admits a variant at start and the question that later judges
that same sidecar cannot disagree. `live_ports` returns the flag with the port.

**The open question about `l` was answered, not guessed:** a `WGx` node's latency test is already the
ordinary one — `AppService::test_latency` → `ensure_sidecar_for` → `warp_socks_port` →
`synthetic_socks_spec` → the ordinary sing-box measurement. Not the WARP sweep (`ADR-0113` removed
it). No change was needed; there is still one notion of "reachable".

---

## 3. Tasks 2 and 3 — the importer, and the protocol set

Support is decided by what the **pinned** engines implement (`upstream/sing-box.toml` → 1.14.3,
`upstream/xray.toml` → 26.3.27), not by what a protocol deserves:

| Protocol | sing-box 1.14.3 | Xray 26.3.27 | Outcome |
| --- | --- | --- | --- |
| NaiveProxy | `type: "naive"` | no | **implemented end to end** |
| AnyTLS | `type: "anytls"` | no | **implemented end to end** |
| Mieru | no | no | recognised, **refused by name** |
| Juicity | no | no | recognised, **refused by name** |
| `ssr://`, `tg://` | no | no | recognised, refused by name |

NaiveProxy is a first-class node kind, imported from URI (`naive+https://`, `naive+quic://`, bare
`naive://`), sing-box JSON, Clash YAML and legacy Neko JSON, and compiled to a `naive` outbound.
Only the TLS fields that outbound accepts are emitted — it rejects `insecure`, non-empty `alpn`, uTLS,
Reality, pins and version bounds at startup — so the normalizer marks such a profile
*runtime-incompatible* and the compiler fails closed naming the field. Silently dropping `insecure`
would turn a deliberately insecure profile into a secure one that then fails to connect.

AnyTLS was added on the same pass. It is **not** a Trojan variant: the framing, padding and UDP-over-TCP
treatment are its own. It also fixed a concrete defect — `anytls://` was implemented but **not listed in
the detector**, so a pasted link fell through to the Base64 path and was reported as garbage.

The refusals are **named** (`"Mieru is not supported by the pinned runtimes (sing-box 1.14.3,
xray 26.3.27)"`), not a generic "unsupported URI scheme": a user pasting a real Mieru link has made no
typo, and the old message sent them to look for one. The schemes are listed in the detector precisely
so the refusal can happen — a scheme the detector does not list never reaches the parser that refuses it.

---

## 4. Changed and new files

**New**

| Path | What |
| --- | --- |
| `crates/neko-runtime/src/upstream.rs` | the generic upstream probe (no process, no secret) |
| `docs/adr/ADR-0151-…`, `ADR-0152-…`, `ADR-0153-…`, `ADR-0154-…` | the four decisions |
| `docs/working/nekotui-rs-iteration-56-working.md` | the iteration's living document |
| `docs/iteration_reports/nekotui-rs-iteration-56-report.md` | this report |

**Runtime / control**

| Path | What changed and why |
| --- | --- |
| `crates/neko-control/src/app.rs` | `spawn_upstream_supervisor`, `supervise_upstream`, `heal_upstream`; the pure helpers (`upstream_heal_delay`, `upstream_strikes_reached`, `upstream_is_supervised`, `applied_primary`); `UpstreamSupervisorState`, `UpstreamHeal`; the shared suspend factor; `probe_live_sidecars` now asks the stored question |
| `crates/neko-control/src/warp.rs` | `Live.requires_warp_probe`; `live_ports` returns it; `pub type LiveSidecarPorts`; `requires_warp_probe` hoisted out of the start loop |
| `crates/neko-domain/src/chain.rs` | `CHAIN_LOG_UPSTREAM_RESTARTED` — the seventh §9 diagnostic |
| `crates/neko-domain/src/server.rs` | `ProtocolKind::{Naive, AnyTls}`, `ServerSpec::{Naive, AnyTls}`, `NaiveSpec`, `AnyTlsSpec`, endpoint/source arms |
| `crates/neko-domain/src/warp_node.rs` | `pre_shared_key`, `keepalive`; the endpoint-port pin documented |
| `crates/neko-runtime/src/singbox/compiler.rs` | `anytls` outbound; `naive` outbound and its closed TLS block |
| `crates/neko-runtime/src/lib.rs`, `warp/*`, `xray/mod.rs` | new-required-field plumbing and the WireGuard material |
| `crates/neko-store/src/actor.rs`, `crates/neko-runtime/tests/chain_live.rs` | updated for the new fields |

**Import / interface**

| Path | What changed and why |
| --- | --- |
| `crates/neko-import/src/protocols/uri.rs` | `naive+https`/`naive+quic`/`naive`; `anytls`; named Mieru/Juicity refusal |
| `crates/neko-import/src/structured.rs` | sing-box / Clash / legacy Neko Naive + AnyTLS; named refusals |
| `crates/neko-import/src/{detector,normalize,canonical,export,lib}.rs` | schemes listed so the parser is reached; validation; canonical URI and dedupe |
| `crates/neko-tui/src/server_details.rs` | Naive and AnyTLS rows; `WGx` rows are conditional now that the row can be a plain WireGuard link |
| `scripts/verify-static.py` | the seventh chain event; "six events" → "every event", so the next one cannot be added silently |
| `CHANGELOG.md` | the iteration 56 block |

**Not changed:** `Cargo.toml` and `Cargo.lock` — no new dependency (verified: `git status` shows
neither, and both `cargo check` runs used `--locked`).

---

## 5. Decisions, and one correction

Four records, because the code cites four distinct decisions:

| ADR | Decision |
| --- | --- |
| `ADR-0151` | the applied plan is asked whether its own upstream still answers, and is re-applied when it does not |
| `ADR-0152` | NaiveProxy is a node kind the pinned sing-box builds; only the TLS fields that outbound accepts |
| `ADR-0153` | AnyTLS is a node kind, not a Trojan variant |
| `ADR-0154` | a `WGx` sidecar is asked the question its own link can answer, and that question is decided once |

**Correction.** The inherited draft cited `ADR-0153` for both AnyTLS **and** the `WGx` probe split.
Those are different subjects, so the `WGx` references were **repointed** to `ADR-0154` (5 sites:
`warp.rs` ×3, `app.rs` ×1, `warp_node.rs` ×1) rather than left pointing at a record about AnyTLS.

---

## 6. Checks

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | **pass** |
| `cargo check --workspace --all-targets --locked` | **pass** |
| `cargo check --workspace --all-targets --locked --all-features` | **pass** |
| `cargo test --workspace --locked --no-fail-fast` | **1528 passed, 6 failed, 6 ignored** (see below) |
| `scripts/verify-static.py` | **234 passed, 0 failed, 1 warned** — identical to `HEAD` |
| `cargo clippy --workspace --all-targets --locked` | **0 warnings on lines this iteration added** (by attribution) |

Both require `export PATH="/opt/homebrew/bin:$PATH"` (Rust 1.99.0, edition 2024).

### 6.1 The six failures are old and environmental, not this iteration's

All six are `ps failed: Operation not permitted (os error 1)` — the sandbox denies `ps`:

* `neko-platform` (4): `identity::tests::{the_running_process_has_a_creation_time_identity,
  a_pid_no_process_can_hold_is_gone}`, `owner_lock::tests::{a_live_foreign_process_is_reported,
  a_recycled_pid_is_no_foreign_owner}`
* `neko-runtime` (2): `warp::engine::tests::{a_pid_file_whose_identity_does_not_match_is_left_alone,
  an_orphan_with_our_own_identity_is_terminated}`

`engine.rs`'s only change in this iteration is two `None` fields in a test fixture, which cannot
affect a permission error. Iteration 55's baseline was 1501/0/6, so the tree gained **27 tests**;
the six failures are a property of the machine, not of the change.

### 6.2 Baselines were measured, not assumed

* **`verify-static.py`:** run in a throwaway `git worktree` at `HEAD` → **234 / 0 / 1 warn**, the same
  as with the iteration's changes. (The 228 figure carried in project notes is stale.)
* **Clippy:** the tree is red at `HEAD`, so it was judged **by attribution** — every `--> path:line`
  was mapped against `git diff -U0`'s added ranges. Before fixing: **22 hits on added lines**. After:
  **0**. Total went 407 → 385, exactly the 22.
* **A clippy log can be stale** — the first capture was taken with `2>&1 > file`, which sends stderr
  to the terminal and stdout to the file, and clippy writes warnings to stderr. The run was redone as
  `> file 2>&1`.

### 6.3 One real defect in this iteration's own new test, found and fixed

`detector::tests::anytls_and_named_refusals_are_uri_lines` asserted that
`vless://id@…\nanytls://p@…` is `ImportFormat::Mixed`. It is **`Uri`**: `detect_format` returns early
when the whole input starts with a known scheme, and the line-walk that produces `Mixed` sits below
that — `Mixed` means the **first** line is not a URI. The assertion encoded a wrong expectation, so it
was corrected to assert `Uri` for the leading-scheme list and `Mixed` for a list behind a `#` comment,
which now covers both paths a newly added scheme must be found on. It fails before the fix and passes
after.

### 6.4 The 22 clippy warnings this iteration had introduced

19 × `doc_markdown` (`NaiveProxy`, `AnyTLS`, `WireGuard` need backticks in doc comments),
1 × `match_same_arms` (the five `=> false` arms in `ServerSpec::required_backend` were merged into
one, with the five reasons kept in the comment above it), 2 × `type_complexity` (the
`(String, u16, bool)` triple was spelled in three places, now `pub type LiveSidecarPorts`).

---

## 7. Commands

```sh
export PATH="/opt/homebrew/bin:$PATH"
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo check --workspace --all-targets --locked --all-features
cargo test --workspace --locked --no-fail-fast
~/.workbuddy-ai/binaries/python/versions/3.13.12/bin/python3 scripts/verify-static.py
```

### Manual verification, task 1 (the behaviour an automated test cannot reach)

1. Connect a Primary; with chain mode on, add an AUX. Confirm traffic flows.
2. **Cut the upstream** — reboot the router, or drop the Wi-Fi. Do not stop the app.
3. Within about 40 s (two probes 20 s apart) the log must show
   `chain.upstream_restarted` with `reason = "the upstream stopped answering"`, and the notice
   *"the upstream stopped answering through the applied Primary; reconnecting"*.
4. While the link stays down, the attempts must **back off** — roughly 15 s, 30 s, 60 s, 120 s, 240 s,
   then 300 s — and must **keep trying**, not stop.
5. Restore the link. The next successful probe must reset the ladder; a later outage starts at 15 s again.
6. **Suspend the machine** with a plan applied, wake it: the first probe must be immediate (no
   20 s wait), because monotonic deadlines did not advance while it slept.
7. **Stop the runtime** (`desired` becomes `None`): nothing may be restarted, however long it stays
   stopped.
8. Repeat step 2 with a `WGx` Primary and watch that it is **not** restarted in a tight loop — that is
   `ADR-0154` holding.

### Manual verification, tasks 2 and 3

Import a `naive+https://`, a `naive+quic://`, an `anytls://`, a `mieru://` and a `juicity://` link.
The first three must produce usable rows whose details pane shows the right network/security; the last
two must be refused **by name**, not as malformed input. Also import a multi-line subscription whose
first line is a `#` comment and confirm the entries are still found (`Mixed`).

---

## 8. What is not done, and the limits

* **NaiveProxy needs Cronet.** The outbound depends on the build shipping `libcronet.so` /
  `libcronet.dll`. A machine whose `sing-box` lacks it fails **at start**, not at compile, and the
  engine's own words are the report. This is stated rather than worked around; there is nothing to
  work around without shipping a different engine build.
* **Mieru and Juicity are refused, not emulated.** Neither pinned engine implements them, and claiming
  support the engines do not have would be worse than a precise refusal. Revisit only when a pin moves.
* **A heal re-applies the user's existing plan.** The supervisor never picks a different node —
  choosing a server is the user's decision, and a product that silently switched nodes after a reboot
  would be harder to debug than one that reconnects the node that was chosen.
* **Only the Primary's path is probed.** A plan whose AUX hop is dead while its Primary answers is not
  detected by this loop; for sidecars that have one, that remains `ADR-0144`'s question.
* **Both probe endpoints blocked ⇒ a working plan is healed.** Two independent endpoints make this
  unlikely; it is not impossible, and it is why the ladder is capped rather than aggressive.
* **A `WGx` sidecar no longer proves it is WARP** — only that traffic passes. That is the honest
  ceiling: a WireGuard server cannot answer for Cloudflare.
* **The WARP code's structure still carries traces of the older model** in which the WARP group was a
  subsystem of its own. Per the maintainer's note, that history is expected and was deliberately **not**
  restructured here: it is not required for the reported fault, and restructuring it would have put an
  unrelated change into an iteration whose checks would then cover two things at once.
* **`wgx`-in-`wgx` in a chain remains open** from iteration 52, untouched here.

---

## 9. What matters for the next iteration

1. **The `WGx` restructure is the natural next piece** — the behaviour is now recorded in `ADR-0154`,
   so a cleanup has a decision to work from and a test to keep green
   (`warp::engine::tests`, `profile.rs::requires_warp_probe`).
2. **`chain.*` events are still not implemented** (iteration 49 §11.3). The supervisor emits
   `chain.upstream_restarted` through `tracing`, which is what §9 asks for, but the event bus does not
   carry it — so the TUI cannot show a reconnect without polling.
3. **The AUX-hop blind spot** in §8 is the next honest gap in recovery: a chain whose first hop is fine
   and whose second is not is currently invisible.
4. **Next free ADR number: 0155.**
5. `project.json` is **still stale at 30**; left alone by the standing precedent.
