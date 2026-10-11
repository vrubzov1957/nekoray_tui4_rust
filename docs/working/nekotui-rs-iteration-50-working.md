# nekotui-rs — iteration 50 working doc

**Scope: §9's mandatory chain diagnostics (the handbook's own declared next item), the `[C]`-mark
refresh defect the maintainer reported as F1, the `m`-window freeze and its chain map (F3), the chain
footer and header-button restyle the maintainer specified (F4), and a diagnosis of the Reality
verification failures in chain mode (F2).**

Base: `HEAD` = `cf74af0` (iteration 49 merged, tree clean). Branch: continue on `main`, or a fresh
`feat/chain-mode-20261011` — iteration 49's work is already merged into `main` through PR #1.
Constitution: `docs/architecture/nekotui-implementation-chain-handbook-v1.md` (§7.3, §7.4, §9, §11.2).
Motivation: `docs/research/nekotui-chain-research-v3.md`.
Previous status: `docs/iteration_reports/nekotui-rs-iteration-49-report.md` — read §9, §10 and §11.

Environment: macOS arm64, Rust 1.99.0. `export PATH="/opt/homebrew/bin:$PATH"` first, always.
Python for the static verifier: `~/.workbuddy-ai/binaries/python/versions/3.13.12/bin/python3`.

---

## 0. How to use this document

Read §1 (why these six items and not others), then §2 (the item-by-item design), then §6 (the
progress table — **update it after every completed item**). §3 is the file map, §4 the traps, §5 the
checks. If context is lost, §1 + §2 + §6 are enough to resume: §2 states each change as an
instruction, not as a narrative.

---

## 1. Why this scope

Iteration 49 finished PR B: all ten modals, the measurement through the chain, the CI wiring. Its
report §9.1 puts the tree at ≈ 79 % of the handbook's bootstrap sequence and names what is left:

| Handbook step | Weight | State entering iteration 50 |
|---|---|---|
| Шаг 0–4 | 60 | done |
| **Шаг 5 — hardening + chaos matrix** | 20 | **not started; needs a Linux stand the sandbox is not** |
| Шаг 6 — docs, release, two-platform smoke | 15 | done except the smokes (also a stand) |

So the handbook's own remaining *code* items are small, and the report names them explicitly. Iteration
49's §11.3 adds a fifth: **§9's mandatory chain logging does not exist anywhere in `crates/`** — the
report says so in its own words, and records that its whole live investigation had to be done by
reading sing-box's stderr *because* those events were missing. That is the handbook's §9, which is
mandatory (`§16.1`), so it is this iteration's first item.

On top of that the maintainer sent four observations (F1–F4) and one diagnosis request (F2). Two of
the four are defects in the chain feature itself (F1 is a real bug reachable without chain at all),
and F4 is a specification for the footer that supersedes part of §7.3 — which is why §7.3 is in the
constitution list above.

