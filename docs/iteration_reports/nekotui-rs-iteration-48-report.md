# nekotui-rs — iteration 48 report (PR B, second half: the measurement through chain, and the flows it interrupts)

**Status: SUCCESS** for the iteration's declared scope. PR B remains open on **M-9**, **M-8**, the QUIC
conditional line in M-2, and the §13 CI wiring — each deferred with a reason in §7, and one of them
(M-9) because building it honestly requires a plan-model change rather than a modal.

Base: `HEAD` = `6a473f9` (iteration 47 committed). Branch `feat/chain-mode-20261010`.
Environment: macOS arm64, Rust 1.99.0, pinned engines present at `dist/darwin-arm64/bin/`.

---

## 1. The audit the task asked for

Read against the handbook's strict order, after this iteration:

| Step | Handbook's exit | State after iteration 48 |
|---|---|---|
| Шаг 0 — gates `G0` | `S-CFG`, `S1`, `S3`, `S5` recorded | **passed**, unchanged. No pin moved (`R13`), so they were not re-run. |
| Шаг 1 — `P0.4`, `P0.3` | the golden and the restart test | **passed**, unchanged; the golden now also covers the **test** config. |
| Шаг 2 — `P0.1`, `P0.2` | both fixed | **passed**, unchanged. |
| Шаг 3 — PR A | domain, runtime, control; `chain_golden`, `chain_slice`, migration `0019` | **migration `0019` now exists** (§2.1), which was PR A's other unwritten exit item. |
| Шаг 4 — PR B | API and TUI | **the measurement half and five of the seven remaining modals are done** (§2.2, §2.3). M-9 and M-8 deferred (§7). |
| Шаг 5 — hardening | `§14.3` matrix | **not started** — no stand. |
| Шаг 6 — docs | ADR, `CHANGELOG` | **done for this iteration**: `ADR-0137`, the `CHANGELOG` section, this report, the working doc. |

---

## 2. What was done

### 2.1 The measurement through chain (`CD-14`, `S-I`, `ADR-0133`)

The measurement of a node while a chain is applied ran **direct** — `compile_test_config` built one
proxy outbound with no hop — so the number a user read described a path the user had not chosen. That is
worse than a missing feature: it is a wrong answer that looks right.

* **Migration `0019_chain_measured.sql`** adds `servers.measured_via_chain INTEGER NOT NULL DEFAULT 0` —
  one additive column, side-by-side, so a database that predates it reads every row as `0`, which is the
  correct answer for one that never ran chain mode. `CURRENT_SCHEMA_VERSION` is 19.
* **`ServerSummary.measured_via_chain`** and **`ServerPatch.measured_via_chain: Option<bool>`** carry it,
  with `SUMMARY_COLUMNS`, `row_summary`, `get_server` and the twelve literal sites updated.
* **The write is tri-state.** `patch_latency`/`patch_speed` take `Option<bool>` and the SQL uses
  `CASE WHEN ?n IS NULL THEN measured_via_chain ELSE ?n END`. `None` means "not a measurement, leave the
  column alone" — the `Running` status, a cancelled probe restoring the previous verdict, and the
  compatibility pre-check that never ran a probe all pass it. A `bool` would make those **erase** the
  mark a real measurement left.
* **The tester carries the chain context.** `ServerTester::test`/`run`/`run_sing_box`/`start_test_proxy`
  take `Option<&ChainRoute>`; `compile_test_config(spec, port, chain)` attaches the hop with **the same
  three calls an AUX makes** (`strip_domain_resolver`, `set_detour`, `chain_hop_socks`), so `S1`'s live
  half validates one shape rather than two. `ServerTestResult.measured_via_chain` is set in `test`
  **before** the run, so a probe that ran through the chain and failed is still marked as a chained probe.
