# nekotui-rs — iteration 49 report (PR B completed: M-8, M-9, the QUIC line, and the CI that gates a release)

**Status: SUCCESS** for the iteration's declared scope. PR B's seven declared items are now built; the
one thing the handbook asks for and the tree does not do — one server in **both** roles — is refused by
name, and the migration that would lift the refusal is written down with its exact shape (`ADR-0138`).
Шаг 5 (the hardening stand) and the two-platform smoke are untouched: they need a machine the sandbox is
not. **§11 is a late-discovered section**: a live verification of the measurement path on a real
installation found one defect (the catalog patch dropped the chain mark, so no `[C]` was ever visible),
fixed there with its own test.

Base: `HEAD` = `6df4af9` (iteration 48 committed). Branch `feat/chain-mode-20261010`.
Environment: macOS arm64, Rust 1.99.0. **Every cargo command in this iteration ran with
`CARGO_INCREMENTAL=0`** — the machine's disk reached 100 % during the work (§7).

---

## 1. The audit the task asked for

Read against the handbook's strict order, after this iteration:

| Step | Handbook's exit | State after iteration 49 |
|---|---|---|
| Шаг 0 — gates `G0` | `S-CFG`, `S1`, `S3`, `S5` recorded | **unchanged**, passed. No pin moved (`R13`). |
| Шаг 1 — `P0.4`, `P0.3` | the golden and the restart test | **unchanged**, passed. |
| Шаг 2 — `P0.1`, `P0.2` | both fixed | **unchanged**, passed. |
| Шаг 3 — PR A | domain, runtime, control | **unchanged**, passed. |
| Шаг 4 — PR B | API and TUI | **complete**: M-8, M-9 and the QUIC-over-QUIC line join M-1…M-7 and M-10. §3.5's third exit item — the manual `S-A…S-K` scenario on **Linux** — is still not run. |
| Шаг 5 — hardening | `§14.3` matrix | **not started** — no stand. |
| Шаг 6 — docs & release | ADR, `CHANGELOG`, `upstream-pinning.md`, `release.md`, the CI | **done except the two smokes**: `ADR-0138`, the `CHANGELOG` section, the `chain-live` job, the two `native.yml` steps, and both paragraphs. |

---

## 2. What was done

### 2.1 The `+`-on-the-Primary defect, fixed at its root

`AppService::toggle_aux` decided what the AUX key meant with
`adding = !conns.iter().any(|c| c.server_id == server_id)` — "is this server anywhere in the plan". That
asks about **membership**; the key's question is about the **role**. On a row holding the Primary role it
answered "already an AUX", the caller took the *removal* branch, and `+` on the Primary row **tore the
Primary down** — stopping the whole runtime when the Primary was the only connection. Reachable with
chain mode entirely off.

The predicate is now `DesiredRuntime::aux_key_intent`, a **pure function of the plan** with three total
answers — `Add`, `Remove { index }`, `RefusePrimaryRole` — and `toggle_aux` reads it and nothing else, so
the unpinned removal, the pinned slot's toggle, the add and the ceiling all ask one question once. Being
pure is the point: the defect is now pinned by a test that needs no runtime.

### 2.2 One server, one role — and M-9 as the rule stated plainly