**Explicitly out of scope this iteration** (and why): Шаг 5 and the two-platform smoke (no stand —
they are the whole remaining release gate and cannot be closed from this machine); the plan-identity
migration of `ADR-0138` (a product call, not a defect); the Xray-required AUX measurement path
(§15.2's PR C).

---

## 2. The six items, item by item

### 2.1 F1 — the `[C]` mark only appears after a group switch

**Symptom (maintainer):** in the group you are looking at, results measured through a chain carry no
`[C]`; switch to another group and back and they do.

**Root cause — found, confirmed by reading the code:** there are **two** hand-written appliers of
`ServerPatch` onto a cached `ServerSummary`:

* `crates/neko-control/src/catalog.rs::apply_patch` — the daemon's active catalogue. Iteration 49
  §11.2 fixed this one to carry `measured_via_chain`.
* `crates/neko-tui/src/app.rs`, the `Event::ServerPatched` arm (around line 4593) — the **interface's
  own copy**. It applies `test_status`, `latency_ms`, `speed_down_mbps`, `speed_up_mbps`,
  `geo_country_code`, `geo_city`, `traffic_up_total`, `traffic_down_total`, `update_rev` — and **not
  `measured_via_chain`**.

The TUI renders from its own copy. So a live patch drops the mark, and the only thing that brings it
back is a full catalogue re-install, which is exactly what `Event::CatalogInvalidated` (group switch)
does. Iteration 49 fixed one of the two copies and the report's own diagnosis ("a cache that drops a
field is a second, disagreeing answer to the same question") applies verbatim to the copy it did not
touch.

**Fix — at the root, not a third copy:** move the mapping onto the type it is about.

* `neko-domain/src/server.rs`: add `impl ServerSummary { pub fn apply_patch(&mut self, update_rev:
  u64, patch: &ServerPatch) -> bool }`. It carries the `update_rev` staleness guard (returning `false`
  for a stale patch) and the tri-state contract for `measured_via_chain` (`None` leaves the mark
  alone). One place states the mapping.
* `neko-control/src/catalog.rs`: delete the free `apply_patch` fn; the `Cmd::Patch` arm calls the
  method. Keep the existing unit test, repointed.
* `neko-tui/src/app.rs`: the `Event::ServerPatched` arm becomes `let changed = row.apply_patch(...)`.
  The `changed` flag still drives `UiInvalidation` and `projection_dirty`, so the behaviour the arm
  already had is preserved.

**Note on `neko-domain` and `ServerPatch`:** both live in `neko-domain` (`event.rs` and `server.rs`),
so no dependency moves. `ServerPatch`'s geo fields are `Option<Option<String>>` and `ServerSummary`'s
are `Option<Arc<str>>`; the method does the `Arc::from` conversion that both call sites did.

**Test:** a `neko-domain` unit test over the tri-state (marked patch marks; unmarked status write does
not clear; explicit `false` clears; a stale `update_rev` is refused and returns `false`).

### 2.2 §9 — the mandatory chain diagnostics

**What the handbook requires (§9):** six events, under `tracing` target `chain`, written to the
existing rotating diagnostics stream — no new file, no new stream (`ADR-0016`):

| Event | Fires when | Fields the handbook names |
|---|---|---|
| `chain.intent_changed` | the intent is switched on or off | `enabled`, `generation` |
| `chain.applied` | an apply produced a live `chain-in` | `generation`, `epoch`, `primary` |
| `chain.refused` | an operation was refused | `code`, `server`, `role` |
| `chain.port_retry` | a `chain-in` port was taken and another was tried | `port` |
| `chain.sidecar_restarted` | the `WGx` sidecar was rebuilt for a new `epoch` | `epoch` |
| `chain.measure_cancelled` | a chained measurement was cancelled by a generation bump | `server` |

**Where the names live, and why there:** `neko-domain` has **no `tracing` dependency** and must not
gain one (it is the pure crate: types, policy, ports, errors — no I/O). `neko-runtime` and
`neko-control` both already depend on `tracing` but neither depends on the other. So the six **names**
become `pub const` strings in `neko-domain/src/chain.rs` (a pure list of string literals, no I/O), and
each crate emits with `tracing::info!(target: neko_domain::CHAIN_LOG_TARGET, event =
neko_domain::CHAIN_LOG_APPLIED, …)`. One source of truth for the spelling, no new dependency, no
boundary crossed.

**Emission sites (one per event):**

| Event | Site |
|---|---|
| `intent_changed` | `neko-control/src/app.rs::set_chain` |
| `applied` | `neko-runtime/src/coordinator.rs`, where `applied_chain` is computed (~1374) |
| `refused` | `neko-control/src/chain.rs` — `check_members` and `measurement_route` (the two refusal sites that already share `refusal_text`) |
| `port_retry` | `neko-runtime/src/chain.rs::choose_chain_port`, when an admissible port was skipped because `is_free` said no |
| `sidecar_restarted` | `neko-control/src/warp.rs`, where a live sidecar is replaced under a new `epoch` |
| `measure_cancelled` | `neko-runtime/src/tester.rs`, on the cancellation path |

**Never the secret (`R11`, `CD-21`).** The session password is a `SecretString`, so its `Debug` prints
`<redacted>` and it cannot be interpolated by accident. The redaction keys `password`/`pass` are
**already** in `crates/neko-runtime/src/warp/redact.rs::SECRET_KEYS` (line 61) with a test
(`the_chain_session_password_is_blanked_under_both_of_its_names`, line 412) — that half is done and is
**not** re-done. What this iteration adds is a `verify-static.py` invariant: none of the six emission
sites may name the password.

**Verification:** `scripts/verify-static.py` gains a check that all six names appear in `crates/` (so
a rename cannot silently drop one) and that the emission lines carry no secret. Plus a unit test per
site where the site is a pure function.

### 2.3 F3 — the `m` freeze, and the chain map's endpoints

**F3a — the freeze.** Two blocking things happen for this modal:

1. **`neko_platform::net::lan_interface()` is called inside the render function** (`modal/mod.rs`, the
   `ModalState::Connections` arm, ~line 250). It runs `if_addrs::get_if_addrs()` (a full interface
   enumeration — on this machine that is `en0`, `lo0`, `utun*` for TUN, and a bridge per zapret
   container) plus a UDP socket connect. It is executed **on every frame the modal is drawn**, i.e.
   up to 60 times a second during any animation, for a value that changes when the machine's network
   changes and at no other time. This is the "obvious inefficiency" the maintainer asked to have
   looked for, and it is the clearest one in the path.
2. **Opening the modal blocks the UI thread on two synchronous calls** (`app.rs::Action::Connections`,
   ~2540): `client.zapret_exits()` (a container-runtime probe) and then `client.runtime_flows()`. If
   either is slow, the whole interface stalls for its duration. The 1-second refresh loop (~640) does
   the same thing for `runtime_flows`.

**Fix, minimal and in the project's grain:**

* Cache the LAN interface in `UiState` instead of recomputing it per frame. Compute it once when the
  modal is opened and on an explicit `r` refresh (the modal already documents `r refresh`), and let
  the render function read the cached value. This removes the per-frame syscall entirely without
  changing what is displayed, and it keeps the render function a pure function of `UiState` — which
  is the property every other render arm already has.
* Do **not** restructure the modal's data flow into async: `rt.block_on` in an action handler is the
  existing pattern for every modal in this file, and changing one modal to a different idiom is a
  refactor the maintainer did not ask for. The measured win is the per-frame enumeration; the probe
  cost is one blocking call per open, which is what the modal's own "refresh" semantics promise.

**F3b — the chain map shows names, and the maintainer wants addresses and ports.** `ChainMap::of` in
`crates/neko-tui/src/chain_view.rs` takes a `NameLookup` and prints the node's name on each route
line. It must print `host:port` instead. The data is in `ServerSummary` (`address: Arc<str>`,
`port: u16`), so this is a second lookup parameter of the same shape as the existing `NameLookup`
(and `ProtocolLookup`) — `EndpointLookup<'a> = &'a dyn Fn(ServerId) -> Option<(String, u16)>` — with
the same "a snapshot cannot carry it, so it arrives as a parameter" reasoning the module already
documents. `ChainMap` stays pure.

**Decision to record:** the map keeps the *destination* line as it is; only the node lines change.
The name is still what the table shows, so the map and the table stop agreeing on the spelling of a
node — and that is the point of the request: two servers in a chain are distinguished by their
address, not by two names a subscription may have made identical.

### 2.4 F4 — the footer and the chain button

**F4a — the footer's chain line.** The maintainer specifies three states by name, replacing §7.3's
three sentences (a recorded deviation):

| State | Condition | Text |
|---|---|---|
| **pending** | intent on, no live `chain-in` (no Primary connected) | `[CHAIN PENDING]` |
| **ready** | chain applied, **no** AUX member | `[CHAIN READY]` |
| **active** | chain applied, **≥ 1** AUX member | `[CHAIN ACTIVE (n)]`, `n` = number of members |

`ChainFooter` is reshaped to `Off | Pending | Ready | Active { chains: usize }`. The Primary's **name**
leaves the footer: §11.6 of iteration 49 had already moved "which plan state it is, and the Primary's
name" into the `m` map, and the label is now the whole footer content. `ADR-0037` still holds — the
label names the state in words, so the colour is never the only signal.

**F4b — the colour.** While chain is on:

* the footer's **key hints** turn red (`theme::RED`): the key glyph chip (`bg RED`, `fg BASE`) and its
  label (`fg RED`);
* the chain label is red and bold;
* the footer **background stops being the chain surface** — the maintainer asked for the bottom
  background to go away. The footer keeps `theme::MANTLE` in every state.

`theme::CHAIN_FOOTER_SURFACE` therefore becomes unused. It is **removed**, not left dangling, and the
two `render.rs` tests that assert it (`~1751`, `~1766`) are repointed to assert the red hints and the
label instead — the signal moves from the surface to the text, and the test asserts the signal that
exists.

**F4c — the header button.** `ControlKind::Chain(bool)` becomes `ControlKind::Chain(ChainControl)`
with three states, mirroring `ZapretControl`'s shape for the same reason (`§7.2`'s own argument, and
the zapret precedent the maintainer names):

