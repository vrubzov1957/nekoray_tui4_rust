# nekotui-rs — iteration 47 report (PR B, first half: the chain becomes reachable)

**Status: SUCCESS** for the iteration's declared scope (handbook §3.5, the reachable half). PR B remains
open: the `m`-window chain **marker** on measurement rows, the five intercept modals (M-4, M-6, M-8, M-9,
M-10), and the CI/release wiring of §13 are deferred with reasons in §7. One **defect in PR A** was found
and fixed on the way — see §2.6.

Base: `HEAD` = `2adfaca` (iteration 46 committed). Branch `feat/chain-mode-20261010`, clean tree.
Environment: macOS arm64, Rust 1.99.0, pinned engines present at `dist/darwin-arm64/bin/`.

---

## 1. The audit the task asked for

Read against the handbook's strict order, after this iteration:

| Step | Handbook's exit | State after iteration 47 |
|---|---|---|
| Шаг 0 — gates `G0` | `S-CFG`, `S1`, `S3`, `S5` recorded | **passed.** Closed in iterations 44/45; `chain_live` still holds (§5). |
| Шаг 1 — `P0.4`, `P0.3` | the golden and the restart test | **passed**, unchanged. |
| Шаг 2 — `P0.1`, `P0.2` | both fixed | **passed**, unchanged. |
| Шаг 3 — PR A | domain, runtime, control; `chain_golden`, `chain_slice`, migration `0019` | **`chain_slice` now exists** (§2.6), which was PR A's last unwritten exit item. Migration `0019` and the tester's chain context stay deferred (`ADR-0133`, §7). |
| Шаг 4 — PR B | API and TUI | **first half done.** `POST /v1/runtime/chain` + clients, `Shift+C`, the footer, the button, M-1…M-3, the map, `chain_view.rs`. Deferred: the result-row marker, M-4/M-6/M-8/M-9/M-10, the manual Linux scenario. |
| Шаг 5 — hardening | `§14.3` matrix | **not started.** |
| Шаг 6 — docs | ADR, `CHANGELOG` | **done for this iteration**: `ADR-0136`, the `CHANGELOG` section, this report, the working doc. |

---

## 2. What was done

### 2.1 The API surface (`§4.2`)

`CHAIN_PATH = "/v1/runtime/chain"`, named once in `wire.rs` beside the DNS and zapret routes, with
`ChainAction { enabled, expected_generation }`. One route for both directions, because turning chain on
and off is one field of one resource — unlike the resolver, whose two directions touch different things.
The handler is three lines: the pre-flight, the port reservation, the session and the refusal are all the
service's, because a remote client and the TUI must get the same answers (`CD-19`).

`Client::set_chain` is on **both** arms, so an embedded TUI and a remote one take the same path.

### 2.2 The stale-generation guard (`§4.2`, `§8.3`)

`AppService::set_chain(enabled, expected_generation)` refuses a token older than the plan with
`StaleRevision`, carrying the current generation in `current_revision` so a client can rebuild without a
second read. The check runs **first** — before the no-op shortcut and before the pre-flight — because the
promise the token makes is that a stale command changes **nothing**, and a command that asks for the state
already in effect is precisely the case where a silent `Ok` would be a lie. `None` is legal (`CD-19`).

### 2.3 The view-model (`chain_view.rs`, new)