Honouring §7.5's «Подключить всё равно?» would require the compiled plan to be keyed by the **connection**
rather than the `ServerId`, in four places (`§2.3`'s map), plus a role-aware WARP sidecar key — a
migration of the plan's identity across the product's core proxy path, to unlock a chain of one server
that M-9's own text says gives no benefit. So:

* **`ErrorCode::AuxMatchesPrimary`** is new. The overlap is refused **before** the missing-Primary guard,
  so a user who pressed `+` on the Primary row while chain is a plan is answered about their own mistake.
  `UnsupportedProtocol` is not reused: it means "cannot run at all", and M-9's advice is the opposite.
* **`neko_control::chain::aux_matches_primary_text(chain_intent)`** supplies the reason — the chain-of-one
  sentence with a chain on, the plain one-role sentence with it off — so the daemon's message and the
  modal that presents it cannot drift (`R12`).
* **M-9 is a single-button notice** (`ChainIntercept::AuxIsPrimary`), the shape M-5 and M-7 already use.
  The deviation from §7.5's `[Да]/[Нет]` is recorded in `ADR-0138` with the reason: the daemon is
  *refusing*, and a `[Да]` button that could not perform the connect would be the interface promising
  what it cannot do (`ADR-0037`).

### 2.3 M-8, and the action it needed

The handbook asks for M-8 in two places (§7.5, and §8.3's delete route) and the product had no trigger
for either: `disconnect_primary` was on neither the API nor the TUI, and `Enter` on the current Primary
was a no-op with a notice.

* **`Enter` on the row that holds the Primary disconnects it** (`§7.3` `OFF` п.1). The key that set the
  role is the key that unsets it, as `+` already does for an AUX channel. Without a chain it is
  immediate — cheap and reversible; with the chain intent on it is **M-8**.
* **`AppService::disconnect_primary`** stops delegating to `toggle_aux` (correct only while the old
  predicate was role-blind), gets its own body, returns the new `RuntimeSnapshot`, and **stops the
  runtime** when the Primary was the only connection — a plan `normalize` would have to reject.
* **Two routes into one modal.** `ConfirmDelete` on the Primary with the intent on raises M-8 with
  `and_delete: true`; the confirm disconnects and then deletes. The `bool` is the modal's **intent**
  (`§5.4`, not a prepared command). The plain disconnect is deferred off the render thread like every
  other runtime move; the delete route blocks, as `ConfirmDelete` already does.
* **The API**: `POST /v1/runtime/disconnect`, no body — the row acted on is whichever holds the role, so
  a body naming a server would be a second and worse answer to a question that has one. `Client` gains
  `disconnect_primary` in both arms; the new code maps to `409`.

### 2.4 The QUIC-over-QUIC line in M-2 and M-4

`chain_view::quic_over_quic(primary, aux)` is true when the Primary **and** at least one AUX member are
QUIC protocols, and both modals carry the same line from one constant. That is the research's `R2`
(«QUIC поверх QUIC … в обеих ролях») rather than §7.5's "or", and the deviation is recorded: M-10 already
warns when a QUIC node is connected as an AUX, at the moment of connecting, so a line that also fired for
one QUIC end would duplicate M-10 on every QUIC AUX and fire on every QUIC Primary for no reason.

The protocols arrive as a second lookup (`ProtocolLookup`), so `chain_view` stays a pure function of the
snapshot and the catalogue, and the predicate is `neko_domain::is_quic_protocol` — the policy table's own
(`R12`).

The reader of the plan's AUX members changed for the same reason: `aux_intercept` had written
`plan.aux().any(|conn| conn.server_id == id)` — a second copy of the key's question, whose answer differs
from the daemon's on the row that matters. With `aux_key_intent`, M-10 stops firing for a Primary row and
the daemon's M-9 arrives instead: one modal rather than two.

### 2.5 The §13 CI wiring and the two paragraphs

* **`extended.yml`** gains a `chain-live` job on `ubuntu-24.04`: install the toolchain, install `just`
  (the runner image does not ship it), cache `dist/linux-amd64/bin` under a key carrying
  `hashFiles('upstream/*.toml')`, `just upstreams`, then `just chain-check`.
* **`native.yml`** gains the two named chain steps on the macOS arm64 and Windows x86_64 legs.
* **`docs/release.md`** records that a release does not run unless `chain-live` was green on the same
  commit. **`docs/upstream-pinning.md`** records §14.6's paragraph as a rule of the runbook, with the
  "not overridden without an ADR" clause.
* `ci.yml` is unchanged — §13 says so, and the existing lanes pick the chain tests up by name.

### 2.6 The tests

| Where | What |
|---|---|
| `neko-domain/src/runtime.rs` | `aux_key_intent` over four plans, including the one the defect was about (`RefusePrimaryRole`, **not** `Remove`). |
| `neko-control/tests/chain_slice.rs` | the defect **end to end**; M-9's chain reason; an ordinary member still added; `disconnect_primary` with no Primary. |
| `neko-control/src/chain.rs` | `aux_matches_primary_text` in both branches, and the `R15` term check. |
| `neko-tui/src/chain_view.rs` | `quic_over_quic`'s six cases; M-2's line present and absent; M-4's from the same constant; M-8's two titles and verbs; M-9's body being the daemon's sentence verbatim. |
| `neko-tui/src/app.rs` | the M-9 mapping in `show_error`; `aux_intercept` silent for a Primary row; M-4's verdict for the **new** primary. |
| `neko-tui/src/modal/mod.rs` | M-8's two rendered shapes and M-9's refusal shape. |
| `neko-api/src/wire.rs` | the route names are namespaced and distinct from `/v1/runtime/stop` and `/v1/runtime/aux`. |

The end-to-end defect test turned out to need no engine: a failed `connect_primary` leaves the plan it
asked for in the runtime (`apply_failure` keeps `desired`, `CD-02`), so the fixture presses `+` on a
Primary row it never managed to connect.

---

## 3. Changed and new files

### Modified

| File | Change and why |
|---|---|
| `crates/neko-domain/src/runtime.rs` | `DesiredRuntime::aux_key_intent` + `AuxKeyIntent`; four tests. |
| `crates/neko-domain/src/error.rs` | `ErrorCode::AuxMatchesPrimary`, with what it means and why it is not `UnsupportedProtocol`. |
| `crates/neko-control/src/app.rs` | `toggle_aux` reads the plan's predicate and drops the role-blind branch; `disconnect_primary` gets its own body and returns the snapshot. |
| `crates/neko-control/src/chain.rs` | `aux_matches_primary_text`, and three tests. |
| `crates/neko-control/tests/chain_slice.rs` | four new tests. |
| `crates/neko-api/src/wire.rs` | `DISCONNECT_PATH`, and a route test. |
| `crates/neko-api/src/server.rs` | the route, the handler, and `AuxMatchesPrimary` → `409`. |
| `crates/neko-api/src/client.rs` | `Client::disconnect_primary` in both arms. |
| `crates/neko-tui/src/chain_view.rs` | `ProtocolLookup`, `quic_over_quic`, `plan_quic_over_quic`, `QUIC_OVER_QUIC_LINE`, `ChainIntercept::{DisconnectPrimary, AuxIsPrimary}`, `SwitchPrimary.quic_over_quic`; 6 new tests. |
| `crates/neko-tui/src/app.rs` | `protocol_of`, M-4's verdict, `aux_intercept` on the plan's predicate, `ConnectIntent::DisconnectPrimary`, the `Enter` toggle, M-8 on both routes, the M-9 mapping, the two confirm arms; 3 new tests. |
| `crates/neko-tui/src/modal/mod.rs` | 3 new rendered-modals tests. |
| `crates/neko-tui/src/reducer.rs` | `ChainPrompt::for_press` gains the protocol lookup. |
| `.github/workflows/extended.yml` | the `chain-live` job. |
| `.github/workflows/native.yml` | the two named chain steps. |
| `docs/release.md` | the `chain-live` gate rule, and the job in the workflow list. |
| `docs/upstream-pinning.md` | §14.6's paragraph as rule 4. |
| `CHANGELOG.md` | the `Unreleased — iteration 49` section. |

### New

| File | Why |
|---|---|
| `docs/adr/ADR-0138-one-server-holds-one-role.md` | the decisions, the two deviations, and the deferred migration with its exact shape. |
| `docs/working/nekotui-rs-iteration-49-working.md` | the plan and the journal. |
| `docs/iteration_reports/nekotui-rs-iteration-49-report.md` | this report. |

Total: **17 modified** (1335 insertions, 114 deletions) + **3 new**.

---

## 4. Architectural decisions

* **ADR-0138** — six decisions: the AUX key's meaning is the plan model's and about the role; a server
  holds one role and the overlap is refused by name; M-9 is a notice rather than a question; `Enter` on
  the Primary is the disconnect and M-8 confirms it on two routes; the QUIC line fires on both ends; the
  CI and the two paragraphs. Rejected: membership-based `adding`, reusing `UnsupportedProtocol`, a
  `[Да]/[Нет]` M-9, role-refusal only under a chain, pre-checking the role in the TUI, a new binding for
  the disconnect, the "or" reading of the QUIC line, a `just`-less CI job, and caching all of `dist/`.
* No new dependency, no new Cargo feature (`CD-20`), no new process, no schema change, no new table. `R10`
  holds.

---

## 5. Checks

Every command below ran in this environment. Nothing is marked passed that did not run.

| Command | Result | Note |
|---|---|---|
| `cargo fmt --all -- --check` | **passed** | run after the last edit. |
| `cargo check --workspace --all-targets --locked` | **passed**, warning-free | |
| `cargo check --workspace --all-targets --all-features --locked` | **passed**, warning-free | |
| `cargo test --workspace --locked --no-fail-fast` | **1285 passed, 6 failed, 6 ignored** | the 6 are the known environmental set: `4 × neko-platform` (2 `identity`, 2 `owner_lock`) + `2 × neko-runtime::warp::engine`, all `ps failed: Operation not permitted` — the sandbox refuses `/bin/ps`. Iteration 48 measured 1262, so this iteration adds 23 tests. |
| `python3 scripts/verify-static.py` | **191 passed, 0 failed, 1 warned** | the warning is the in-tree `dist`/`target`/`.git` hygiene notice, which cannot fail a gate. |
| clippy, by **attribution** | **0 findings on the lines this iteration added** | each finding's `file:line` mapped against `git diff -U0`'s added ranges. One was found and fixed on the first pass; the tree total moved 300 → 299. |
| `cargo test -p neko-tui --lib` | **216 passed** | iteration 48 measured 205. |
| `cargo test -p neko-control --test chain_slice` | **16 passed** | iteration 48 measured 12. |
| `cargo test -p neko-api` | **5 passed** | 1 new. |
| `cargo test -p neko-domain --lib` | **88 passed** | 4 new. |
| workflow YAML | **parses** | `extended.yml` jobs: `supply-chain-and-upstreams`, `performance`, `chain-live`, `installer-and-package-smoke`. Both external actions are pinned to full commit SHAs resolved from upstream, not invented. |
| `just chain-spikes` | **not run** | no pin changed (`R13`). The `#[ignore]`d suite still compiles under both feature configurations. |
| the manual `S-A…S-K` scenario on Linux | **not run** | no stand. |
| the CI workflows themselves | **not dispatched** | manual-only by design; a human runs them. |

---

## 6. Exact commands to build, run and verify

```sh
export PATH="/opt/homebrew/bin:$PATH"
cd /Users/user/Dev/nekoray_tui4_rust

# This iteration's own pieces.
cargo test -p neko-domain --lib runtime
cargo test -p neko-control --lib chain
cargo test -p neko-control --test chain_slice
cargo test -p neko-tui --lib chain_view
cargo test -p neko-tui --lib chain_intercept
cargo test -p neko-tui --lib chain_intercept_render
cargo test -p neko-api --locked

# The release gate for this iteration.
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo check --workspace --all-targets --all-features --locked
cargo test --workspace --locked --no-fail-fast
python3 scripts/verify-static.py

# The pinned-engine gates, and the CI job they mirror.
just chain-spikes
just chain-check          # == just chain-spikes; the TUI, API and control suites
```

**Manual verification of the surface.** `just dev`, then:

* connect a row as the Primary, move the cursor back onto it and press `Enter` → it **disconnects**
  (notice: "disconnecting the primary…"). With chain intent on (`Shift+C` first) the same press shows
  **M-8** naming the row, and `Enter` drops the role while the footer keeps saying the chain is a plan.
* press `+` on the Primary row → **M-9**, "This server is the primary", and the plan is **unchanged**
  (the old behaviour removed the Primary and, if it was the only connection, stopped everything).
* press `D` on the Primary row with the intent on → **M-8** with the title "Delete the primary?" and the
  verb `delete`; confirming disconnects and deletes.
* with a Hysteria2 primary and a TUIC AUX, `Shift+C` → **M-2** now carries a `QUIC over QUIC` line; a
  Hysteria2 primary with a VLESS AUX does not. The same line appears in **M-4** when the new primary makes
  the pairing.

---

## 7. Known limitations

* **A chain of one server is refused, not allowed.** §7.5's M-9 offers "connect anyway" and `Q-10`
  records that connecting is allowed; this product refuses. The reason is the plan's identity (§2.2), and
  the migration that would lift it is written out step by step in `ADR-0138`. It is a product call, not a
  code one.
* **M-9 is a notice, not a `[Да]/[Нет]` question** — a deliberate deviation from §7.5, recorded with the
  reason.
* **The QUIC line fires on both ends, not on either** — a deliberate deviation from §7.5's "or", on the
  research's `R2`, recorded with the reason.
* **`S-I` is still not asserted end to end,** and neither is anything else that needs a running Primary:
  the `chain_slice.rs` header names the gap and the file's own doc repeats it.
* **The zapret stop on enable is still not asserted end to end** (it needs an engaged tier, which needs
  the container router). What is asserted is the half that could regress silently.
* **The §13 CI wiring has not been dispatched.** The YAML parses and the SHAs resolve, but a manual
  workflow is verified by running it, and no one has.
* **Шаг 5 and the two-platform smoke are untouched.** They need a Linux stand and, for the smoke, macOS
  arm64 and Windows x86_64.
* **The disk reached 100 % during this iteration**, so every cargo run carried `CARGO_INCREMENTAL=0` and
  `target/release` plus the 11 GB incremental cache were removed. This affects how the gates were run and
  not what they measured, but a future full build will be slower until the cache regrows.

---

## 8. What the next iteration should do

1. **Шаг 5 — the hardening matrix and the chaos tests** (weight 20 % of the handbook's own estimate), and
   the manual `S-A…S-K` scenario on a Linux stand. The largest remaining block, and it cannot be done
   from here.
2. **The two-platform smoke** (macOS arm64, Windows x86_64) — the other half of what stands between this
   tree and 0.2.0.
3. **The plan-identity migration**, if the product decides a chain of one server is worth it. `ADR-0138`
   has the four steps; step 4 is already done.
4. **Re-run `just chain-spikes` on any pin bump** (`R13`). `S5` is a property of the pin.

---

## 9. Overall readiness after iteration 49

Two numbers, because they answer two different questions: **by the handbook** — how much of the plan the
document lays out is done; **by chain functionality** — how much of the mode a user can actually use.
They differ because the handbook's later steps are release work. Both are estimates and the arithmetic is
shown, so they can be argued with rather than trusted.

### 9.1 By the handbook's bootstrap sequence — ≈ 79 %

The weights are the handbook's own §3.8 distribution, rounded to a table that sums to 100. "Done" is read
against each step's **declared exit criterion**, not against "the code exists".

| Step | Content | Weight | Done | Why that fraction |
|---|---|---|---|---|
| Шаг 0 | gates `G0` | 5 | **0.7** | All four recorded and green, but `S1`/`S3` only in their **config** halves; `S4`, `S6`, `S8`, `S-R12`, `S10` are release gates and have not run. |
| Шаг 1 | `P0.4`, `P0.3` | 5 | **1.0** | Landed. |
| Шаг 2 | `P0.1`, `P0.2` | 5 | **1.0** | Landed. |
| Шаг 3 | PR A | 25 | **1.0** | Landed. |
| Шаг 4 | PR B: API and TUI | 25 | **0.95** | **All ten modals exist** (M-9 as a notice, M-8 on both routes) and the QUIC line is in. The missing 0.05 is §3.5's third exit item — the manual `S-A…S-K` scenario on **Linux** — which needs a stand. |
| Шаг 5 | hardening | 20 | **0.0** | Not started; no stand. |
| Шаг 6 | ADRs, `CHANGELOG`, `upstream-pinning.md`, `release.md`, the CI, the two smokes | 15 | **0.75** | All thirteen chain ADRs written, the `CHANGELOG` current, the `chain-live` job wired, both paragraphs written. The two-platform smoke is not run. |
| | **total** | **100** | | **0.05·0.7 + 0.05 + 0.05 + 0.25 + 0.25·0.95 + 0 + 0.15·0.75 = 79.25 → ≈ 79 %** |

Iteration 48 measured 67 %. The +12 is Шаг 4 finishing (0.85 → 0.95) and Шаг 6 gaining its CI and its two
paragraphs (0.45 → 0.75). **Шаг 5 is now the whole of the remaining gap on the code side, and it is not a
code gap** — it is a stand.

### 9.2 By chain functionality — ≈ 95 % of the MVP, ≈ 65 % of a shippable 0.2.0

Read against §15.1's MVP list:

| §15.1 item | State |
|---|---|
| intent, `Shift+C`, footer, button, map in `m` | **done** (47) |
| modals M-1…M-10 | **10 of 10** (48, 49) — M-9 is a notice, and the deviation is recorded |
| the `· chain` marker on results | **done** (48) |
| `chain-in` on a sing-box Primary; aux VLESS/VMess/Trojan/SS/SOCKS | **done** (45/46) |
| WGx through the Xray sidecar | **done**; `S3`'s config half green, its live half not run |
| Hy2 and TUIC with a warning | **done** (M-10, now with the M-2/M-4 line) |
| zapret stopped on enable, refused with M-6 | **done** (48) |
| the `P0.1`–`P0.4` fixes in the same release | **done** |
| `POST /v1/runtime/chain`, migration `0019`, docs, ADRs, `CHANGELOG` | **done** |

So the **implemented surface is ≈ 95 %** of the MVP. What is missing there is one conditional behaviour
(the QUIC line's "or" reading), one refused degenerate case (a chain of one), and the Xray-required aux
and Mu paths — the last two being **deliberate deferrals** (`§15.2`, `Q-01`, `Q-06`), not gaps.

The **shippable** figure is ≈ 65 %, and §12.6 is why: a release requires `just chain-check` green (it is),
the chaos tests passed (not run), and the smoke on macOS arm64 **and** Windows x86_64 (not run). None of
those is code — they are the §3.7 stand the project treats as a requirement rather than an option
(`Q-T2`) — but a release does not happen without them, and `docs/release.md` now says so.

### 9.3 What is left, in the order it should be taken

1. **Шаг 5: the hardening matrix and the chaos tests**, plus the manual Linux scenario. Largest by weight;
   needs a stand.
2. **The two-platform smoke.** The other half of the release gate.
3. **The plan-identity migration**, if a chain of one server is judged worth it — four steps in
   `ADR-0138`.
4. **Re-run `just chain-spikes` on any pin bump** (`R13`).

Items 1–2 are what stand between this tree and 0.2.0, and neither can be done from here. Everything the
handbook asks a keyboard and a macOS machine to do is done.

---

## 10. Chain readiness after iteration 49, and what a user can check today

This chapter is the practical one. §9 gives the percentages; this gives the **state of each thing the
handbook asks for**, and then a walkthrough a user can run on a machine with the pinned engines to see the
whole mode with their own eyes.

### 10.1 Readiness by the chain handbook

Each Шаг read against the exit criterion the handbook declares for it, not against "the code exists".

| Шаг | What the handbook asks for | Done | What is missing |
|---|---|---|---|
| **Шаг 0** — spikes `G0` | `S-CFG`, `S1`, `S3`, `S5` recorded and green | **yes** | `S1`/`S3` only in their **config** halves; the live halves were never run (no engine here beyond the pinned binaries). `S4`, `S6`, `S8`, `S-R12`, `S10` are release gates and have not run. |
| **Шаг 1** — `P0.4`, `P0.3` | the `WGx` golden, the sidecar restart test | **yes** | — |
| **Шаг 2** — `P0.1`, `P0.2` | both fixed | **yes** | — |
| **Шаг 3** — PR A | domain, runtime, control; no UI | **yes** | — |
| **Шаг 4** — PR B | API and TUI: the key, the footer, the button, the map, **M-1…M-10**, the marker | **yes for the code** | the manual `S-A…S-K` scenario on **Linux** has not been run |
| **Шаг 5** — hardening | `S-TUN`, `S-R12`, `S-LAT`, the chaos matrix | **no** | all of it |
| **Шаг 6** — release | ADRs, `CHANGELOG`, `upstream-pinning.md`, `release.md`, the CI, the two smokes | **yes except the smokes** | the macOS arm64 and Windows x86_64 smoke |

### 10.2 Readiness of the chain function itself

What the mode **does**, item by item, against §15.1's MVP list.

| Function | State | Note |
|---|---|---|
| Chain intent (`Shift+C`) | **works** | |
| The footer surface and its four sentences | **works** | colour **and** words (`ADR-0037`) |
| The header button | **works** | follows the intent |
| The map in `m` | **works** | routes + the `R-18` disclosure |
| **M-1** enable with no primary | **works** |
| **M-2** enable with a primary | **works** | now with the QUIC line when both ends are QUIC |
| **M-3** disable | **works** |
| **M-4** switch the primary | **works** | now with the same QUIC line |
| **M-5** aux with no applied chain | **works** | the daemon's `ChainRequiresPrimary`, presented |
| **M-6** zapret while the intent is on | **works** |
| **M-7** a node that cannot chain | **works** | the daemon's `ChainUnsupportedProtocol` |
| **M-8** disconnect / delete the primary | **works** | new this iteration, on both routes |
| **M-9** aux == primary | **works as a refusal** | new this iteration; not the handbook's `[Да]/[Нет]` |
| **M-10** first QUIC aux | **works** | once per session per node |
| The `· chain` marker on results | **works** | |
| A measurement through the chain | **works** | `S-I` proved at the config level, not end to end |
| `chain-in` on a sing-box primary | **works** |
| aux VLESS / VMess / Trojan / SS / SOCKS | **works** |
| `WGx` through the Xray sidecar | **works** | `S3`'s config half green |
| Hy2 / TUIC | **works** | with the warnings |
| zapret stopped on enable | **works** | asserted at the unit level |
| `POST /v1/runtime/chain` | **works** |
| `POST /v1/runtime/disconnect` | **works** | new this iteration |
| migration `0019` | **works** |
| Xray-required aux | **deferred** | §15.2, separate PR C |
| Mu (WARP MASQUE) in chain | **deferred** | `Unsupported` until `S6` finds an upstream proxy |
| A chain of one server | **refused** | `ADR-0138`; the migration is written out |
| Chains longer than two hops | **non-goal** | §15.3 |

### 10.3 What is done, what is not, what is left

**Done in 49.** The `+`-on-the-Primary defect, at its root. One server holds one role, refused by name.
M-8 and its action. M-9. The QUIC line in M-2 and M-4. The `disconnect` route. The §13 CI job and the two
documentation paragraphs.

**Not done, and not a gap.** A chain of one server (§10.2). The Xray-required aux and Mu paths — both
deferred in the handbook itself. The QUIC line's "or" reading — deliberately narrowed. M-9 as a question
rather than a notice. All four are recorded in `ADR-0138`.

**Left.** Шаг 5 (hardening + the chaos matrix), the manual Linux scenario, the two-platform smoke, the
plan-identity migration if the product wants it, and `just chain-spikes` on any pin bump. The first two
are the whole remaining code-side gap and neither can be closed from this machine.

### 10.4 What a user can use, and check, right now

A walkthrough against a real installation (`just dev`, with the pinned engines present). Everything below
is reachable with the keyboard; nothing needs a debugger.

**The mode itself.** `Shift+C`. With nothing connected → **M-1**, "the mode turns on as a plan"; confirm →
the footer takes the chain colour and reads `CHAIN · plan: connect a primary`, and the header button lights.
Connect a row (`Enter`), press `Shift+C` again → **M-2**, which now warns about the restart, the broken
chain, the address the remote AUX server sees, **and** — if both the primary and an AUX member are
Hysteria2 or TUIC — a `QUIC over QUIC` line. Confirm → the footer reads `CHAIN · active through "<name>"`.
`Shift+C` once more → **M-3**, and the primary keeps working as usual.

**The map.** `m`. With the chain applied it draws one route per AUX member and the disclosure line
"The remote server sees the primary's IP, not yours." With the intent on and nothing applied it says
"Chain: waiting for a primary" instead.

**The intercepts, one press each.**

| Press | Expect |
|---|---|
| `+` on a row, intent on, nothing applied | **M-5** — "Connect a primary first" |
| `+` on a Hysteria2/TUIC row, intent on | **M-10** — once per session; after answering, never again for that row |
| `+` on a node that cannot chain (Mu), chain applied | **M-7** — with the block's own sentence |
| `+` **on the Primary row** | **M-9** — "This server is the primary", and **the plan is unchanged** |
| `Enter` on a different row, chain applied | **M-4** — naming both primaries, plus the QUIC line for a QUIC pairing |
| `z`, intent on | **M-6** — zapret comes up **directly**, bypassing the chain |
| `Enter` on the row that is the Primary, intent on | **M-8** — "Disconnect the primary?", naming the row |
| `D` on the Primary row, intent on | **M-8** — title "Delete the primary?", verb `delete` |

**The two things that used to be broken.** These are the ones worth checking twice:

* `+` on the Primary row. It used to **remove the Primary** — and if the Primary was the only connection,
  stop the entire runtime. It now shows M-9 and leaves the plan exactly as it was.
* `Enter` on the row that is the Primary. It used to do nothing but print "already the Primary connection".
  It now **disconnects** — immediately with no chain, and with M-8 when the intent is on.

**The measurement.** With a chain applied, press `l` (or `s`) on a row that is **not** the primary. Its
result cell comes back with a `· chain` suffix, which is the one thing that tells you the number you are
reading describes the two-server path and not the single node. The Primary's own row has no suffix: its
dial is the chain's entry, not a hop through it (`CD-15`). An Xray-required row is **refused** while a
chain is applied, rather than measured directly.

**The two routes.** `POST /v1/runtime/chain` (with `expected_generation`, refused with `409` when stale)
and `POST /v1/runtime/disconnect`, which takes no body because the row it acts on is whichever holds the
role. Both return the new snapshot.

**What will *not* work, on purpose.** `+` on a server that is already the Primary (M-9). A chain of one
server. An Xray-required AUX. Mu in a chain. All four come back as an answer on screen rather than as
silence.

---

## 11. Live verification of the measurement path, on a real installation

After this iteration's code was built and run (`just run-package`), a chain was brought up on a real
subscription group — a sing-box primary on the base port plus one AUX on `base+1` — and the group's
latency/speed test was run with the chain applied. This chapter records what was checked, what was found,
and the one defect the check surfaced. Server addresses and exit IPs are described, not printed: this
repository is public.

### 11.1 The question: do the measurements go through the primary?

The user could not see a chain mark on any result row and suspected the measurements were leaving
directly. **They were not.** Three independent measurements agree:

1. **The primary's own log.** During the four-minute test window, the primary's `chain-in` inbound logged
   333 connections carrying the `[chain]` route rule, to **39 distinct destinations** — and those
   destinations are the *measured servers' own endpoints*, i.e. the dial each tester makes to reach the
   node it is measuring. Correlating the endpoints against the database: **33 of the 35 rows the store
   marked as chain-measured have their endpoint in that traffic.** The remaining two are a duplicate
   endpoint counted once and one hostname whose resolution did not survive the log's own formatting —
   not a second path.
2. **The store's verdict agrees with the daemon's.** 39 rows were tested in the window. **35 are marked
   `measured_via_chain = 1`** and all 35 are `sing_box`-backed. The **4 that are not marked are all
   `xray`-backed** — the protocol the handbook defers (`§15.2`) and which `ADR-0137` **refuses** rather
   than measures directly (`R2`: a measurement that leaves directly while the chain is on is the leak the
   refusal exists to prevent). Not one sing-box-backed row escaped the chain.
3. **The tester's own sockets.** A measurement spawns a short-lived sing-box carrying a test config; with
   a chain applied that config dials the primary's `chain-in`, and the primary forwards. The tester logs
   at `warn` (its config says so), which is why its own `chain-hop` lines are absent from the log — the
   evidence is on the primary's side, at `info`.

**Conclusion: the measurement path works as designed.** The suspicion was an artefact of the defect below.

### 11.2 The defect the check surfaced — and fixed here

`CatalogHandle`'s in-memory patch, `apply_patch` (crates/neko-control/src/catalog.rs), applied every
`ServerPatch` field **except** `measured_via_chain`. So the store kept the flag, the daemon wrote it, the
DB row carried it — and the row the TUI renders from did not, because the TUI reads the catalog snapshot,
not the store. Result: 35 correctly-marked rows on disk, **no mark visible on any of them**, and a user
who reasonably concluded the measurements were not chained.

The user's observation was therefore the symptom of a real bug, and the bug was in the layer that exists
precisely so this cannot happen: the catalog is the *cache* of the store, and a cache that drops a field
is a second, disagreeing answer to the same question.

**Fixed** by applying the field — tri-state, `None` leaves the mark alone, the same contract the store's
`patch_latency`/`patch_speed` already honour — and pinned by a test that asserts all three cases: a
marked patch marks, an unmarked status write does not clear, and an explicit `false` clears.

**The mark itself is now `[C]`** — the user asked for compact — instead of `· chain`. Same rule: applied
to a non-empty result only, and a row measured **outside** a chain is untouched (asserted by the same
tests, both directions).

### 11.3 The other observations, and what each one is

| Observation | What it actually is |
|---|---|
| `vlessx` rows (VLESS XHTTP, Xray-backed) show **red `error`** | **By design, not a failure to start.** An Xray-required node cannot be measured through a chain: its test runs an Xray sidecar that carries no hop, so the probe would leave directly. `ADR-0137` refuses it with `ChainUnsupportedProtocol` rather than run it wrong. All four such rows in the window are `error` and unmarked — exactly the designed outcome. Teaching the Xray *test* sidecar the hop is deferred (`§15.2`, PR C). |
| Many rows `unavailable` | 19 of the 35 chained measurements. Real, and expected: the path is now two servers plus a WireGuard tunnel, so a node that was marginal becomes unreachable. Several carry a latency **and** `unavailable` — the existing semantics (latency is best-effort metadata; the availability verdict is the strict check), not a new behaviour. |
| `available` / `reachable` rows carry plausible latencies | The chain works end to end: five `available`, eleven `reachable`, with latencies in the hundreds of milliseconds — consistent with a two-hop path through a WireGuard primary. |
| No `chain.*` events in the product's log | **§9's mandatory chain logging is not implemented.** `chain.applied`, `chain.intent_changed`, `chain.refused` and `chain.port_retry` do not exist anywhere in `crates/`. Everything above had to be read out of sing-box's own stderr. This is the next iteration's first item: it is mechanical, and its absence is what made this investigation necessary. |
| The refusal's reason is invisible on the row | An `error` row says nothing about *why*. The refusal text exists (`neko_control::chain::refusal_text`), reaches the API as a `detail`, and is lost at the row. Worth carrying into the details modal when the logging pass is done. |
| Migration `0019` on a production database | `schema_migrations` max = 19 and the column present, on a **142 466-row** catalog, with the tests run against it afterwards. The additive column is safe in production. |

### 11.4 The reusable method

Recorded because it is what made this answerable in minutes, and `ps` is useless under this sandbox:

* `lsof -a -nP -p <pid> -iTCP` — **`-a` is mandatory**; without it `lsof` ORs the predicates and returns
  unrelated processes.
* The primary binds `base` **and** the chain port; the AUX binds `base+1` and nothing else public.
* To prove a dial is chained: generate traffic, then read the process's sockets in the same instant.
  Chained ⇒ no public socket, only `127.0.0.1:<n> → 127.0.0.1:<chain-port>`. **Do not use the exit IP**:
  the AUX's own server is still the last hop, so the internet exit is the AUX server's either way. The
  handbook's claim is about the *client* IP arriving at the AUX server.
* Match the socket pair across the two processes — `127.0.0.1:57670 → :20000` on one and
  `127.0.0.1:20000 → :57670` on the other is one connection seen twice, which is not inference.
* The generated configs are not on disk after startup (`runtime/` is empty); sing-box's stderr, captured
  in `nekotui.log`, is the record.

### 11.5 What this changes about the readiness figures

§9's numbers stand — the measurement path was already counted as built and it *is* built. What changes is
the confidence behind them: the chain-measurement half of `CD-14` is now exercised **end to end on a real
installation**, which `§2.7`'s tests had only ever asserted at the config level. The `S-I` gap named in
§7 is therefore narrower than it was: what remains unproven there is only the *timing* of a chained probe
under load, not its path.

### 11.6 The footer's look, as the user asked for it

Two changes made during the same session, both from the user looking at the running mode:

* **The surface is teal, not orange.** `CHAIN_FOOTER_SURFACE` is derived from [`theme::CYAN`] now
  (`Rgb(42, 74, 69)` — a dark teal, legible under `TEXT`) instead of a dark peach. The rule that produced
  it is unchanged: a step darker than the accent, never a saturated surface, never a new hue claiming
  chain is a fourth proxy mode.
* **The footer's chain line is a label, not a sentence**: `[CHAIN MODE]` when applied,
  `[CHAIN MODE · plan]` when the intent is on and the chain is not running. §7.3's three sentences
  collapsed into two compact ones — a recorded deviation. *Which* plan state it is, and the Primary's
  name when it is running, moved to where they were already drawn: the `m` map (`§7.4`), which still says
  "Chain: waiting for a primary" and names every route. `ADR-0037` still holds — the label names the mode
  in words, so the surface is never the only signal.

The result-cell mark is `[C]` for the same reason (§11.2), and both are asserted in both directions: a
chained measurement carries the mark, and a direct one carries nothing.