| State | Condition | Colour |
|---|---|---|
| `Off` | no intent | `(HEADER_MUTED, HEADER_TEXT)` |
| `Armed` | intent on, no chain **running** | `(BLUE, BLUE)` |
| `Active` | intent on **and** applied with ≥ 1 member | `(PURPLE, PURPLE)` |

`Active` is the maintainer's "at least one chain is running". `Armed` keeps the blue §7.2 already
specifies, so a plan waiting for a Primary is still lit (the reason `Chain(bool)` existed) and the new
purple says the stronger thing. `runtime_buttons` takes the `ChainControl` instead of a `bool`; its
`active` flag becomes `!matches!(control, ChainControl::Off)`.

### 2.5 F2 — Reality verification failures in chain mode, and the protocol-encapsulation survey

**Reported:** with a `WGx` (Xray) Primary and a VLESS AUX, some nodes fail with *Reality verification
failed*; other VLESS nodes work.

**This is a diagnosis item, not a fix-by-assumption.** The deliverable is a recorded finding: which
of the three candidate causes it is, with the evidence, and — if it is ours — the fix. The three
candidates, in the order they should be eliminated:

1. **Not ours.** Reality's server-side check compares the client's ClientHello against the target
   site it borrows (`dest`/`serverNames`). A two-hop path changes the client IP and the TCP
   fingerprint the server sees. Some nodes' Reality configs pin things that survive the extra hop and
   some do not — which is exactly the "some work, some do not" shape of the report. The handbook's
   `§15.2`/`R2` already record that QUIC and Xray-required nodes are the deliberate deferrals; a
   Reality-through-chain caveat belongs in the same family and must be **documented**, not worked
   around.
