# nekotui-rs — iteration 47 working doc

**Status on the day:** in progress. This file is the plan and the journal behind
`docs/iteration_reports/nekotui-rs-iteration-47-report.md`, and it is written **before** the code so the
scope is fixed and a partial result can be reported honestly.

**Base:** `HEAD` = `2adfaca` (iteration 46 committed; PR A's runtime half landed). Branch
`feat/chain-mode-20261010`, clean tree.

**Environment:** macOS arm64, Rust 1.99.0. Pinned engines present at `dist/darwin-arm64/bin/`
(`sing-box 1.14.3`, `Xray 26.3.27`, `usque 4.2.1`), so the handbook's Шаг 0 gates are runnable here.

---

## 1. What this iteration is for

The handbook's §3.5 step is **PR B**: the API and the TUI. After iterations 43–46 the whole daemon half
of chain exists (`ChainSession`, `ChainRoute`, `ChainHop`, `ChainSnapshot`, `ChainSupport`, the sing-box
compiler seam, the `WGx` hop inside the sidecar config, the `(node, epoch, spec_hash)` key, the
post-apply `epoch` reconcile, `AppService::set_chain`, the enable pre-flight) — and **nothing can reach
it**. There is no `/v1/runtime/chain` route, no `Client::set_chain`, no key, no footer, no button and no
modal. Chain mode is unreachable by a user, which is the largest remaining gap in the MVP (§15.1).

This iteration lands the **first half of PR B: the chain becomes reachable and legible**.

### 1.1 The line, drawn where the handbook's own invariants let it be drawn

The handbook's §3.5 exit list is:

| §3.5 exit item | This iteration |
|---|---|
| TUI snapshots of the footer, the button, the modals and the map | **in scope** — as unit tests over the view-model and the rendered rows (this repo has no snapshot harness; see §4.2) |
| API tests: enable without a primary, enable with one, `StaleRevision` on a stale `expected_generation`, refusal of an aux without a primary | **in scope** — `chain_slice.rs` |
| the manual `S-A…S-K` scenario on Linux | **not run** — no Linux stand here; recorded `not-run`, never as passed |

Deferred, each with the reason the *previous* iteration already gave and this one confirms:

* **`measured_via_chain` + migration `0019` + the `· chain` marker** (`CD-14`, §7.4's last line).
  This is the **tester's** write path, and the tester has no chain context today: threading one means
  changing `ServerTester::test` → `coordinator::test_server` → both control call sites, plus a
  chain-aware test config. `ADR-0133` records the decision; the implementation is a runtime subsystem
  of its own. It is *not* a TUI change, which is why it does not ride here.
* **M-4, M-6, M-8, M-9, M-10.** Every one of them intercepts a flow that already exists and would have
  to grow a chain branch (switch primary, connect zapret, disconnect primary, aux == primary, first
  QUIC connect). M-1/M-2/M-3 are the ones this iteration's new key needs; the rest are the same
  subsystem (the confirmation flow) applied to five existing actions, and doing them half-way would
  put a modal in front of a flow that cannot yet be told about chain.
* **The live chaos matrix** (`kill primary in chain`, loss) — needs a stand.

### 1.2 What "reachable" means concretely

After this iteration a user can press `Shift+C` (or `Shift+С` on the Russian layout), read a
confirmation built from the snapshot, confirm, and see the footer change surface and name the state.
A remote client can `POST /v1/runtime/chain {"enabled": true}` and get the ordinary `RuntimeSnapshot`
back. Turning it off is the same key. The `m` window draws the chain map for every member.

## 2. In scope

1. **The API** (§4.2). `CHAIN_PATH = "/v1/runtime/chain"`, `ChainAction { enabled, expected_generation }`,
   the route, the handler, and `Client::set_chain` on **both** arms of the client enum. The response is
   the ordinary `RuntimeSnapshot`; no new response type.
2. **The stale-generation guard** (§4.2, §8.3). `AppService::set_chain` takes
   `expected_generation: Option<u64>` and returns `StaleRevision` **before touching a process** when the
   token is older than `desired.generation`. This is the optimistic-concurrency half of §5.4 that the
   TUI needs and that does not exist yet.
3. **The view-model** (`chain_view.rs`, §7.3/§7.2/§7.4). A new, pure, TUI-local module that turns a
   `ChainSnapshot` plus the catalogue's names into: the footer state, the button state, and the map
   lines. `R8` says the UI computes no facts about chain; it *presents* the daemon's. Every state the
   handbook names is one arm here, and it is tested without a terminal.
4. **The surface.** `Action::Chain`, the `shift+c` binding row, the `input.rs` arm, the
   `ModalState::Chain` prompt with the M-1/M-2/M-3 bodies, `theme::CHAIN_FOOTER_SURFACE`, the footer's
   chain state line, the header's chain button, and the `m` window's chain map.
5. **`chain_slice.rs`** — the `AppService` harness `neko-control/tests/` does not have, and the four
   API behaviours §3.5 asks for.
6. **`ADR-0136`** — the decisions this surface makes that the handbook does not.

## 3. Out of scope, with the reason

| Deferred | Why it is not here |
|---|---|
| `measured_via_chain`, migration `0019`, the `· chain` marker | The tester's chain context (see §1.1). Decision already recorded in `ADR-0133`. |
| M-4, M-6, M-8, M-9, M-10 | Each intercepts an existing flow that must first learn about chain. |
| Measurement cancellation by `generation` (§5.3) | Same tester subsystem as the flag. |
| The manual Linux scenario, the chaos matrix | No stand. |
| `just chain-check`'s TUI/API halves | They exist already (`justfile:565`); this iteration gives them their first chain tests. |

## 4. Decisions taken while designing

### 4.1 The stale token is `Option<u64>`, and it is checked before the pre-flight

The handbook's §4.2 body is `{"enabled": bool, "expected_generation": u64 | null}`. `Option` rather
than a required number, because the TUI's own path has no reason to send one on a fresh keypress and
the daemon is a trusted local channel (`CD-19`). The check runs **first**, before the pre-flight and
before any port is chosen: a stale command must change nothing at all, which is the whole point of the
token (`§8.3`: the second of two simultaneous actions gets `StaleRevision` and the UI rebuilds).

### 4.2 There is no snapshot harness, so the "TUI snapshots" are unit tests

`crates/neko-tui` has no `insta`, no `.snap` files and an empty `[dev-dependencies]`. Its established
form is an inline `#[cfg(test)] mod` asserting the returned `String`/`Line`/style. §3.5 says "TUI
snapshots"; the honest reading in this repo is "assert the composed rows and the style of every state",
which is what `chain_view.rs`'s tests and `render.rs`'s footer tests do. Introducing a snapshot crate
would be a new dependency for a UI-testing style the codebase does not use — `R10` forbids it.

### 4.3 The map is built from the snapshot, not from `/v1/runtime/flows`

§4.2 says the map comes from `GET /v1/runtime/flows` with a `chain_member` field added per row. That is
one way; this iteration takes the other, and the reason is `R8`. `ChainSnapshot` already carries
`members` (the coordinator fills it from `desired.aux()` whenever a chain is applied), so the map is a
pure function of a fact the UI already receives — no new wire field, no new runtime bookkeeping, and
nothing to keep in sync. `flows` describes *sockets*; the chain map describes *the plan*, and the plan
is already on the snapshot.

### 4.4 The footer surface is derived from `PEACH`, and the text always names the state

§7.2/§7.3. `CHAIN_FOOTER_SURFACE` is a named constant documented relative to `PEACH`, following the
`HEADER_*_SURFACE` convention that already exists in `theme.rs`. The colour is never the only signal
(`ADR-0037`): every state in §7.3 has a sentence, and the sentence is what the tests assert.

### 4.5 The enable confirmation's body is built in `chain_view.rs`

The modal text depends on facts from the snapshot (is a primary connected? is it QUIC?) and on the
catalogue (the primary's name). `R8`/`R15`: the body is composed by the view-model from the snapshot,
with no implementation term (`chain-in`, `detour`, `dialerProxy`) in it, and the modal arm is a
presentation of that string.

## 5. Journal

- Reconnaissance: the handbook (§1, §3.4–3.5, §4.2, §5.4, §7, §8, §11, §16, §17), iterations 45/46's
  reports and working docs, `chain-spike-results-v1.md`; then every seam this iteration touches:
  `neko-domain/{chain,runtime,error,server}.rs`, `neko-control/{chain,app}.rs`,
  `neko-api/{wire,server,client}.rs`, `neko-tui/{action,input,state,render,table,modal,app}.rs`,
  `neko-runtime/src/coordinator.rs`'s `ChainSnapshot` construction.
- No new measurement is needed for this half: the API and the TUI add no wire format and no engine
  interaction. The pinned-engine gates (`just chain-spikes`) are re-run as a regression check only.
- Wrote this document; then implemented in this order:
  1. **Control.** `set_chain(enabled, expected_generation)` with the `StaleRevision` guard.
  2. **API.** `CHAIN_PATH`, `ChainAction`, the route, the handler, `Client::set_chain`, the wire tests.
  3. **View-model.** `chain_view.rs` + `theme::CHAIN_FOOTER_SURFACE`, with their unit tests.
  4. **TUI wiring.** `Action::Chain`, the binding, `input.rs`, `ModalState::Chain`, the footer, the
     button, the `m` map, the modal arm, `perform_action`, `handle_modal_key`.
  5. **`chain_slice.rs`** and the API/TUI tests.
  6. **Docs.** `ADR-0136`, `CHANGELOG`, the report.
- (journal continues as the work proceeds — see the report for the final state)

## 6. Deferred, and why (carried into the report)

* `measured_via_chain`, migration `0019`, the `· chain` marker (`CD-14`).
* M-4, M-6, M-8, M-9, M-10.
* The manual Linux scenario `S-A…S-K` and the chaos matrix.
