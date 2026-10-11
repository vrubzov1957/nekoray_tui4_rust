# nekotui-rs — iteration 50 report (§9's chain diagnostics, the `[C]` mark, and the footer the maintainer specified)

**Status: SUCCESS** for the iteration's declared scope. Six items were taken: §9's mandatory chain
diagnostics (which iteration 49 recorded as absent and which are now the handbook's own last code
item), the `[C]`-mark defect the maintainer reported as F1, the `m` window's freeze and its chain map
(F3), the footer and header-button restyle (F4), and a **diagnosis** of the Reality-in-chain failures
(F2). F2 is the one item that is deliberately **not closed** — it is recorded as a finding with a
runbook, and no chain code was changed on the strength of a hypothesis.

Base: `HEAD` = `cf74af0` (iteration 49 merged through PR #1; tree clean).
Environment: macOS arm64, Rust 1.99.0.

> **§10 is a late section, added after this report was first written.** The maintainer reviewed the
> running mode and sent four refinements, one of which turned out to be a defect this iteration had
> **only half fixed** — the `m` window's freeze. §10 records them, with its own files and checks tables;
> the tables above are left as they were measured.

---

## 1. The audit the task asked for

Read against the handbook's strict order, after this iteration:

| Step | Handbook's exit | State after iteration 50 |
|---|---|---|
| Шаг 0 — gates `G0` | `S-CFG`, `S1`, `S3`, `S5` recorded | **unchanged**, passed. No pin moved (`R13`). |
| Шаг 1 — `P0.4`, `P0.3` | the golden and the restart test | **unchanged**, passed. |
| Шаг 2 — `P0.1`, `P0.2` | both fixed | **unchanged**, passed. |
| Шаг 3 — PR A | domain, runtime, control | **unchanged**, passed. |
| Шаг 4 — PR B | API and TUI | **complete** — and this iteration adds the two things iteration 49's §11.3 named as still missing from the *mode*: §9's diagnostics, and the chain map's endpoints. |
| Шаг 5 — hardening | `§14.3` matrix | **not started** — no stand. |
| Шаг 6 — docs & release | ADR, `CHANGELOG`, CI, the two smokes | **done except the two smokes** — `ADR-0139`, the `CHANGELOG` section, the Reality finding. |

**§9 was the handbook's own next item.** Iteration 49's §11.3 said so in its own words: "§9's
mandatory chain logging is not implemented … This is the next iteration's first item: it is
mechanical, and its absence is what made this investigation necessary." It is done.

---

## 2. What was done

### 2.1 F1 — the `[C]` mark, fixed at its root

**The defect.** In the group being looked at, results measured through a chain carried no `[C]`; a
switch to another group and back made them appear.

**The cause.** Two hand-written appliers of a `ServerPatch` onto a cached `ServerSummary`:

* `neko-control/src/catalog.rs::apply_patch` — the daemon's active catalogue. Iteration 49 §11.2 fixed
  this one to carry `measured_via_chain`.
* `neko-tui/src/app.rs`, the `Event::ServerPatched` arm — the **interface's own copy**, which applies
  every field *except* `measured_via_chain`. The interface renders from its own copy, so a live patch
  dropped the mark; only a full catalogue re-install (which is what a group switch triggers) brought it
  back.

**The fix.** The mapping moved onto the type it is about:
`neko_domain::ServerSummary::apply_patch(&mut self, update_rev, &ServerPatch) -> bool`. It owns the
`update_rev` staleness guard and the tri-state contract for the mark (`None` leaves it alone), and both
call sites use it. `neko-control`'s free function is deleted; the TUI's arm is one expression.

The lesson iteration 49 wrote down — "a cache that drops a field is a second, disagreeing answer to the
same question" — is applied to the copy it did not touch. A third copy is how this would happen again.

### 2.2 §9 — the six chain diagnostics

Six events, under one `tracing` target, to the existing rotating stream. No new file, no new stream.

| Event | Site | Fields |
|---|---|---|
| `chain.intent_changed` | `neko-control/src/app.rs::set_chain`, **after** the no-op shortcut | `enabled`, `generation` |
| `chain.applied` | `neko-runtime/src/coordinator.rs`, where `applied_chain` is computed | `applied`, `generation`, `epoch`, `primary`, `primary_restarted` |
| `chain.refused` | `neko-control/src/chain.rs`, both refusal sites | `code`, `server`/`protocol`, `role`, `block` |
| `chain.port_retry` | `neko-runtime/src/chain.rs::choose_chain_port`, per skipped busy port | `port` |
| `chain.sidecar_restarted` | `neko-control/src/warp.rs` (existed; repointed to the constants) | `node`, `epoch`, `port`, `reason` |
| `chain.measure_cancelled` | `neko-runtime/src/tester.rs`, **only** for a chained cancellation | `endpoint`, `protocol` |

**Where the names live, and why.** `neko-domain` is the pure crate and has **no `tracing` dependency**;
it must not gain one, because logging is I/O. `neko-runtime` and `neko-control` both emit and neither
depends on the other. So the six names are `pub const` strings in `neko-domain/src/chain.rs`
(`CHAIN_LOG_*`, collected in `CHAIN_LOG_EVENTS`), and each site emits
`target: neko_domain::CHAIN_LOG_TARGET, event: neko_domain::CHAIN_LOG_…`. One spelling, no dependency
moved, no boundary crossed.

Two design points worth naming:

* `chain.applied` is emitted for **both** outcomes, with `applied = false` when the intent is on and
  nothing was applied. That is the "why is my chain doing nothing" case, and a log that were silent in
  exactly the case that generates the report would be a log that answers nothing.
* `chain.measure_cancelled` fires only for a **chained** cancellation. A direct cancellation is not a
  chain event, and reporting it would make the event useless as a filter.

**The redaction half was already done** — `password`/`pass` are in
`neko-runtime/src/warp/redact.rs::SECRET_KEYS` with a test — and is not re-done. What this iteration
adds is the static invariant.

**`scripts/verify-static.py`** gains a two-half check: each of the six names is defined in
`neko-domain`, **and** each is referenced from a call site outside it. Either half alone is the failure
mode this exists for — a name nobody emits is precisely what iteration 49 found.

### 2.3 F3 — the `m` window: the freeze, and the map's endpoints

**F3a — the freeze.** Two things in the window's path did work the draw path must not do:

* `neko_platform::net::lan_interface()` was called **inside the render arm** (`modal/mod.rs`, the
  `ModalState::Connections` branch). It runs `if_addrs::get_if_addrs()` — a full interface enumeration —
  plus a UDP socket connect, **once per frame**, up to sixty times a second during any animation, for a
  value that changes when the machine's network changes and at no other time.
* Opening the window awaited `client.zapret_exits()` — which spawns the container runtime's CLI three or
  four times — **with no bound at all**, on the thread that draws the interface.

The interface is now sampled when the window opens and on `r` and cached on `UiState`
(`UiState::lan_interface`), and the render arm reads the cache. The exit probe goes through one helper
bounded by `ROUTER_CHECK_BUDGET` — the same budget `check_router` already used, hoisted to module scope
so the two cannot drift — and a read that does not answer in time is recorded as `RouterProbe::Silent`,
one strike, rather than being left to look like "there are no exits".

The zapret *action* probes were deliberately left unbounded: those are explicit user work on a
container, where waiting for the daemon is the operation rather than an obstacle to drawing.

**F3b — the map.** `ChainMap` takes an `EndpointLookup` and prints `host:port` per hop instead of the
node's name. A chain is a **path**, and two hops a subscription gave the same name are
indistinguishable in a map that prints names — which is the moment the map is needed. A hop the
catalogue does not hold prints `unknown` rather than being dropped: a route with a hole in it is a
truthful picture of a plan naming a server this group does not contain.

### 2.4 F4 — the footer and the chain button

**F4a — the labels.** `ChainFooter` becomes `Off | Pending | Ready | Active { chains }`, reading
`[CHAIN PENDING]`, `[CHAIN READY]`, `[CHAIN ACTIVE (n)]`. This replaces §7.3's cut, which separated the
two *plan* states from each other; the maintainer's cut separates "not carrying traffic" from "carrying
traffic", which is the better one for a one-line label, and the old distinction stays where it was
already drawn — the `m` map. The Primary's name leaves the footer for the same reason.

**F4b — the colour.** The footer's tinted band is gone. While the intent is on, the footer's **key
hints** and the chain label are red and the background stays `MANTLE`. `theme::CHAIN_FOOTER_SURFACE` is
**removed**, not left unused, so that "the footer is tinted while chain is on" cannot return without
reintroducing the constant and its call site together. `ADR-0037` holds: the label names the state in
words, so the colour is never the only signal.

**F4c — the button.** `ControlKind::Chain(bool)` becomes `ControlKind::Chain(ChainControl)` with
`Off` / `Armed` (blue) / `Active` (purple). `Active` is "at least one chain is running", and it borrows
the active zapret tier's colour as asked. `Armed` keeps §7.2's blue, so a plan waiting for a Primary is
still lit. The shape is `ZapretControl`'s, for `ZapretControl`'s reason.

### 2.5 F2 — the Reality-in-chain finding, and the protocol survey

**Not closed, by design.** `docs/architecture/chain-reality-in-chain-findings.md`.

What the pinned sources establish:

* `reality verification failed` is **sing-box's own** string (`common/tls/reality_client.go:238`), so the
  failing party is the AUX and the failure is the client rejecting the server's certificate — the server
  did not recognise the handshake as one of its own and fell back to proxying the site it borrows.
* The chain is a **byte-transparent SOCKS hop**. The only thing the compiler changes on a chained
  outbound is the removal of a *configuration* key (`strip_domain_resolver`, `CD-08`); nothing rewrites
  the stream. And the ClientHello's raw bytes are the handshake's AEAD additional data, so a
  byte-level corruption would not produce this message anyway.
* Xray's `minClientVer` — a genuine sing-box-versus-Xray interop hazard, since sing-box writes `1.8.1`
  into the version bytes — is **parsed but never compared** in the pinned revision.

Three hypotheses survive, each with its check: **H1** a subscription whose `shortId`/`publicKey`/SNI
does not match the server (fails with the chain off too; the first thing to test and the most likely);
**H2** `CD-08`'s `strip_domain_resolver` changing how a **hostname-named** node is resolved under a
chain — the only difference our own compiler introduces, and the only one that would produce a code
change; **H3** the `WGx` primary's WireGuard path, whose live half (`S3`) was never run.

**The protocol survey** concludes that Hysteria2 and TUIC **are** encapsulated — they chain today and
get a warning by design (`M-10`), and nothing is missing in the compiler. The only outstanding work is
the two deferrals the handbook already names: the Xray-required AUX path (`§15.2`, PR C) and Mu
(blocked on `usque` having no upstream-proxy option). Neither is a bug, and neither should be attempted
without amending the handbook, because both are recorded decisions with stated return conditions.

---

## 3. Changed and new files

### Modified

| File | Change and why |
|---|---|
| `crates/neko-domain/src/server.rs` | `ServerSummary::apply_patch` — the one applier (F1) — plus `server_patch_tests` (3). |
| `crates/neko-control/src/catalog.rs` | the free `apply_patch` deleted; the arm calls the method (F1); its test repointed. |
| `crates/neko-tui/src/app.rs` | `Event::ServerPatched` uses the method (F1); `UiState::lan_interface` sampled on open and on `r` (F3a); `read_exits_for_the_window` and the hoisted `ROUTER_CHECK_BUDGET` (F3a). |
| `crates/neko-domain/src/chain.rs` | the six `CHAIN_LOG_*` names, `CHAIN_LOG_EVENTS`, `CHAIN_LOG_TARGET` (§9). |
| `crates/neko-control/src/chain.rs` | `chain.refused` at both refusal sites (§9). |
| `crates/neko-control/src/app.rs` | `chain.intent_changed` in `set_chain` (§9). |
| `crates/neko-runtime/src/coordinator.rs` | `chain.applied`, both outcomes (§9). |
| `crates/neko-runtime/src/chain.rs` | `chain.port_retry` (§9). |
| `crates/neko-control/src/warp.rs` | `chain.sidecar_restarted` repointed to the constants (§9). |
| `crates/neko-runtime/src/tester.rs` | `chain.measure_cancelled`, chained cancellations only (§9). |
| `crates/neko-tui/src/chain_view.rs` | `ChainFooter` reshaped, `ChainControl` + `chain_control`, `EndpointLookup` replacing `NameLookup`, the map's endpoints (F4a, F4c, F3b). |
| `crates/neko-tui/src/render.rs` | red hints, no chain surface, `ChainControl` plumbing, three rendered-buffer tests (F4b, F4c). |
| `crates/neko-tui/src/theme.rs` | `CHAIN_FOOTER_SURFACE` removed, with the reason in its place (F4b). |
| `crates/neko-tui/src/state.rs` | `UiState::lan_interface` (F3a). |
| `crates/neko-tui/src/modal/mod.rs` | the map's endpoint lookup; the LAN value read from state; the map test's fixture (F3). |
| `scripts/verify-static.py` | the two-half §9 invariant (+3 checks). |
| `CHANGELOG.md` | the `Unreleased — iteration 50` section. |

### New

| File | Why |
|---|---|
| `docs/adr/ADR-0139-one-applier-and-the-footer-s-three-states.md` | the seven decisions and what was rejected. |
| `docs/architecture/chain-reality-in-chain-findings.md` | F2's finding, the three surviving hypotheses and the runbook. |
| `docs/working/nekotui-rs-iteration-50-working.md` | the plan and the journal. |
| `docs/iteration_reports/nekotui-rs-iteration-50-report.md` | this report. |

**No new dependency, no new Cargo feature, no new process, no schema change, no new table** (`R10`,
`CD-20`).

---

## 4. Architectural decisions

* **ADR-0139** — seven decisions: the `ServerPatch` applier lives on `ServerSummary`; §9's event names
  are `neko-domain` constants with the emissions in the two I/O crates; the footer's label is three
  states and its signal is the text colour; the header button has a third state; the chain map names
  hops by endpoint; nothing that draws may enumerate interfaces or spawn a container CLI unbounded; and
  the Reality-in-chain report is a finding rather than a fix.
* Rejected, each with its reason in the ADR: a third copy of the patch mapping; adding `tracing` to
  `neko-domain`; keeping the footer's surface and recolouring it; making the `m` modal's data flow
  async; bounding the zapret *action* probes; and "fixing" H2 by reinstating `domain_resolver` (which is
  `CD-08`'s recorded decision, and the leak it prevents is real).

---

## 5. Checks

Every command below ran in this environment. Nothing is marked passed that did not run.

| Command | Result | Note |
|---|---|---|
| `cargo fmt --all` then `cargo fmt --all -- --check` | **passed** | applied, then clean; run after the last edit. |
| `cargo check --workspace --all-targets --locked` | **passed**, warning-free | |
| `cargo check --workspace --all-targets --all-features --locked` | **passed**, warning-free | |
| `cargo test --workspace --locked --no-fail-fast` | **1293 passed, 6 failed, 6 ignored** | the 6 are the known environmental set: `4 × neko-platform` (2 `identity`, 2 `owner_lock`) + `2 × neko-runtime::warp::engine`, all `ps failed: Operation not permitted` — the sandbox refuses `/bin/ps`. Iteration 49 measured 1285, so this iteration adds **8** tests. |
| `python3 scripts/verify-static.py` | **194 passed, 0 failed, 1 warned** | iteration 49 measured 191; the +3 are this iteration's §9 checks. The warning is the in-tree `dist`/`target`/`.git` hygiene notice, which cannot fail a gate. |
| clippy, by **attribution** | **0 findings on the lines this iteration added** | each finding's `file:line` mapped against `git diff -U0`'s added ranges: 387 findings tree-wide, **0** of them on an added line. The tree total is not comparable across runs (the memory records 386 cold vs 126 warm in one sitting), which is why the gate is attribution. |
| `cargo test -p neko-tui --lib` | **220 passed** | iteration 49 measured 216. |
| `cargo test -p neko-domain --lib` | **91 passed** | iteration 49 measured 88. |
| `cargo test -p neko-control --test chain_slice` | **16 passed** | unchanged. |
| `just chain-spikes` | **not run** | no pin changed (`R13`). The `#[ignore]`d suite still compiles under both feature configurations. |
| the delivery archive, unpacked, re-verified | **195 passed, 0 failed, 0 warned** | `dist/nekotui-rs-iteration-50.tar.gz`, 1517 entries, 6.3 MB. The in-tree run warns once about the in-tree `dist`/`target`/`.git`; unpacked there is nothing to warn about, so the count is one check cleaner — which is the check that proves the exclusions worked. `tar tzf` finds no `target`, `dist`, `.git`, `tmp`, `node_modules`, cache or `.DS_Store` entry. |
| the manual `S-A…S-K` scenario on Linux | **not run** | no stand. |
| the CI workflows themselves | **not dispatched** | manual-only by design; a human runs them. |

---

## 6. Exact commands to build, run and verify

```sh
export PATH="/opt/homebrew/bin:$PATH"
cd /Users/user/Dev/nekoray_tui4_rust

# This iteration's own pieces.
cargo test -p neko-domain --lib server_patch
cargo test -p neko-tui --lib chain_view
cargo test -p neko-tui --lib chain_footer_render
cargo test -p neko-tui --lib chain_map_render
cargo test -p neko-tui --lib runtime_controls

# The release gate for this iteration.
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo check --workspace --all-targets --all-features --locked
cargo test --workspace --locked --no-fail-fast
python3 scripts/verify-static.py

# The pinned-engine gates, and the CI job they mirror.
just chain-spikes
just chain-check
```

**Manual verification of the surface.** `just dev`, then:

* **F1.** Connect as the Primary with a chain applied, then run `l` on a **non-primary** row and stay in
  the group. The cell comes back with `[C]` **without** a group switch. (Before this iteration it
  needed one.)
* **F4a/b.** `Shift+C` with nothing connected → the footer reads `[CHAIN PENDING]`, the footer's key
  hints and that label are **red**, and the footer background is unchanged. Connect a row and confirm
  the chain → `[CHAIN READY]`. Connect an AUX → `[CHAIN ACTIVE (1)]`, and with two → `[CHAIN ACTIVE
  (2)]`.
* **F4c.** The header's `C` button is blue while a plan waits for a Primary and **purple** once a chain
  is carrying traffic — the same purple an active zapret tier takes.
* **F3a.** `m` opens without a visible stall, and its first line is the LAN address; `r` re-reads it.
* **F3b.** The `m` window's `Chain map:` block prints `host:port → host:port → destination`, not node
  names.
* **§9.** With a chain applied, the log carries `chain.applied` with the generation and epoch. With the
  intent on and nothing connected, it carries the same event with `applied = false`. Measuring an
  Xray-required row while a chain is applied logs `chain.refused` with `role = "measurement"`.

---

## 7. Known limitations

* **F2 is not closed.** Three hypotheses survive and none is eliminated without a live stand. The
  most likely (H1) is a subscription whose `shortId`/`publicKey`/SNI does not match the server, and it
  fails with the chain off too — so it is the first thing to test. **Nothing here should be reported as
  a chain defect until H1 has been run.**
* **H2 is the one hypothesis that is ours.** `CD-08` removes `domain_resolver` from a chained outbound,
  and what sing-box falls back to for a hostname-named node is not the same path the unchained case
  takes. If H2 is confirmed, the fix is to point the key at a resolver that goes **through** the chain —
  a change to a recorded decision, needing its own ADR.
* **`S3`'s live half is still not run** (the `WGx` primary's transport), and neither is anything else
  that needs a running Primary. The `chain_slice.rs` header names the gap.
* **The zapret stop on enable is still not asserted end to end** (it needs an engaged tier, which needs
  the container router).
* **Шаг 5 and the two-platform smoke are untouched.** They need a Linux stand and, for the smoke, macOS
  arm64 and Windows x86_64. They remain the whole of the code-side gap to 0.2.0.
* **The tree-wide clippy count is not a comparable number.** This iteration measured 387; iteration 49
  reported 299. The memory records the same command producing 386 and 126 in one sitting depending on
  cache warmth, which is why the gate is attribution and not a total.

---

## 8. What the next iteration should do

1. **F2's H1, then H2.** H1 is cheap: measure a failing node with the chain **off**. If it fails there
   too, the chain is innocent and the finding closes as a subscription problem. H2 is the one that would
   produce a code change, and it is testable with `dig` plus a diff of the dialled address.
2. **Шаг 5 — the hardening matrix and the chaos tests**, and the manual `S-A…S-K` scenario on a Linux
   stand. The largest remaining block, and it cannot be done from here.
3. **The two-platform smoke** (macOS arm64, Windows x86_64) — the other half of the release gate.
4. **`S3`'s live half**, on any pin bump or before 0.2.0, since it is the `WGx` primary's transport and
   H3 depends on it.
5. **The plan-identity migration**, if the product decides a chain of one server is worth it
   (`ADR-0138` has the four steps).

---

## 9. Overall readiness after iteration 50

Two numbers, because they answer two different questions: **by the handbook** — how much of the plan
the document lays out is done; **by chain functionality** — how much of the mode a user can actually
use. They differ because the handbook's later steps are release work. Both are estimates and the
arithmetic is shown, so they can be argued with rather than trusted.

### 9.1 By the handbook's bootstrap sequence — ≈ 79 %

Unchanged from iteration 49, and that is the honest reading: this iteration took the handbook's **last
remaining code item** (§9, which lives inside Шаг 4's exit criterion rather than being a step of its
own) and three defects the handbook never described. Шаг 5 is still 0.0 and is still 20 % of the weight,
and it is still not a code gap — it is a stand.

| Step | Content | Weight | Done | Why that fraction |
|---|---|---|---|---|
| Шаг 0 | gates `G0` | 5 | **0.7** | All four recorded and green, but `S1`/`S3` only in their **config** halves. |
| Шаг 1 | `P0.4`, `P0.3` | 5 | **1.0** | Landed. |
| Шаг 2 | `P0.1`, `P0.2` | 5 | **1.0** | Landed. |
| Шаг 3 | PR A | 25 | **1.0** | Landed. |
| Шаг 4 | PR B: API and TUI | 25 | **0.97** | All ten modals, the marker, §9's diagnostics and the map's endpoints. The missing 0.03 is §3.5's third exit item — the manual `S-A…S-K` scenario on **Linux**. |
| Шаг 5 | hardening | 20 | **0.0** | Not started; no stand. |
| Шаг 6 | ADRs, `CHANGELOG`, `upstream-pinning.md`, `release.md`, the CI, the two smokes | 15 | **0.75** | `ADR-0139` joins the chain records, the `CHANGELOG` is current. The two-platform smoke is not run. |
| | **total** | **100** | | **0.05·0.7 + 0.05 + 0.05 + 0.25 + 0.25·0.97 + 0 + 0.15·0.75 = 79.75 → ≈ 79 %** |

### 9.2 By chain functionality — ≈ 96 % of the MVP, ≈ 66 % of a shippable 0.2.0

Read against §15.1's MVP list. The MVP figure rises by one point because §9's diagnostics and the map's
endpoints were the last two items the MVP list was missing; the shippable figure rises by one for the
same reason and is otherwise unchanged, because a release still requires the chaos tests and the
two-platform smoke.

| §15.1 item | State |
|---|---|
| intent, `Shift+C`, footer, button, map in `m` | **done**, and this iteration restyles all three surfaces as specified |
| modals M-1…M-10 | **10 of 10** |
| the `· chain` / `[C]` marker on results | **done**, and now visible without a group switch |
| `chain-in` on a sing-box Primary; aux VLESS/VMess/Trojan/SS/SOCKS | **done** |
| WGx through the Xray sidecar | **done**; `S3`'s config half green, its live half not run |
| Hy2 and TUIC with a warning | **done** — and the survey in §2.5 confirms nothing is missing |
| zapret stopped on enable, refused with M-6 | **done** |
| the `P0.1`–`P0.4` fixes in the same release | **done** |
| `POST /v1/runtime/chain`, migration `0019`, docs, ADRs, `CHANGELOG` | **done** |
| **§9's diagnostics** | **done this iteration** |

### 9.3 What is left, in the order it should be taken

1. **F2's H1, then H2.** Cheap, and it is the only open question about the mode's *correctness* rather
   than its release readiness.
2. **Шаг 5: the hardening matrix and the chaos tests**, plus the manual Linux scenario.
3. **The two-platform smoke.** The other half of the release gate.
4. **`S3`'s live half** — the `WGx` primary's transport, which H3 depends on.
5. **The plan-identity migration**, if a chain of one server is judged worth it.

Items 2–3 are what stand between this tree and 0.2.0, and neither can be done from here. Everything the
handbook asks a keyboard and a macOS machine to do is now done.

---

## 10. Late section — four refinements from the maintainer, and a freeze this iteration had only half fixed

Added after the maintainer reviewed the running mode. One of the four is a **defect this iteration
reported as fixed and had not fixed**, and it is the reason this section exists rather than a quiet
edit: §2.3 bounded the `m` window's container probe and removed its per-frame syscall, and the freeze
**remained, every time the window was opened**. The cause was a third read that §2.3 did not look at.

### 10.1 The freeze was `runtime_flows`, awaited every second

`AppService::runtime_flows` queries up to **three** sing-box clash controllers — TUN, Primary, Aux — each
under a **1.2 s** budget. The window awaited it:

* when it opened,
* again on its **one-second tick**, and
* again on `r`.

So a single unresponsive slot is a second of frozen interface per refresh, and two are two and a half. The
duration is set by the **timeouts**, not by the data — which is why the maintainer's observation ("there
is only one chain and ten connections") was the right observation and the wrong suspect. §2.3's bounded
exit probe made the *other* blocking read finite and left this one untouched.

The fix is the rule the codebase already states twice — `PendingZapret`'s "opening the view must not wait
for a read", and `request_router_check`'s slot for exactly this shape. The window now **awaits nothing**:
both reads are issued through `PendingWork` and land on the state.

* `PendingFlows` is a new slot; its answer lands in `UiState::live_flows`.
* The exit probe reuses the existing router-check slot.
* `ModalState::Connections` keeps only its `error`; the flows moved to the state, because the read is
  issued off the render thread and must land somewhere that outlives a window the user can close and
  reopen while it is in flight.
* `live_flows` is an `Option`: `None` renders as `reading…` and `Some(vec![])` as `(none)`, which is the
  difference between "we have not looked" and "there are none" — the same distinction `zapret_exits`
  already makes for the same reason.
* The reads are also made **asynchronous at the source of the keystroke**: `r` is the key a user presses
  *because* something looks stale, and it must not be the one that freezes.

### 10.2 The footer's signal is blue and inverted, not red

§2.4 painted the hints and the label `RED` on a plain surface. The maintainer asked for **blue**, and for
the **inverted** shape — a solid blue block with the dark base colour for the text, which is what an
active zapret key already looks like. The square brackets are gone with it: the chip is what says
"badge", and `[…]` on top of it would be two ways of saying the same thing.

The test asserts the `BLUE` **background** rather than a blue foreground, and that is deliberate: the
ordinary footer's key hints already print blue glyphs on `SURFACE`, so a foreground check could not tell
the two footers apart.

### 10.3 The chain map starts at `You`, and resolves a Primary from another group

Two changes to `ChainMap`, one of them a defect:

* The route reads `You → host:port → host:port → destination`. Without the first hop the leftmost
  endpoint looks like where the traffic *begins*, which is the one thing a chain's map must not imply.
* **The reported `unknown`.** A chain whose Primary is a WARP node showed `unknown` while the user was
  looking at a subscription group. The cause is structural, not a lookup bug: `UiCatalog` holds **one
  group's** rows and a WARP node lives in a group of its own (`ADR-0112`), so the Primary had no row to
  resolve. `UiState::seen_endpoints` is now the session's memory of every row it has loaded — filled
  through `UiState::install_catalog`, consulted after the live catalogue — so a Primary whose group was
  ever on screen resolves. A server never loaded this session still reads `unknown`, which is the
  previous answer, so the cache can only ever answer more and never fabricates one.

### 10.4 Files, this section only

| File | Change |
|---|---|
| `crates/neko-tui/src/state.rs` | `UiState::{live_flows, seen_endpoints}`; `install_catalog`, `remember_endpoints`, `server_endpoint`; `ModalState::Connections` loses `flows`; 3 tests. |
| `crates/neko-tui/src/app.rs` | `PendingFlows` + the `flows` slot; `request_flows` / `apply_pending_flows`; the open path, the one-second tick and `r` all issue instead of awaiting; `read_exits_for_the_window` deleted in favour of `request_router_check`; four catalogue installs routed through `install_catalog`. |
| `crates/neko-tui/src/modal/mod.rs` | the flow list read from `state.live_flows` with `reading…`/`(none)`; the map's lookup through `state.server_endpoint`; 2 tests. |
| `crates/neko-tui/src/chain_view.rs` | the labels lose their brackets; the route gains `You →`; test expectations. |
| `crates/neko-tui/src/render.rs` | `BLUE` inverted chips instead of `RED`; the label padded as a chip; the footer tests assert the block. |
| `docs/adr/ADR-0139-*.md` | decisions 3, 5 and 6 revised; the revision recorded in the status line. |
| `CHANGELOG.md` | the bullets rewritten to the shipped behaviour. |

### 10.5 Checks, re-run after this section

| Command | Result | Note |
|---|---|---|
| `cargo fmt --all` then `--check` | **passed** | applied, then clean. |
| `cargo check --workspace --all-targets --all-features --locked` | **passed**, warning-free | |
| `cargo test --workspace --locked --no-fail-fast` | **1298 passed, 6 failed, 6 ignored** | the same environmental 6 (`4 × neko-platform` + `2 × neko-runtime::warp::engine`). §2's figure was 1293, so this section adds **5** tests. |
| `python3 scripts/verify-static.py` | **194 passed, 0 failed, 1 warned** | unchanged; the warning is the in-tree hygiene notice. |
| clippy, by **attribution** | **0 findings on the lines this iteration added** | 387 tree-wide, none on an added line. |
| `cargo test -p neko-tui --lib` | **225 passed** | §2 measured 220. |

### 10.6 What this changes about §2's claims

Two of §2's statements are now **superseded**, and the report says so rather than leaving them to be
discovered:

* **§2.3's "the `m` window no longer freezes" was wrong.** It bounded one of the two blocking reads and
  removed a per-frame syscall; the window still froze, on a read §2.3 never examined. The claim holds now
  for a different reason — the window awaits nothing at all.
* **§2.4's "the hints and the chain label are red" is superseded** by §10.2's blue inverted chips.

Nothing else in §2 changed, and the readiness figures in §9 stand: this section fixed a defect and
followed a styling request, and neither moves a step of the handbook's bootstrap sequence.

### 10.7 A second follow-up pass — the `m` window's presentation

Three items, all about the same window, from a screenshot of it on the maintainer's machine
(`m_modal.png`).

**`(no exits)` was noise, and it is gone.** The window printed it whenever the container router answered
and this product had started no exits — which on a machine that does not use zapret at all is a claim
about a subsystem nobody asked about, wedged between two sections that do have content. The three-state
distinction the code already documented (not read / read and empty / read with rows) survives; only the
middle state stops speaking. `(exits not read — open this window again)` is kept, because that one is a
fact the window owes the user.

**The window reads as sections instead of a wall.** One level of indentation under each heading
(`modal::indent`) and a blank line between sections (`modal::section`) — the whole of the treatment,
because a table or a box per section would be more chrome than this window can carry. Two things follow
from the same reading:

* the `Chain map:` heading is gone: the map's own first line (`Chain: active`, `Chain: waiting for a
  primary`) already is one, and a heading over a heading spends a third of the window's height saying the
  same thing twice;
* a flow's `rule` is shown only when it is **not** `final`. `final` is the default outbound — the rule
  every connection that matched nothing more specific takes — so printing it on nearly every row spent
  the widest part of the line on the one value the reader already assumes, and it is what pushed these
  rows past the modal's width and into a wrap. A **named** rule is kept: that is the interesting case.

**The body scrolls, and the hint is pinned.** The flow list is unbounded and the modal is not, so the rows
past the bottom edge could not be read at all. `↑`/`↓` (and `k`/`j`), `PgUp`/`PgDn`, `Home`/`End` move
`ModalState::Connections::scroll`; the body is a `Paragraph::scroll` and the hint is a separate pinned
line, the shape `ModalState::GroupManager` already uses — folding the hint into the scrolling paragraph
let it ride the rows off the bottom edge, which is a regression that modal had already fixed.

The offset is clamped **in the render and written back there**, which is why `modal::render` now takes
`&mut UiState`. The render is the only place that knows the view height, and clamping for display alone
would leave the stored value beyond the end and make the first several `↑` presses look dead after the
list shrank. `End` stores `u16::MAX` and lets that same clamp land it on the last page, so the key
handler needs to know nothing about geometry. This is the same shape as `rows_formatted_this_frame`: a
measurement only the draw can make, recorded for the code that has to act on it.

**Cyclic scrolling was rejected.** The request's phrasing allowed it; clamping is what every pager in this
interface already does, and a list that silently jumped from the last row to the first would be a second
navigation idiom inside one window.

| Check | Result |
|---|---|
| `cargo fmt --all -- --check` | **passed** |
| `cargo check --workspace --all-targets --all-features --locked` | **passed**, warning-free |
| `cargo test --workspace --locked --no-fail-fast` | **1300 passed, 6 failed, 6 ignored** — the same environmental six; §10.5 measured 1298, so this pass adds **2** |
| `cargo test -p neko-tui --lib` | **227 passed** — §10.5 measured 225 |
| `python3 scripts/verify-static.py` | **194 passed, 0 failed, 1 warned** — unchanged |
| clippy, by **attribution** | **0 findings on the lines this iteration added** |

Three tests were added for the three items: an empty exit list is silent while an unread one is not; a
long flow list scrolls, the clamp lands on the last page, and the hint stays pinned at both ends; and the
chain map's route assertion was repointed at the heading-less block. A fourth (`an_unread_flow_list_says_so`)
already existed from §10.1.