2. **Ours — the hop's TLS/transport.** Whether the chain hop (a plain SOCKS dial on `chain-in`)
   preserves the byte stream the AUX's Reality handshake needs. `chain_hop_socks` is a SOCKS5 dial
   with no TLS of its own, so it should be transparent; the check is whether `strip_domain_resolver`
   or `set_detour` changed anything else on the outbound (`CD-08`).
3. **Ours — the primary's side.** A `WGx` primary is Xray; the AUX is sing-box. The AUX dials the
   primary's `chain-in` SOCKS listener, and the primary's `chain-in` rule routes to `outbound: proxy`,
   which for a `WGx` primary is the WireGuard outbound inside the sidecar. A UDP-carrying Reality flow
   (`xtls-rprx-vision` is TCP, but `vision-udp443` exists) meets a WireGuard tunnel; whether the
   `finalmask` decoy interferes is a real question and `S3`'s live half was never run.

**Also surveyed here:** which protocols still need "encapsulation" work with the sing-box and Xray
sources available at `/Users/user/Dev/sing-box` and `/Users/user/Dev/Xray-core`. The answer is
recorded as a list with the reason for each, not as code.

---

## 3. File map

### Modified (expected)

| File | Why |
|---|---|
| `crates/neko-domain/src/server.rs` | `ServerSummary::apply_patch` — the one applier (F1). |
| `crates/neko-control/src/catalog.rs` | drop the free `apply_patch`, call the method (F1). |
| `crates/neko-tui/src/app.rs` | `Event::ServerPatched` uses the method (F1); the LAN cache and the modal open/refresh (F3a); `set_chain` logging is in `neko-control`, not here. |
| `crates/neko-domain/src/chain.rs` | the six log-name constants (§9). |
| `crates/neko-control/src/chain.rs` | `chain.refused` at both refusal sites (§9). |
| `crates/neko-control/src/app.rs` | `chain.intent_changed` in `set_chain` (§9). |
| `crates/neko-runtime/src/coordinator.rs` | `chain.applied` (§9). |
| `crates/neko-runtime/src/chain.rs` | `chain.port_retry` (§9). |
| `crates/neko-control/src/warp.rs` | `chain.sidecar_restarted` (§9). |
| `crates/neko-runtime/src/tester.rs` | `chain.measure_cancelled` (§9). |
| `crates/neko-tui/src/chain_view.rs` | `ChainFooter` reshape, `ChainControl`, `EndpointLookup` (F4a, F4c, F3b). |
| `crates/neko-tui/src/render.rs` | red hints, no chain surface, `ChainControl` plumbing (F4b). |
| `crates/neko-tui/src/theme.rs` | remove `CHAIN_FOOTER_SURFACE` (F4b). |
| `crates/neko-tui/src/state.rs` | the cached LAN interface on `UiState` (F3a). |
| `crates/neko-tui/src/modal/mod.rs` | the map's endpoint lookup; the LAN value read from state (F3). |
| `scripts/verify-static.py` | the six log names exist; no secret at an emission site (§9). |
| `CHANGELOG.md` | `Unreleased — iteration 50`. |