`crates/neko-tui/src/chain_view.rs` (624 lines) derives the whole surface from a
`neko_domain::RuntimeSnapshot` plus a name lookup: the footer state (`§7.3`'s four rows), the button state
(`§7.2`), the map (`§7.4`), the three prompt bodies (M-1/M-2/M-3), and the generation a confirmation must
quote. Nothing else is read — no client, no process, no clock — so every state is testable without a
terminal, which is what `R8` and the handbook's §2.2 ask for. Sixteen tests, including two sweeps that
assert no implementation term (`chain-in`, `chain-hop`, `detour`, `dialerProxy`, `sockopt`) reaches the
footer or a modal (`R15`).

The map is built from `ChainSnapshot.members` — a fact the coordinator already fills from the plan —
rather than from the flows endpoint with a `chain_member` field, which is a deviation from §4.2 recorded in
`ADR-0136`: the map describes the **plan**, and a member whose sockets are idle must not vanish from its
own map.

### 2.4 The TUI surface

* **`Shift+C`** (`§7.1`, `CD-17`): `Action::Chain`, one registry row, one arm in `input.rs`. The Russian
  layout's uppercase `С` reaches it through the existing `normalize_russian_layout`; plain `c` stays
  unbound. It is a **local** action — it raises a confirmation and touches nothing (`§5.4`).
* **The footer** (`CD-18`, `§7.2`/`§7.3`): `theme::CHAIN_FOOTER_SURFACE`, a deliberate step darker than
  `PEACH`, applied to every branch of `render_footer` — hints, flash and active-test strip — while the
  intent is on. The state is always named in words (`ADR-0037`). The chain line rides on the **right**
  beside the version, so it never pushes key hints off the edge, and it yields to the version when both
  cannot fit.
* **The header button** (`§7.2`): a `Chain` control whose colour follows the **intent**, not the applied
  fact — a button that only lit once a Primary connected would read as "chain is off" at the moment the
  user had just turned it on.
* **The `m` window** (`§7.4`): the map block, with the `R-18` address disclosure whenever the chain is
  applied, and nothing at all when there is no chain.
* **The confirmation** (`§7.5` M-1…M-3): `ModalState::Chain(ChainPrompt)`, the body composed when the key
  is pressed from the snapshot it was pressed against, so the text cannot change under the cursor. The
  confirm handler refuses a plane switch already in flight and sends `expected_generation` from the same
  snapshot.

### 2.5 The tests

* `chain_view.rs` — 16 unit tests over every state.
* `render.rs` (`chain_footer_render_tests`) — the footer drawn into `ratatui`'s own `TestBackend`; the
  chain surface is painted and the state named, and neither with the intent off. `TestBackend` is part of
  the crate the file already depends on, so this is not a new dependency (`R10`) and it is strictly
  stronger than the string assertions the rest of the UI tests use.
* `modal/mod.rs` (`chain_modal_render_tests`, `chain_map_render_tests`) — the confirmation's title, body
  and verb; the map's routes and disclosure, its absence without a chain, and the waiting state.
* `input.rs`, `reducer.rs` — the key in both layouts, the registry row, and the prompt composed from the
  snapshot.
* `wire.rs` — the body round-trips with and without the token, in both directions.

### 2.6 `chain_slice.rs` — and the PR A defect it found

`crates/neko-control/tests/chain_slice.rs` (498 lines) is the `AppService` harness PR A's exit criterion
asked for and that `neko-control/tests/` did not have. It builds the real service over a private
application root and a real coordinator, with **no engine installed**, and asserts ten behaviours: the
plan, the fixed session, the secret-free snapshot (on the wire form and on `Debug`), the stale token in
both orderings, and the fail-closed `ChainRequiresPrimary` refusal on an AUX connect.

The first run of it **failed on the handbook's own M-1 case**: `set_chain(true)` on an idle machine
returned `InvalidArgument` ("runtime requires at least one connection"), because PR A's `set_chain` always
went through `apply_runtime` while `DesiredRuntime::normalize` refuses `socks_enabled` together with an
empty connection list. `S-A` — "Shift+C with no Primary connected" — was therefore **unimplementable**:
the one modal the handbook's §7.5 table begins with. Fixed in §2.7; the harness is what found it, which is
the argument for the harness in one sentence.

### 2.7 The `S-A` fix

`set_chain` now derives `socks_enabled` from the plan (`!desired.connections.is_empty()`) instead of
carrying it over. With a connection present the flag is unchanged, so this is not a second rule about
`socks_enabled`; it is the empty case, which the model already says cannot have SOCKS on. Recorded in
`ADR-0136` decision 5 and pinned by `enabling_chain_without_a_primary_is_a_plan` and
`a_plan_is_never_refused_for_the_absence_of_a_primary`.

### 2.8 `just chain-check` runs the control package

`chain_slice.rs` is PR A's own exit criterion and **no recipe ran it**: the recipe ran the TUI and the API
packages only, with a comment explaining that no chain test lived in either yet. `neko-control` is added
and the comment corrected.

### 2.9 New documents

* `docs/adr/ADR-0136-the-chain-surface-is-one-view-model-and-a-token-checked-first.md` — the view-model,
  the English texts, the snapshot-derived map, the token checked first, and the `S-A` fix.
* `docs/working/nekotui-rs-iteration-47-working.md` — the plan, written before the code.

---

## 3. Changed and new files

### Modified

| File | Change and why |
|---|---|
| `crates/neko-api/src/wire.rs` | `CHAIN_PATH` + `ChainAction`; one round-trip test that asserts the token survives and an unqualified body omits the key. |
| `crates/neko-api/src/server.rs` | the route and a three-line handler; the wire imports. |
| `crates/neko-api/src/client.rs` | `Client::set_chain` on both arms. |
| `crates/neko-control/src/app.rs` | `set_chain(enabled, expected_generation)` with the `StaleRevision` guard first, and the `socks_enabled` derivation that makes `S-A` work. |
| `crates/neko-tui/src/action.rs` | `Action::Chain` and its `shift+c` registry row. |
| `crates/neko-tui/src/input.rs` | the `Char('C')` arm; a four-claim test (both layouts, plain `c` free, the registry row). |
| `crates/neko-tui/src/state.rs` | `ModalState::Chain(ChainPrompt)` and the import. |
| `crates/neko-tui/src/reducer.rs` | the local arm that opens the confirmation from the snapshot; three tests. |
| `crates/neko-tui/src/modal/mod.rs` | the `Chain` render arm; the map block in the connections window; the two new render-test modules. |
| `crates/neko-tui/src/render.rs` | the footer surface and chain line; `ControlKind::Chain(bool)` and the header button; the rendered-footer tests. |
| `crates/neko-tui/src/theme.rs` | `CHAIN_FOOTER_SURFACE`. |
| `crates/neko-tui/src/lib.rs` | `pub mod chain_view;`. |
| `justfile` | `chain-check` runs `neko-control` too, and its comment is corrected. |
| `CHANGELOG.md` | the `Unreleased — iteration 47` section. |

### New

| File | Why |
|---|---|
| `crates/neko-tui/src/chain_view.rs` | the chain surface's pure view-model. |
| `crates/neko-control/tests/chain_slice.rs` | the `AppService` harness and the ten behaviours it asserts. |
| `docs/adr/ADR-0136-…md` | the decisions this surface makes. |
| `docs/working/nekotui-rs-iteration-47-working.md` | the plan. |
| `docs/iteration_reports/nekotui-rs-iteration-47-report.md` | this report. |

Total: **15 modified** (827 insertions) + **5 new** (≈1 400 lines including tests and docs).

---

## 4. Architectural decisions

* **ADR-0136** — five decisions: the surface is one pure view-model over the snapshot plus a name lookup;
  the handbook's §7.3/§7.5 texts are the *content* and are rendered in the product's language (there is no
  Cyrillic string anywhere in `neko-tui`); the map comes from `ChainSnapshot.members` rather than from the
  flows endpoint; the generation token is optional and is checked before the no-op shortcut; and `S-A`
  works, because the intent may be set with nothing connected. Rejected: bodies composed in `render.rs`,
  the handbook's Russian strings verbatim, a `chain_member` flows field, a required token, checking the
  token after the shortcut, and resolving a Primary in `set_chain` the way TUN does.
* No new dependency, no new Cargo feature (`CD-20`), no new wire response type, no new process, no new
  table. `R10` holds.

---

## 5. Checks

Every command below ran in this environment (macOS arm64, Rust 1.99.0,
`export PATH=/opt/homebrew/bin:$PATH`). Nothing is marked passed that did not run.

| Command | Result | Note |
|---|---|---|
| `cargo fmt --all -- --check` | **passed** | run after the last edit. |
| `cargo check --workspace --all-targets --locked` | **passed**, warning-free | |
| `cargo check --workspace --all-targets --all-features --locked` | **passed**, warning-free | |
| `cargo test --workspace --locked --no-fail-fast` | **1233 passed, 6 failed, 6 ignored** | the 6 are the known environmental set: `4 × neko-platform` (2 `identity`, 2 `owner_lock`) + `2 × neko-runtime::warp::engine`, all `ps failed: Operation not permitted` — the sandbox refuses `/bin/ps`. Identical in kind and count to the iteration-46 measurement. |
| `python3 scripts/verify-static.py` | **191 passed, 0 failed, 1 warned** | the warning is the in-tree `dist`/`target`/`.git` hygiene notice, which cannot fail a gate. |
| `cargo clippy -p neko-tui -p neko-api -p neko-control --all-targets --all-features --locked --no-deps` | **0 findings in the files this iteration owns** | measured by attribution (`sed -n 's/^ *--> \(.*\):[0-9]*:[0-9]*$/\1/p'` over the log, grouped by file) and cross-checked against `git diff -U0`'s added ranges: the remaining findings in `render.rs` (5 × `u64 → f64` casts, 1 engine-state assert) and `modal/mod.rs` (1 `contains("*")`) are all on lines this iteration did not add. Repo-wide clippy is red at `HEAD` and is not made green here. |
| `cargo test -p neko-control --test chain_slice --locked` | **passed**, 10 tests | |
| `cargo test -p neko-tui --lib` | **passed**, 190 tests | 27 of them new: 16 in `chain_view.rs`, 2 rendered-footer, 2 modal, 3 map, 1 input, 3 reducer. |
| `cargo test -p neko-api --locked` | **passed**, 4 tests | |
| `just chain-spikes` | **not run this iteration** | the gates are re-run on a pin bump (`R13`); no pin changed. The `#[ignore]`d suite still compiles under both feature configurations, which is what the two `cargo check` lines prove. |
| the manual `S-A…S-K` scenario on Linux | **not run** | no Linux stand here. §7. |
| the CI wiring of §13 (`extended.yml`'s `chain-live`, `native.yml`'s chain steps) | **not run / not written** | §7. |
| `tar -cf` (excludes `target`, `dist`, `.git`, `tmp`, `.workbuddy-ai`, `.mimocode`, `.freebuff`, `node_modules`, `__pycache__`, `*.pyc`, `.DS_Store`, `nekotui-export-*.json`) → `gzip -9` | **passed** — `dist/nekotui-rs-iteration-47.tar.gz`, 6.1 MB, 1 500 entries | the hygiene grep over the listing finds none of the banned names. |
| `python3 scripts/verify-static.py` on the **unpacked** archive | **192 passed, 0 failed, 0 warned** | one check better than the tree: the `dist`/`target`/`.git` hygiene notice cannot fire on a clean drop. |

---

## 6. Exact commands to build, run and verify

```sh
export PATH="/opt/homebrew/bin:$PATH"
cd /Users/user/Dev/nekoray_tui4_rust

# This iteration's own pieces.
cargo test -p neko-tui --lib chain_view
cargo test -p neko-tui --lib chain_footer_render
cargo test -p neko-tui --lib chain_modal_render
cargo test -p neko-tui --lib chain_map_render
cargo test -p neko-tui --lib chain_key_tests
cargo test -p neko-control --test chain_slice
cargo test -p neko-api --locked

# The release gate for this iteration.
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo check --workspace --all-targets --all-features --locked
cargo test --workspace --locked --no-fail-fast
python3 scripts/verify-static.py

# The pinned-engine gates (needs dist/<platform>/bin or NEKOTUI_SING_BOX / NEKOTUI_XRAY):
just chain-spikes
# and the handbook's §14.3 pre-pin-bump check, which now covers the control slice too:
just chain-check
```

**Manual verification of the surface.** `just dev`, then: `Shift+C` on an idle machine → the M-1 modal,
`Enter` → the footer turns to `CHAIN_FOOTER_SURFACE` and reads `CHAIN · plan: connect a primary`, the header
`Chain` control is lit, and `m` shows `Chain: waiting for a primary`. `Shift+C` again → M-3, `Enter` → the
ordinary footer. A remote client can do the same with
`curl -X POST .../v1/runtime/chain -d '{"enabled":true}'`; adding `"expected_generation":<old>` returns
`409` with `current_revision` in the body.

---

## 7. Known limitations

* **The result-row marker is not drawn** (`§7.4`'s last line, `CD-14`). It needs `measured_via_chain`,
  migration `0019` and the tester's chain context — the decision is recorded in `ADR-0133`, and the
  implementation is a runtime subsystem of its own, not a TUI change. The map and the footer ship without
  it; nothing on screen claims a marker exists.
* **M-4, M-6, M-8, M-9, M-10 are not built.** Each intercepts an existing flow (switch primary, connect
  zapret, disconnect primary, aux == primary, first QUIC connect) that must first learn about chain. The
  three this iteration's own key needs — M-1/M-2/M-3 — are built.
* **The QUIC conditional lines** in M-2/M-4 (§7.5's last paragraph) are not built, and they are deferred
  with M-10: both are the same feature, the QUIC presentation, and building the line without the modal
  would put a warning in front of a flow that cannot yet warn.
* **The manual `S-A…S-K` scenario on Linux is not run**, and the chaos matrix (`kill primary in chain`,
  loss) is not run. No stand here; recorded `not-run`, never as passed.
* **`just chain-spikes` was not re-run.** No pin changed, and `R13` ties the gates to pin bumps.
* **The §13 CI wiring is not written.** `extended.yml` has no `chain-live` job and `native.yml` has no
  chain step. It is a §13/§3.7 (release) item and every workflow is `workflow_dispatch`, so an unverified
  YAML edit would sit untested until a human dispatched it; deferring it with the exact change recorded is
  the honest option, but it is genuinely undone.
* **"Enable with a Primary connected" is not asserted end to end.** It needs a running Primary, which needs
  an engine; `chain_slice.rs`'s header states the gap and the level below (`chain_golden.rs`) covers the
  compiler and the `epoch` bookkeeping.
* **The pre-flight's refusal is not reachable through the service** in this environment: it needs a plan
  that already holds an `Unsupported` member, and putting one there needs an apply, which needs an engine.
  It is covered at the unit level in `neko-control::chain`. `chain_slice.rs` asserts the *other* fail-closed
  half (the AUX connect) end to end.
* **`just chain-check` now runs the whole `neko-control` package**, which adds ~5 s to a manual release
  gate. Deliberate: a name filter that matches nothing reports success after running zero tests.

---

## 8. What the next iteration should do

1. **PR B, second half.** `measured_via_chain` + migration `0019` + the tester's chain context (`CD-14`,
   `ADR-0133`), and the `· chain` marker in `table.rs`'s result cell. Then M-4/M-6/M-8/M-9/M-10 and the
   QUIC conditional lines, each in the flow it interrupts.
2. **The §13 CI wiring**: `extended.yml`'s `chain-live` job (`just upstreams` with a cache, then
   `just chain-check`), and the two `native.yml` steps. The handbook's rule that a release does not run
   unless `chain-live` was green belongs in `docs/release.md` at the same time.
3. **The manual Linux scenario** `S-A…S-K`, and the chaos matrix. §3.5's exit criterion is not met until
   it is run on a stand.
4. **Re-run `just chain-spikes` on any pin bump** (`R13`). `S5` is a property of the pin.
5. **The `ADR-0135` «Остатки» cleanup pass** (`warp` feature, the `WarpControl` header indicator, the paste
   refusal inside the WARP group) — a separate code pass, not part of chain.
