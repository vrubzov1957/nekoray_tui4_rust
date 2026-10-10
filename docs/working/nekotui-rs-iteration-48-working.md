# nekotui-rs — iteration 48 working doc

**Status on the day:** in progress. This file is the plan and the journal behind
`docs/iteration_reports/nekotui-rs-iteration-48-report.md`, and it is written **before** the code so the
scope is fixed and a partial result can be reported honestly.

**Base:** `HEAD` = `6a473f9` (iteration 47 committed; PR B's first half landed). Branch
`feat/chain-mode-20261010`, clean tree.

**Environment:** macOS arm64, Rust 1.99.0. Pinned engines present at `dist/darwin-arm64/bin/`
(`sing-box 1.14.3`, `Xray 26.3.27`, `usque 4.2.1`), so the handbook's Шаг 0 gates are runnable here.

---

## 1. What this iteration is for

After iteration 47 chain mode is **reachable and legible**: `Shift+C` toggles the intent, the footer and
the header button show it, the `m` window draws the map, and `POST /v1/runtime/chain` reaches
`AppService::set_chain`. Two things are still missing from the handbook's §3.5 content list, and they are
the two halves of this iteration:

1. **The measurement through chain** (`§3.5`: «маркер «через chain» у результатов»; `CD-14`; `S-I`,
   `S-I′`, `S-I″`). Today a measurement of a node while a chain is applied runs **direct** — the test
   config has no hop — so the number a user reads is a number for a path the user did not choose. That is
   worse than a missing feature: it is a wrong answer that looks right. The decision is already recorded
   (`ADR-0133`); this iteration builds the write path it deferred.
2. **The flow intercepts** (`§7.5` M-4…M-10). Six of the seven remaining modals are reachable from keys
   and flows that already exist. Without them, chain mode silently changes the meaning of `Enter`, `+`,
   `shift+<n>` and `z` — the exact class of defect the modals exist to prevent (`ADR-0037`).

### 1.1 The line, drawn where the handbook's own invariants let it be drawn

| §3.5 exit item | This iteration |
|---|---|
| the `· chain` marker on a measurement result | **in scope** — `measured_via_chain`, migration `0019`, the tester's chain context, the `table.rs` suffix |
| TUI snapshots of the modals M-1…M-10 | **in scope for M-4, M-5, M-6, M-7, M-9, M-10** (M-1…M-3 landed in 47) |
| API tests: enable without a primary, enable with one, `StaleRevision`, refusal of an aux without a primary | **already green** (47); this iteration adds the *measurement* refusals |
| the manual `S-A…S-K` scenario on Linux | **not run** — no Linux stand here; recorded `not-run`, never as passed |

Deferred, each with a reason:

* **M-8** («the user disconnects the primary while intent = on»). The handbook's §8.3 also routes
  *deleting* the primary through M-8. But **no key or route disconnects only the primary**: `Enter` on
  the current primary is an explicit no-op (`app.rs:1989`), and the only teardown key is
  `ResetRuntimeConfirm`, which stops *every* plane. `AppService::disconnect_primary` exists
  (`neko-control/src/app.rs:5001`) but is exposed neither on the API nor in the TUI. M-8 therefore needs
  a **new user-facing action** first — a decision about the interface, not a modal — and inventing one to
  hang a modal on would be the tail wagging the dog. Recorded for iteration 49.
* **The QUIC conditional line in M-2** (§7.5's last paragraph). M-2 landed in 47 without it, and the line
  belongs with M-4's own conditional line, which is why the pair moves together — M-4 is in scope here,
  so its line is, and M-2's is a one-line follow-up in 49.
* **§13's CI wiring** (`extended.yml`'s `chain-live`, `native.yml`'s steps). Every workflow is
  `workflow_dispatch`, so an unverified YAML edit sits untested until a human dispatches it. Deferred
  again, with the exact change recorded.
* **The manual Linux scenario and the chaos matrix** (§3.6). No stand.

### 1.2 Why these two, and not one of them

They are the two ends of the same promise. The measurement is what a user reads to decide whether a
node is worth keeping; the intercepts are what the same user reads before a key changes the plan. A
measurement that silently ignores the chain and a key that silently rebuilds the plan are the same
defect at two moments — the interface showing a state the runtime is not in. Doing one without the other
would leave the promise half-made in a way that is hard to see.

---

## 2. Design decisions taken before the code

### 2.1 The flag is a fact about the *test config*, so the tester decides it

`ADR-0133` says the flag belongs to the tester's write path. The tester is where the config is compiled,
so the tester is the only place that knows whether a hop was in it. Concretely:

* `compile_test_config(spec, listen_port, chain: Option<&ChainRoute>)` gains the chain arm: with a route,
  the `proxy` outbound loses `domain_resolver` (`CD-08`) and gains `detour: chain-hop`, and a
  `chain-hop` SOCKS outbound is appended — **the same three calls an AUX config makes**
  (`strip_domain_resolver`, `set_detour`, `chain_hop_socks`), so the two paths cannot drift.
* `ServerTestResult` gains `measured_via_chain: bool`, set to `chain.is_some()` by `run_sing_box`. The
  control layer persists what the tester reported rather than re-deriving it, so there is one reader of
  the plan for this question.

The test config's **`route.default_domain_resolver` stays**: it is what the AUX config does (`compiler.rs`
`compile_aux`), and `CD-08` is specifically about the *outbound's own* resolver. Changing the route
default would be a second, unreviewed change to the resolution path; the live half of `S1` is what would
justify it, and it has not run.

### 2.2 `patch_latency` / `patch_speed` take `Option<bool>`, not `bool`

Three call sites do not represent a measurement:

* `TestStatus::Running` — the row is mid-test;
* the restore path when the operation was cancelled (`probe_latency_row`'s `previous_status`);
* the pre-flight `Error` when the node's compatibility is `Unsupported` — no probe ran.

Passing `Some(false)` from those would **erase** a chain mark left by an earlier measurement, which is a
worse lie than the one this column exists to prevent. So the parameter is `Option<bool>`: `None` means
"this write is not a measurement, leave the column alone", `Some(_)` means "a probe ran, this is its
answer". The SQL uses the same `CASE WHEN ?n IS NULL THEN measured_via_chain ELSE ?n END` shape the
existing `patch_speed` already uses for `latency_ms`.

### 2.3 A measurement with intent on and nothing applied is refused at the operation

`S-I′` is unambiguous («Замер не запускается»), and §8.1 lists `ChainRequiresPrimary` on `MeasureNode`.
The guard belongs where the operation is opened (`start_latency_*` / `start_speed_*`), not inside the
per-row probe: a row-level guard would run the batch and fail every row, which reports a plan-level
refusal as N node failures. One refusal, one error, before any process starts.

### 2.4 `S-I″` needs no new code — and that is the point

`§5.3` says a measurement whose generation moved is marked `Cancelled`, not `Error`. The existing
machinery already does exactly this: the operation owns a `CancellationToken`, and `run_sing_box` checks
it at every await point (`tester.rs:223`, `:242`, `:296`, `:355`, `:438`) and returns
`ErrorCode::Cancelled`. So the requirement is met by the mechanism chain mode inherits, and the iteration
pins it with a test rather than building a second one.

### 2.5 The intercepts are one view-model and one modal, with a stated precedence

Seven modals that differ only in title, body and the action they gate are one shape. So:

* `chain_view::ChainIntercept` — a pure enum carrying the data each needs (`SwitchPrimary { id, from,
  to }`, `AuxNeedsPrimary`, `ZapretBypasses`, `Unsupported { protocol, reason }`, `AuxIsPrimary { id,
  port }`, `QuicInChain { id, port }`), with `title()`, `body()` and `confirm_label()` derived from it.
  Same rule as `ChainPrompt` (`ADR-0136`): no client, no clock, no process, so every body is testable
  without a terminal, and no implementation term reaches the screen (`R15`).
* `ModalState::ChainIntercept(ChainIntercept)` — one variant, one render arm, one confirm arm that
  dispatches on the intercept. The two acknowledgement-only cases (`AuxNeedsPrimary`, `Unsupported`)
  dismiss on `Enter` exactly like `ZapretAuxOnly`.

**Precedence when more than one applies.** An AUX connect can trip several at once. The order is the
order of severity, and it is asserted:

1. **M-7** `Unsupported` — a hard refusal; the connect cannot proceed at all.
2. **M-5** `AuxNeedsPrimary` — intent on, nothing applied; fail-closed (`CD-12`), the connect cannot
   proceed.
3. **M-9** `AuxIsPrimary` — a warning; the connect may proceed.
4. **M-10** `QuicInChain` — a warning; the connect may proceed.

1 and 2 are refusals; 3 and 4 are confirmations. Between 3 and 4, identity outranks protocol: a chain of
one is the more surprising fact, and the QUIC warning is about a connection that is at least a real
chain.

### 2.6 M-7 gets its own error code, and the enable pre-flight adopts it

The handbook names `ChainUnsupportedProtocol` for `ConnectAux` in §8.1, while §8.2 lists only
`ChainRequiresPrimary` as new. Both are normative, and a distinct code is what lets the TUI show M-7
rather than the generic `UnsupportedProtocol` refusal — which is a **different** case in the same table
(§4.5: `XrayRequired` keeps the existing refusal and must not be given M-7's text, which advises "use
another node" for a node the user may legitimately use as the primary).

The enable pre-flight (`check_members`) currently returns `UnsupportedProtocol`; it moves to
`ChainUnsupportedProtocol` as well, because `refusal_text`'s own doc says the two sites must give the
same answer about the same block. One code, one sentence, two callers. The API maps the new code to `422`
beside `UnsupportedProtocol`.

### 2.7 Enabling chain stops the zapret exit (`R7`, `§5.2` step 5)

`§15.1` and `§5.2` step 5 both say enabling chain stops the zapret exit, and `set_chain` does not do it
today. It is the other half of M-6's policy — zapret never goes through the chain — so it lands here
rather than in a later pass. Turning zapret on while the intent is on shows M-6 and proceeds **directly**
(`§8.1`), which is the same rule read from the other end.

---

## 3. The plan

1. `0019_chain_measured.sql` + `migrations.rs` (`CURRENT_SCHEMA_VERSION = 19`) + the store's
   side-by-side test.
2. `ServerSummary.measured_via_chain` + `ServerPatch` + `SUMMARY_COLUMNS` + `row_summary` + `get_server`
   + the twelve literal sites.
3. `patch_latency` / `patch_speed` take `Option<bool>`.
4. `compile_test_config`'s chain arm; `ServerTester::test`/`run`/`run_sing_box`/`start_test_proxy` take
   `Option<&ChainRoute>`; `coordinator::test_server` too; `ServerTestResult.measured_via_chain`.
5. `AppService`: the route from the applied chain, the flag on the write, the `S-I′` guard.
6. `table.rs`'s `· chain` suffix.
7. `chain_view::ChainIntercept` + `ModalState::ChainIntercept` + the render arm + the confirm arm.
8. The six hooks: M-4 (`SelectConnect`), M-5/M-7/M-9/M-10 (`ToggleAux`/`ToggleAuxPinned`), M-6 + the
   zapret stop (`set_chain`, the zapret arm).
9. Tests: golden (the test config, both directions), `chain_slice` (S-I, S-I′, the connect refusals), the
   view-model, the rendered modals, the marker.
10. `ADR-0137`, the `CHANGELOG` section, the report, the archive.

---

## 4. Journal

(written as the work proceeds)

### 4.1 What changed against the plan, and why

* **M-9 is out of scope, and the reason is a finding rather than a preference.** `toggle_aux` treats a
  server **already in the plan** as a *removal* (`adding = !conns.iter().any(|c| c.server_id == server_id)`),
  so `+` on the Primary row takes the Primary down instead of adding an AUX beside it. M-9's text offers
  "connect anyway" (`Q-10`), and a modal whose confirmation did the opposite would be the interface
  showing one action while performing another — the failure `ADR-0037` names. Making M-9 real means
  letting the plan hold one server in **both** roles, which touches `normalize`, the AUX port allocator
  and the sidecar key. Recorded for iteration 49, and the underlying hazard — `+` on the Primary row —
  is reported as a defect in the **ordinary AUX key**, because that is what it is.
* **The Xray-required measurement is refused rather than chained.** Its test runs an Xray sidecar that
  carries no hop, so the measurement would leave directly while the chain is on. Teaching that sidecar
  the hop means changing `generate_config`, shared with the `WGx` path, for a case a refusal already
  handles honestly. `ChainUnsupportedProtocol`, with the block's sentence.
* **`ChainUnsupportedProtocol` was added, and the enable pre-flight adopted it.** The handbook names it
  in §8.1 while §8.2 lists only `ChainRequiresPrimary` as new; both are normative, and `refusal_text`'s
  own doc says the two refusal sites must agree. `UnsupportedProtocol` keeps its own meaning — M-7's
  advice would be wrong for a node the user may use as the Primary.
* **The decision was made pure.** `measurement_route` lives in `neko_control::chain` as a function over
  the snapshot and two specs, because reaching an *applied* chain through the service needs a real
  engine. `chain_slice.rs` can pin `S-I′` (a plan refuses) but not `S-I` (a chained measurement runs),
  and the pure function is what makes the rest testable.
* **`compile_test_config` became `pub`.** The handbook's §11.1 golden list names the test config, and an
  integration test can only assert what the product emits if it calls the product's own builder.
* **`is_quic_protocol` became `pub`.** M-10 needs the question the table asks, and a second `matches!`
  in `neko-tui` would be the protocol policy living in two places (`R12`).
* **The zapret stop is in scope after all**, because M-6's policy and it are the same rule read from
  opposite ends: zapret never runs through the chain, so enabling the mode stops an engaged tier, and
  turning the tier on while the mode is on says so first.

### 4.2 What the gates said

* `cargo test --workspace --locked --no-fail-fast` — **1262 passed, 6 failed, 6 ignored**. The 6 are the
  known environmental set (`ps failed: Operation not permitted`): `4 × neko-platform` (2 `identity`, 2
  `owner_lock`) + `2 × neko-runtime::warp::engine`. Iteration 47 measured 1233, so this iteration adds
  29 tests.
* `verify-static.py` — **191 passed, 0 failed, 1 warned** in the tree; the warn is the in-tree
  `dist`/`target`/`.git` hygiene notice.
* `cargo fmt --all -- --check` — clean.
* clippy, by **attribution**: `0` findings on the lines this iteration added (measured by mapping each
  finding's file:line against `git diff -U0`'s added ranges). Nine were found and fixed on the first
  pass; the tree total moved 308 → 299.

### 4.3 Not run

* `just chain-spikes` — no pin changed (`R13`).
* The manual Linux `S-A…S-K` scenario and the chaos matrix — no stand.
* The §13 CI wiring and the `docs/release.md` chain-live rule — deferred, unchanged from iteration 47.