### New (expected)

| File | Why |
|---|---|
| `docs/iteration_reports/nekotui-rs-iteration-50-report.md` | the iteration's report. |
| `docs/working/nekotui-rs-iteration-50-working.md` | this document. |
| `docs/adr/ADR-0139-*.md` | the decisions: the single patch applier, the footer's three labels replacing §7.3's sentences, the button's third state, the log-name constants, the LAN cache. |
| `docs/architecture/chain-reality-in-chain-findings.md` (name TBD) | F2's finding. |

---

## 4. Traps already known, so they are not rediscovered

* **`neko-domain` has no `tracing`** and must not gain one. The log *names* are consts there; the
  emissions are in the two crates that own the code paths.
* **`clippy -D warnings` is RED at `HEAD`.** Judge by **attribution**: map each finding's
  `file:line` against `git diff -U0`'s added ranges and assert the added set is empty. Never by "did
  it pass". Redirect as `> file 2>&1`.
* **Adding a field to `ServerSummary` breaks 12 struct literals** (7 `neko-tui`, 2 `neko-store`,
  2 `neko-control`, 1 `neko-domain`), all anchored on `update_rev`. This iteration adds **no field**
  — it adds a method — so that trap should not fire; if a literal does break, the anchor is `update_rev`.
* **`ServerPatch` is internally-tagged nowhere**, but `ServerSummary` round-trips through the wire:
  a `#[serde(default)]` on `measured_via_chain` already exists, so an old snapshot stays readable.
* **`verify-static.py` is 191/0 + 1 warn in-tree** (the warn is the hygiene notice and cannot fail a
  gate) and 192/0 + 0 warn on an unpacked archive. Adding a check moves 191 → 192.
* **The `m` window's render arm is `ModalState::Connections`** in `modal/mod.rs` (~243), not in
  `server_details.rs`. `server_details.rs` is a different screen.
* **`ChainMap::of` has two call sites**: `modal/mod.rs` ~309 and its own tests. A signature change
  must update both.
* **`runtime_buttons` has 7 call sites in tests** plus one in `header_line`; its `chain_intent: bool`
  parameter changes type, so every call site changes. The label array assertion
  (`runtime_controls_share_one_bracketed_label_shape`) does not change.
* **The TUI has no Cyrillic anywhere.** Every new string is English, and the handbook's Russian texts
  are the *content*, not the spelling (the rule `chain_view.rs` already documents).

---

## 5. Checks to run

```sh
export PATH="/opt/homebrew/bin:$PATH"
cd /Users/user/Dev/nekoray_tui4_rust

# This iteration's own pieces.
cargo test -p neko-domain --lib
cargo test -p neko-control --lib chain
cargo test -p neko-control --test chain_slice
cargo test -p neko-tui --lib
cargo test -p neko-runtime --lib

# The release gate for this iteration.
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo check --workspace --all-targets --all-features --locked
cargo test --workspace --locked --no-fail-fast
python3 scripts/verify-static.py

# Attribution, not totals (clippy is red at HEAD).
cargo clippy --workspace --all-targets --all-features --locked > /tmp/clippy50.txt 2>&1
```