* **The result cell carries a `· chain` suffix** (`§7.4`'s last line). A suffix rather than a colour: a
  reader comparing two rows for one node needs to see *why* they differ. Applied to a non-empty result
  only — `" · chain"` on a blank cell would claim a measurement that never happened.

### 2.2 Where the hop goes, and where it cannot (`ADR-0137` decision 2)

* A **direct-dial** test (sing-box, the common case) gets the hop in its own config.
* A **sidecar-backed** test gets none, because the hop is in the sidecar: `WGx`'s sidecar already carries
  it (`CD-04`), and a hop in the test config would send a loopback dial through the Primary, which cannot
  reach this machine's loopback.
* An **Xray-required** node's test runs an Xray sidecar that carries no hop, so the measurement would
  leave directly while the chain is on. It is **refused** with `ChainUnsupportedProtocol` rather than run
  wrong (`R2`).

### 2.3 The decision, made pure and testable

`neko_control::chain::measurement_route` is a function over the snapshot and two specs:

* `Ok(None)` — no chain is applied, **or the node is the Primary**. The Primary's own dial is the chain's
  entry, not a hop through it (`CD-15`), so its measurement is ordinary and unmarked. This is why the
  check is about the **role**: a check that looked at the spec alone would refuse the one node whose
  number the user most needs.
* `Ok(Some(route))` — measured through the chain.
* `Err(ChainUnsupportedProtocol)` — refused, because the alternative is a direct measurement wearing the
  face of an ordinary result.

`S-I′` is refused at the **operation** (`start_latency_*`/`start_speed_*`) rather than per row: the
condition is a property of the plan, and reporting it as N node failures would be a lie about what
failed. `S-I″` needs **no new code** — the operation's `CancellationToken`, checked at every await point
in `run_sing_box`, already marks a generation-moved measurement `Cancelled` rather than `Error`.

### 2.4 The flow intercepts (`§7.5` M-4…M-10)

One view-model (`neko_tui::chain_view::ChainIntercept`), one `ModalState` variant, one render arm, one
confirm arm. The sentence is composed when the key is pressed, from the facts the press was made against
(`§5.4`), and the action is re-derived from the intercept's own data at confirm time rather than stored
as a prepared command.

| Modal | Trigger | Where it lives |
|---|---|---|
| **M-4** | moving the Primary while the chain is applied | the `SelectConnect` arm, naming both ends |
| **M-5** | an AUX connect with no applied chain | `show_error` on the daemon's `ChainRequiresPrimary` |
| **M-6** | zapret while the intent is on | the `Zapret` arm, before the arming request |
| **M-7** | a node that cannot be chained | `show_error` on the daemon's `ChainUnsupportedProtocol` |
| **M-10** | the first QUIC AUX of the session | the two AUX arms, once per session per node |

**The daemon decides and the interface presents (`R8`, `§7.6`).** M-5 and M-7 are **not** pre-checks —
they are errors the daemon raised, presented rather than paraphrased, so a remote client and the TUI get
the same answer to the same request. M-4, M-6 and M-10 *are* the interface's own warnings, because the
daemon has no refusal for them.

`neko_domain::is_quic_protocol` is the policy table's own predicate, made public so the interface does
not grow a second copy (`R12`). `UiState::chain_quic_warned` is a set of rows, because "first per
session" means per node — one flag would silence every warning after the first.

### 2.5 `ChainUnsupportedProtocol`, and the pre-flight that adopted it

The handbook names it in §8.1 (`ConnectAux`) while §8.2 lists only `ChainRequiresPrimary` as new. It is
added, and `check_members` — the **enable pre-flight** — adopts it too, because `refusal_text`'s own doc
says the two refusal sites must say the same thing about the same block. `UnsupportedProtocol` keeps its
own meaning: a node the product cannot run at all. M-7's advice ("use another node, or a WireGuard node
for WARP") would be wrong for a node the user may legitimately use as the Primary, so the two are not
collapsed. The API maps the new code to `422`, beside `UnsupportedProtocol`.

### 2.6 The AUX-connect gate and the zapret stop

* **`toggle_aux` consults `chain_support` on the add path** (`§8.1` `ConnectAux`): a node that cannot
  chain is refused at the `+` key with the sentence the enable pre-flight uses, before a process is
  touched.
* **Enabling chain stops an engaged zapret tier** (`§5.2` step 5, `§15.1`, `R7`). The read is
  best-effort — a machine with no container router must still be able to turn chain on — while the stop
  is strict. `ZapretEngineStatus::is_engaged` is the predicate, and it counts `Stopping` as engaged for
  the reason it counts `Starting`.

### 2.7 The tests

* `chain_golden.rs` — three new: the test config without a route is the ordinary one (byte-for-byte), with
  a route dials the hop and drops its resolver, and a route does not move the listener or the route. The
  "whole change" assertion restores the resolver **from the ordinary config** rather than re-typing it,
  so it cannot drift.
* `neko-control/src/chain.rs` — five new over `measurement_route`, including the Primary's exemption from
  a refusal that its own spec would earn.
* `chain_slice.rs` — two new: `S-I′` on both measurement paths, and its **negative** (with no intent the
  same call is admitted), because a guard that refused every measurement would pass the first test and
  break the product.
* `neko-store` — the tri-state write, and migration `0019` against a **populated** v18 database (an empty
  one would pass a test that a forgotten `DEFAULT` also passes).
* `neko-tui` — the intercept sentences, the intercepts themselves, the rendered modal in both of its
  shapes, and the `· chain` suffix.
* `neko-domain` — the QUIC predicate against the table's own escalation, and the engagement predicate.

---

## 3. Changed and new files

### Modified

| File | Change and why |
|---|---|
| `crates/neko-store/migrations.rs` | `MIGRATION_19`, `CURRENT_SCHEMA_VERSION = 19`, the `if current < 19` step, and the side-by-side test. |
| `crates/neko-store/src/actor.rs` | `SUMMARY_COLUMNS` + `row_summary` + `get_server` indices; `patch_latency`/`patch_speed` take `Option<bool>`; `DbMsg` and the actor methods; two tests. |
| `crates/neko-store/src/catalog.rs` | the new field in the fixture. |
| `crates/neko-domain/src/server.rs` | `ServerSummary.measured_via_chain` with `serde(default)`. |
| `crates/neko-domain/src/event.rs` | `ServerPatch.measured_via_chain: Option<bool>`. |
| `crates/neko-domain/src/error.rs` | `ChainUnsupportedProtocol`. |
| `crates/neko-domain/src/chain.rs` | `is_quic` → public `is_quic_protocol`; a test pinning it against the table. |
| `crates/neko-domain/src/zapret.rs` | `ZapretEngineStatus::is_engaged` + a test. |
| `crates/neko-runtime/src/singbox/compiler.rs` | `compile_test_config` takes the route and gains the chain arm; made `pub`. |
| `crates/neko-runtime/src/singbox/mod.rs` | re-export `compile_test_config`. |
| `crates/neko-runtime/src/tester.rs` | the route threaded through four signatures; `ServerTestResult.measured_via_chain`; the sidecar/Xray rules. |
| `crates/neko-runtime/src/coordinator.rs` | `test_server` takes the route. |
| `crates/neko-runtime/tests/chain_golden.rs` | three tests over the test config. |
| `crates/neko-control/src/app.rs` | `measurement_chain`, `applied_primary_spec`, `chain_measurement_guard`, the flag on both result writes, the AUX-connect gate, the zapret stop. |
| `crates/neko-control/src/chain.rs` | `measurement_route` (pure) + five tests; `check_members` returns the new code. |
| `crates/neko-control/src/catalog.rs` | the new field in the fixture. |
| `crates/neko-control/tests/chain_slice.rs` | `S-I′` and its negative. |
| `crates/neko-api/src/server.rs` | `ChainUnsupportedProtocol` → `422`. |
| `crates/neko-tui/src/chain_view.rs` | `ChainIntercept` + its tests. |
| `crates/neko-tui/src/state.rs` | `ModalState::ChainIntercept`, `UiState::chain_quic_warned`. |
| `crates/neko-tui/src/app.rs` | the two intercept helpers, the four hooks, the confirm arm, the two refusal mappings, and six tests. |
| `crates/neko-tui/src/modal/mod.rs` | the intercept render arm and three rendered tests. |
| `crates/neko-tui/src/table.rs` | `chain_marker` and two tests. |
| `crates/neko-tui/src/server_details.rs` | the new field in two fixtures. |
| `CHANGELOG.md` | the `Unreleased — iteration 48` section. |

### New

| File | Why |
|---|---|
| `crates/neko-store/migrations/0019_chain_measured.sql` | the additive column. |
| `docs/adr/ADR-0137-the-measurement-through-chain-and-the-intercepts.md` | the decisions this iteration makes. |
| `docs/working/nekotui-rs-iteration-48-working.md` | the plan and the journal. |
| `docs/iteration_reports/nekotui-rs-iteration-48-report.md` | this report. |

Total: **25 modified** (1892 insertions, 55 deletions) + **4 new** (≈950 lines including the migration,
the ADR and the working doc).

---

## 4. Architectural decisions

* **ADR-0137** — eight decisions: the measurement's chain context is the tester's and is a fact about the
  plan; where the hop goes depends on where the dial is; a node that cannot chain is refused rather than
  measured directly; `S-I′` is refused at the operation and `S-I″` needs no new code; the mark is
  tri-state at the write; the intercepts are one view-model with the daemon deciding and the interface
  presenting; `ChainUnsupportedProtocol` is one code for one fact; and enabling chain stops an engaged
  zapret tier. Rejected: deriving the flag from the snapshot at read time, a `bool` on the patch, a
  per-row refusal, pre-checking M-5/M-7 in the TUI, teaching the Xray test sidecar the hop now, and
  building M-9 as a modal whose confirmation removes the Primary.
* No new dependency, no new Cargo feature (`CD-20`), no new wire response type, no new process, no new
  table beyond the one column. `R10` holds.

---

## 5. Checks

Every command below ran in this environment (macOS arm64, Rust 1.99.0,
`export PATH=/opt/homebrew/bin:$PATH`). Nothing is marked passed that did not run.

| Command | Result | Note |
|---|---|---|
| `cargo fmt --all -- --check` | **passed** | run after the last edit. |
| `cargo check --workspace --all-targets --locked` | **passed**, warning-free | |
| `cargo check --workspace --all-targets --all-features --locked` | **passed**, warning-free | |
| `cargo test --workspace --locked --no-fail-fast` | **1262 passed, 6 failed, 6 ignored** | the 6 are the known environmental set: `4 × neko-platform` (2 `identity`, 2 `owner_lock`) + `2 × neko-runtime::warp::engine`, all `ps failed: Operation not permitted` — the sandbox refuses `/bin/ps`. Iteration 47 measured 1233, so this iteration adds 29 tests. |
| `python3 scripts/verify-static.py` | **191 passed, 0 failed, 1 warned** | the warning is the in-tree `dist`/`target`/`.git` hygiene notice, which cannot fail a gate. |
| clippy, by **attribution** | **0 findings on the lines this iteration added** | measured by mapping each finding's `file:line` against `git diff -U0`'s added ranges. Nine were found and fixed on the first pass; the tree total moved 308 → 299. Repo-wide clippy is not made green here. |
| `cargo test -p neko-control --test chain_slice --locked` | **passed**, 12 tests | 2 new. |
| `cargo test -p neko-runtime --test chain_golden --locked` | **passed**, 9 tests | 3 new. |
| `cargo test -p neko-store --locked` | **passed**, 40 tests | 2 new. |
| `just chain-spikes` | **not run this iteration** | the gates are re-run on a pin bump (`R13`); no pin changed. The `#[ignore]`d suite still compiles under both feature configurations, which the two `cargo check` lines prove. |
| the manual `S-A…S-K` scenario on Linux | **not run** | no Linux stand here. §7. |
| the CI wiring of §13 | **not written** | §7. |
| `tar -cf` (excludes `target`, `dist`, `.git`, `tmp`, `.workbuddy-ai`, `.mimocode`, `.freebuff`, `node_modules`, `__pycache__`, `*.pyc`, `.DS_Store`, `nekotui-export-*.json`) → `gzip -9` | **passed** — `dist/nekotui-rs-iteration-48.tar.gz` | the hygiene grep over the listing finds none of the banned names. |
| `python3 scripts/verify-static.py` on the **unpacked** archive | **192 passed, 0 failed, 0 warned** | one check better than the tree: the `dist`/`target`/`.git` hygiene notice cannot fire on a clean drop. |

---

## 6. Exact commands to build, run and verify

```sh
export PATH="/opt/homebrew/bin:$PATH"
cd /Users/user/Dev/nekoray_tui4_rust

# This iteration's own pieces.
cargo test -p neko-store --locked
cargo test -p neko-runtime --test chain_golden
cargo test -p neko-control --lib chain
cargo test -p neko-control --test chain_slice
cargo test -p neko-tui --lib chain_view
cargo test -p neko-tui --lib chain_intercept
cargo test -p neko-tui --lib chain_intercept_render
cargo test -p neko-tui --lib table

# The release gate for this iteration.
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo check --workspace --all-targets --all-features --locked
cargo test --workspace --locked --no-fail-fast
python3 scripts/verify-static.py

# The pinned-engine gates (needs dist/<platform>/bin or NEKOTUI_SING_BOX / NEKOTUI_XRAY):
just chain-spikes
just chain-check
```

**Manual verification of the surface.** `just dev`, then: `Shift+C` on an idle machine → M-1, `Enter` →
the footer turns to `CHAIN_FOOTER_SURFACE`. With a Primary connected and the chain applied: press `+` on
a Hysteria2 row → **M-10**, `Enter` → the AUX connects and its row reads `… · chain` after a
measurement. Press `z` → **M-6**, `Enter` → zapret comes up directly. Press `+` on an Xray-only row →
**M-7** with the block's sentence. Press `+` with the intent on and nothing applied → **M-5**. Press
`Enter` on another row → **M-4**, naming both primaries.

---

## 7. Known limitations

* **M-9 is not built, and the reason is a finding.** `toggle_aux` treats a server **already in the plan**
  as a *removal* (`adding = !conns.iter().any(|c| c.server_id == server_id)`), so `+` on the Primary row
  takes the Primary down rather than adding an AUX beside it. M-9's text offers "connect anyway"
  (`Q-10`), and a modal whose confirmation did the opposite would be the interface showing one action
  while performing another. Making M-9 real means letting the plan hold one server in **both** roles —
  `adding` must mean "no *non-primary* entry with this id", the removal must target that entry, and
  `normalize`, the AUX port allocator and the sidecar key must each accept the duplicate. Recorded in
  `ADR-0137` for the iteration that takes it up.
* **The same finding is a defect in the ordinary AUX key.** `+` on the Primary row silently removes the
  Primary (and, when it was the only connection, stops the runtime). It is **reachable today**, with no
  chain involved, and it is reported rather than fixed: the fix is the plan-model change above, and
  papering over it in the key handler would hide the reason.
* **M-8 is not built.** No key or route disconnects only the Primary: `AppService::disconnect_primary`
  exists but is exposed on neither the API nor the TUI, and `Enter` on the current Primary is an explicit
  no-op. M-8 needs a new user-facing action first, which is an interface decision rather than a modal.
* **The QUIC conditional line in M-2 is not built** (`§7.5`'s last paragraph). M-4's own conditional line
  moves with M-2's — the pair is one feature — and M-2's is a one-line follow-up.
* **An Xray-required node cannot be measured while a chain is applied.** A new refusal, visible rather
  than silent (the row goes to `error`, the reason is logged). Teaching the Xray **test** sidecar the hop
  the way `xray_wg` teaches the `WGx` sidecar is a change to a config generator shared with the `WGx`
  path, and it is deferred.
* **The zapret stop is not asserted end to end.** It needs an engaged tier, which needs the container
  router. What *is* asserted is the half that could regress silently: `set_chain(true)` still succeeds
  when the zapret subsystem cannot be asked (the read is best-effort), and `is_engaged` is pinned at the
  unit level.
* **`S-I` is not asserted end to end.** A chained measurement needs a running Primary, which needs an
  engine; `chain_slice.rs`'s header names the gap. It is covered one level below —
  `chain_golden.rs` proves the config, and `measurement_route`'s own tests prove which nodes are routed
  and which are refused.
* **The manual `S-A…S-K` scenario on Linux and the chaos matrix are not run.** No stand; recorded
  `not-run`, never as passed.
* **`just chain-spikes` was not re-run.** No pin changed, and `R13` ties the gates to pin bumps.
* **The §13 CI wiring is not written.** `extended.yml` has no `chain-live` job and `native.yml` has no
  chain step, and `docs/release.md` does not yet carry the "a release does not run unless `chain-live`
  was green" rule.

---

## 8. What the next iteration should do

1. **The plan-model change that unblocks M-9, and the `+`-on-the-Primary defect with it.** `toggle_aux`'s
   `adding` must mean "no non-primary entry with this id", the removal must target that entry, and
   `normalize` / the AUX port allocator / the sidecar key must accept one server in both roles. Then M-9
   is a modal over a real action rather than a lie.
2. **M-8, which needs a user-facing action first** — a "disconnect the primary" key or route — and then
   the modal. The handbook's §8.3 also routes server *deletion* of the Primary through it.
3. **The QUIC conditional line in M-2** (and its counterpart in M-4, which landed without it), now that
   `is_quic_protocol` is public.
4. **The §13 CI wiring**: `extended.yml`'s `chain-live` job (`just upstreams` with a cache, then
   `just chain-check`), the two `native.yml` steps, and the `docs/release.md` rule.
5. **The manual Linux scenario** `S-A…S-K` and the chaos matrix. §3.5's exit criterion is not met until
   it is run on a stand.
6. **Re-run `just chain-spikes` on any pin bump** (`R13`). `S5` is a property of the pin.

---

## 9. Overall readiness after iteration 48

Two numbers, and they answer two different questions. **By the handbook** the question is "how much of
the plan the document lays out is done"; **by chain functionality** it is "how much of the mode a user
can actually use". They differ because the handbook's later steps are mostly *release* work — gates,
hardening and packaging — while the feature itself is nearly complete. Both are estimates, and the
arithmetic is shown so it can be argued with rather than trusted.

### 9.1 By the handbook's bootstrap sequence — ≈ 67 %

The weights are the handbook's own §3.8 distribution (4–5 weeks for two people), rounded to a table that
sums to 100. "Done" is read against each step's **declared exit criterion** in §3.1–§3.7, not against
"the code exists".

| Step | Content | Weight | Done | Why that fraction |
|---|---|---|---|---|
| Шаг 0 | gates `G0` (`S-CFG`, `S1`, `S3`, `S5`) | 5 | **0.7** | All four recorded and green, but `S1`/`S3` only in their **config** halves; `S4`, `S6`, `S8`, `S-R12`, `S10` are release-gates and have not run. |
| Шаг 1 | WGx preconditions (`P0.4` golden, `P0.3` restart test) | 5 | **1.0** | Landed in iterations 44/46. |
| Шаг 2 | independent `P0.1`, `P0.2` | 5 | **1.0** | Landed; `P0.1` (`with_primary` losing an AUX) and `P0.2` (the `2208` literal) both closed. |
| Шаг 3 | PR A: domain, runtime, control — no UI | 25 | **1.0** | `chain_golden`, `chain_slice`, migration `0019` and the tester's chain context all exist now. |
| Шаг 4 | PR B: API and TUI | 25 | **0.85** | The API is complete and eight of the ten modals are built; **M-8 and M-9 are not**, the M-2 QUIC line is not, and §3.5's third exit item — the manual `S-A…S-K` scenario **on Linux** — has not been run. |
| Шаг 5 | hardening: `S-TUN`, `S-R12`, `S-LAT`, the chaos matrix | 20 | **0.0** | Not started; no stand. |
| Шаг 6 | ADR-0124…0133, `CHANGELOG`, `upstream-pinning.md`, `release.md`, the two-platform smoke | 15 | **0.45** | All ten chain ADRs are written and the `CHANGELOG` is current; the §14.6 paragraph in `docs/upstream-pinning.md`, the `docs/release.md` update, the §13 CI wiring and both smoke runs are not. |
| | **total** | **100** | | **0.05·0.7 + 0.05 + 0.05 + 0.25 + 0.25·0.85 + 0 + 0.15·0.45 = 66.5 → ≈ 67 %** |

The shape is the point rather than the digit: **Шаги 1–3 are finished and Шаг 4 is nearly so; Шаг 5 is
untouched and Шаг 6 is about half**. The remaining third is dominated by work that needs a machine the
sandbox is not — a Linux stand for the scenario, a real network for the chaos tests, and Windows/macOS
for the smoke.

### 9.2 By chain functionality — ≈ 85 % of the MVP, ≈ 60 % of a shippable 0.2.0

Read against §15.1's MVP list, which is the handbook's own definition of the feature:

| §15.1 item | State |
|---|---|
| intent, `Shift+C`, footer, button, map in `m` | **done** (47) |
| modals M-1…M-10 | **8 of 10** — M-8 and M-9 missing, each for a reason recorded in `ADR-0137` |
| the `· chain` marker on results | **done** (48) |
| `chain-in` on a sing-box Primary; aux VLESS/VMess/Trojan/SS/SOCKS | **done** (45/46) |
| WGx through the Xray sidecar | **done**; `S3`'s config half is green, its live half is not run |
| Hy2 and TUIC with a warning | **done** (M-10) |
| zapret stopped on enable, refused with M-6 | **done** (48) |
| the `P0.1`–`P0.4` fixes in the same release | **done** |
| `POST /v1/runtime/chain`, migration `0019`, docs, ADRs, `CHANGELOG` | **done** |

So the **implemented surface is ≈ 85 %** of the MVP: what is missing there is two modals, one conditional
line, and the Xray-required aux and Mu paths — and the latter two are **deliberate deferrals** (`§15.2`,
`Q-01`, `Q-06`), not gaps.

The **shippable** figure is lower, ≈ 60 %, and §12.6 is why: a release requires `just chain-check` green
(it is), the chaos tests passed (not run), and the smoke on macOS arm64 **and** Windows x86_64 (not run).
None of those is code — they are the §3.7 stand the project treats as a requirement rather than an option
(`Q-T2`) — but a release does not happen without them.

### 9.3 What is left, in the order it should be taken

1. **The plan-model change that unblocks M-9, and the `+`-on-the-Primary defect with it** (§7). The only
   remaining item that is a *defect* rather than a missing feature, and it is reachable with chain mode
   entirely off.
2. **M-8**, which needs a user-facing "disconnect the primary" action first.
3. **The QUIC conditional line in M-2** (and its counterpart in M-4), now that `is_quic_protocol` is public.
4. **The §13 CI wiring** and the `docs/release.md` rule — small, mechanical, and unverifiable until a
   human dispatches the workflow.
5. **Шаг 5 (hardening) and the two-platform smoke** — the largest remaining block by weight, and the one
   that needs a stand rather than a keyboard.
6. **Re-run `just chain-spikes` on any pin bump** (`R13`).

Items 1–4 are code and can be done in the next one or two iterations; item 5 is what stands between this
tree and 0.2.0, and it cannot be done from here.