Baselines entering this iteration (iteration 49): `cargo test --workspace` **1285 passed / 6 failed /
6 ignored** (the 6 are environmental: `4 × neko-platform` + `2 × neko-runtime::warp::engine`, all
`ps failed: Operation not permitted`); `verify-static.py` **191/0 + 1 warn**; `neko-tui --lib` **216**;
`neko-control --test chain_slice` **16**; `neko-domain --lib` **88**.

---

## 6. Progress

Legend: ☐ not started · ◐ in progress · ☑ done · ⊘ blocked (reason recorded)

| # | Item | State | Evidence |
|---|---|---|---|
| 1 | **F1** — one `ServerPatch` applier in `neko-domain` | ☑ | `ServerSummary::apply_patch` + `server_patch_tests` (3); both call sites repointed; `neko-control`/`neko-tui` compile clean |
| 2 | **§9** — the six chain diagnostics + the static invariant | ☑ | six `CHAIN_LOG_*` consts in `neko-domain/src/chain.rs`; emissions in `coordinator.rs`, `chain.rs` (×2 sites), `app.rs::set_chain`, `warp.rs`, `tester.rs`; `verify-static.py` 191 → 194 |
| 3 | **F3a** — the `m` freeze (cached LAN interface + bounded probe) | ☑ | `UiState::lan_interface`; `read_exits_for_the_window` with `ROUTER_CHECK_BUDGET`; draw arm reads the cache |
| 4 | **F3b** — the chain map prints `host:port` | ☑ | `EndpointLookup` replaces `NameLookup`; `unknown` rather than a dropped hop; 3 tests |
| 5 | **F4a** — footer labels `CHAIN PENDING / READY / ACTIVE (n)` | ☑ | `ChainFooter::{Pending,Ready,Active{chains}}`; 5 tests incl. the four-distinct-labels one |
| 6 | **F4b** — red hints, no footer surface | ☑ | `theme::CHAIN_FOOTER_SURFACE` removed; `render_footer` paints hints+label `RED`; 3 rendered-buffer tests |
| 7 | **F4c** — the header button's third state (purple) | ☑ | `ChainControl`; `ControlKind::Chain(ChainControl)`; 2 tests incl. the purple-equals-zapret-active assertion |
| 8 | **F2** — the Reality-in-chain finding + the protocol survey | ☑ | `docs/architecture/chain-reality-in-chain-findings.md`; **not closed**, runbook recorded |
| 9 | `ADR-0139`, `CHANGELOG`, the report, the archive | ☑ | `ADR-0139-one-applier-and-the-footer-s-three-states.md`; the `Unreleased — iteration 50` section; the report; `dist/nekotui-rs-iteration-50.tar.gz` (1517 entries, unpacked → **195/0/0 warn**) |
| 10 | **Maintainer's follow-up pass** — blue inverted footer chips, no brackets, the `m` freeze really fixed, `You →` in the map, cross-group Primary resolution | ☑ | report §10; ADR-0139 decisions 3/5/6 revised; `neko-tui --lib` 220 → **225**; workspace **1298/6/6** |
| 11 | **Maintainer's second follow-up** — `(no exits)` silence, sectioned layout, scrolling `m` window | ☑ | report §10.7; ADR-0139 decision 8; `neko-tui --lib` **227**; workspace **1300/6/6** |

### Journal

* **Entry 1** — iteration opened. Reconnaissance done and recorded above: F1's root cause found by
  reading `neko-tui/src/app.rs` ~4593 against `neko-control/src/catalog.rs` ~147 (the TUI copy drops
  `measured_via_chain`); the `m` freeze's per-frame `lan_interface()` found at `modal/mod.rs` ~250;
  the redaction keys confirmed already present in `warp/redact.rs` (so §9's redaction half is not
  redone); `neko-domain` confirmed to have no `tracing` dependency, which fixes the log-name
  placement. Baselines read from the iteration-49 report §5.

* **Entry 2** — **F1 done.** `ServerSummary::apply_patch(&mut self, update_rev, &ServerPatch) -> bool`
  in `neko-domain/src/server.rs`, with the staleness guard and the tri-state contract moved into it.
  `neko-control/src/catalog.rs`'s free `apply_patch` deleted and its arm calls the method;
  `neko-tui/src/app.rs`'s `Event::ServerPatched` arm became
  `state.catalog.row_mut(id).is_some_and(|row| row.apply_patch(update_rev, &patch))`. Three new tests
  in `server_patch_tests`; the catalogue's own test repointed. Both crates compile warning-free.

* **Entry 3** — **F4 done (a, b, c).** `ChainFooter` reshaped to `Off | Pending | Ready | Active
  { chains }` with `is_on`/`is_running`; `ChainControl { Off, Armed, Active }` + `chain_control()`.
  `render_footer` computes one `chain_on` and one `hint_styles` pair, paints the hints and the label
  `RED`, and keeps `surface = theme::MANTLE` in every state; `CHAIN_FOOTER_SURFACE` removed from
  `theme.rs`. `ControlKind::Chain` now carries the enum; `runtime_buttons` takes it and its `active`
  flag is `!Off`. `neko-tui --lib` 216 → 220, all green.

* **Entry 4** — **F3 done (a, b).** The map takes an `EndpointLookup` and prints `host:port`, with
  `unknown` for a hop the catalogue does not hold; the `m` render arm reads `state.lan_interface`
  instead of enumerating interfaces per frame, and `read_exits_for_the_window` bounds the container
  probe with the hoisted `ROUTER_CHECK_BUDGET` (recording `RouterProbe::Silent` on a timeout) at both
  the open and the `r` refresh.

* **Entry 5** — **§9 done.** Six `CHAIN_LOG_*` consts + `CHAIN_LOG_EVENTS` + `CHAIN_LOG_TARGET` in
  `neko-domain/src/chain.rs`; emissions at `coordinator.rs` (applied, both outcomes),
  `neko-control/src/chain.rs` (refused, both sites, `role` distinguishing them),
  `neko-control/src/app.rs::set_chain` (intent_changed, after the no-op shortcut),
  `neko-runtime/src/chain.rs::choose_chain_port` (port_retry, per skipped busy port),
  `neko-control/src/warp.rs` (sidecar_restarted, repointed to the constants),
  `neko-runtime/src/tester.rs` (measure_cancelled, only for a **chained** cancellation).
  `verify-static.py` gains the two-half check: **194 passed, 0 failed, 1 warned**.

* **Entry 6** — **F2 recorded, not fixed.** `docs/architecture/chain-reality-in-chain-findings.md`.
  Established from the pinned sources: the message is sing-box's
  (`common/tls/reality_client.go:238`), so the AUX is the failing party and it is rejecting the
  server's certificate because the server did not recognise the handshake; the chain is a
  byte-transparent SOCKS hop whose only compiler-level change is the removal of a *configuration* key
  (`CD-08`), so it cannot corrupt the ClientHello; and Xray's `minClientVer` is parsed but never
  compared (`Xray-core` grep) so it is inert. Three hypotheses survive (H1 subscription mismatch —
  the most likely and the first to test; H2 `strip_domain_resolver` changing a hostname-named node's
  resolution — the only chain-introduced difference; H3 the `WGx` WireGuard path, `S3`'s live half
  never run). The protocol-encapsulation survey concludes Hysteria2/TUIC **are** encapsulated and get
  a warning by design, and that the only outstanding work is the two deferrals the handbook already
  names (the Xray-required AUX path, PR C; Mu, blocked on `usque`).

* **Entry 7** — gates. `cargo fmt --all` applied and `--check` clean;
  `cargo check --workspace --all-targets --all-features --locked` warning-free;
  `cargo test --workspace --locked --no-fail-fast` **1293 passed / 6 failed / 6 ignored** (the 6 are
  the known environmental set — `4 × neko-platform` + `2 × neko-runtime::warp::engine`, all
  `ps failed: Operation not permitted`); iteration 49 measured 1285, so this adds **8**.
  `verify-static.py` **194/0 + 1 warn**.

* **Entry 8** — **delivery.** `ADR-0139`, the `CHANGELOG` section and the report written; the archive
  built as `dist/nekotui-rs-iteration-50.tar.gz` (prefix `nekoray_tui4_rust/`, the report also at the
  root, excluding `target`/`dist`/`.git`/`.workbuddy-ai`/`tmp`/caches/`.DS_Store`), 1517 entries.
  Unpacked and re-verified: **195 passed, 0 failed, 0 warned** — the in-tree hygiene warning is gone,
  which is the check that proves the exclusions worked. **The iteration is complete.**

### If context is lost — the state in one paragraph

All ten items are done. The only open question is **F2**, which is deliberately open and is documented
in `docs/architecture/chain-reality-in-chain-findings.md`; the next action there is **H1**: measure a
failing Reality node with the chain **off**. If it fails there too, the chain is innocent. Nothing else
in this iteration is outstanding, and no item was left partially applied.

* **Entry 9** — **the maintainer's follow-up pass, and one of our claims was wrong.** Four items:
  1. **The `m` freeze was NOT fixed by entry 4** — it stayed, every time. The cause entry 4 missed is
     `client.runtime_flows()` awaited on the render thread **on the window's one-second tick** (and on
     open, and on `r`); it queries up to three clash controllers at 1.2 s each, so the freeze's length
     is set by *timeouts*, not by the number of flows. Fixed by the same rule entry 4 half-applied:
     **the window now awaits nothing.** New `PendingFlows` slot on `PendingWork`; the answer lands in
     `UiState::live_flows`; the exit probe reuses the existing `request_router_check` slot;
     `read_exits_for_the_window` deleted. `ModalState::Connections` keeps only `error` — the flows had
     to leave the modal because a read issued off-thread must land somewhere that outlives a window
     the user can close mid-read. `live_flows: Option<…>` renders `reading…` vs `(none)`, the same
     "not looked" / "none" distinction `zapret_exits` makes.
  2. **Footer colour: red → BLUE, and inverted.** The hints and the label are solid `BLUE` blocks with
     `BASE` text (an active zapret key's shape), and the **brackets are gone** — the chip is the badge.
     The test asserts the `BLUE` *background*, because the ordinary hints already print blue glyphs.
  3. **`ChainMap` routes read `You → host:port → host:port → destination`.**
  4. **`unknown` for a WARP-group Primary, fixed.** `UiCatalog` holds one group's rows and a WARP node
     lives in its own group, so the Primary had no row to resolve. `UiState::seen_endpoints` is the
     session's memory of every row loaded, filled through the new `UiState::install_catalog` (which
     every catalogue install now goes through, so it cannot be forgotten) and consulted after the live
     catalogue. Never-loaded servers still read `unknown` — strictly an improvement, never fabricated.
  Gates after: `fmt` clean, `check --all-features` warning-free, workspace **1298/6/6**, `neko-tui
  --lib` **225**, `verify-static.py` **194/0 + 1 warn**, clippy **0 on added lines**.

* **Entry 10** — **the maintainer's second follow-up, from a screenshot of `m_modal.png`.** Three items,
  all presentation, all in the same window:
  1. **`(no exits)` is gone.** It printed whenever the router answered and no exits were started — on a
     machine that does not use zapret at all, that is a claim about a subsystem nobody asked about. The
     three states (not read / read-and-empty / read-with-rows) survive; only the middle one is silent.
     `(exits not read — open this window again)` stays.
  2. **Sections instead of a wall.** New `modal::indent` (two spaces) and `modal::section` (blank line +
     indent). The redundant `Chain map:` heading went — the map's own `Chain: active` line is one. A
     flow's `rule` is shown only when it is **not** `final`, because the default outbound is the value the
     reader assumes and printing it wrapped every row.
  3. **The body scrolls** (`↑↓`/`kj`/`PgUp`/`PgDn`/`Home`/`End`) with the hint **pinned** —
     `GroupManager`'s shape. The offset is clamped **in the render and written back**, so `modal::render`
     now takes `&mut UiState` (the `rows_formatted_this_frame` shape); `End` stores `u16::MAX` and lets
     the clamp land it on the last page, so the key handler needs no geometry. **Cyclic scrolling was
     rejected** — clamping is what every other pager here does.
  Gates after: `fmt` clean, `check --all-features` warning-free, workspace **1300/6/6**, `neko-tui --lib`
  **227**, `verify-static.py` **194/0 + 1 warn**, clippy **0 on added lines**.

