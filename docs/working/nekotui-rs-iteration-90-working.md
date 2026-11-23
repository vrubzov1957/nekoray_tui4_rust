# Working document: iteration 90 — the third level gets a process

> Document status: done
> Started: 2026-11-23 · Last updated: 2026-11-23
> This is the iteration's memory. After context compaction, re-read it in full and compare it with
> `git status`. It must describe the real state of the working tree, not intentions.

## 1. Task

Iteration 90 of the mega-chain track (`tmp/mega-chain-2026-11/research-report.ru.md` §7): the
compiler and the coordinator learn to run `Primary → AUX → AUXM`. Model and ports shipped in
iteration 89 (`803de24`); control, API, snapshots and TUI are iterations 91–92.

| # | Task item | Acceptance criterion (verifiable) | State | Evidence |
|---|---|---|---|---|
| 1 | `RuntimePlan.mega` | A plan carries one `SlotPlan` per third-level chain; an ordinary plan carries none | done | see §9 |
| 2 | `mega-in` in the parent AUX | The AUX config gains a loopback SOCKS inbound per child, with the session credentials, and a rule into the AUX's own outbound; its port is in `expected_listeners` | done | see §9 |
| 3 | Internal port allocation | `mega-in` ports are chosen from the `chain-in` window, never collide with a plan port or `chain-in`, and are reused across applies | done | see §9 |
| 4 | `compile_mega` | Each child gets its own config: public SOCKS listener on `308n`, proxy outbound with `detour` to a `chain-hop` aimed at the parent's `mega-in`, its own controller port | done | see §9 |
| 5 | Fail closed | No chain intent → no mega slot and no `mega-in`; a sidecar-backed exit is refused rather than dialled directly | done | see §9 |
| 6 | Third-level port assignment | A child with no port takes `mega_port(base, slot)` for the first free slot, not an AUX port | done | see §9 |
| 7 | Parent re-check after assignment | The parent check `normalize` had to defer is answered once ports exist | done | see §9 |
| 8 | Start order | Primary → AUX (with every `mega-in` bound) → each mega → TUN | done | see §9 |
| 9 | Partial failure | A failed mega slot leaves the two-level chain working, is absent from `chain.mega`, and is reported in `applied.last_error` + `slots.mega` | done | see §9 |
| 10 | Observability | `RuntimeSlot::Mega`, `SlotStates.mega`, `observed.slots`, `plan_hash`, and a journal that can hold several mega rows | done | see §9 |
| 11 | `ChainSnapshot.mega` | Filled from the applied mega slots, with both ends and both channels | done | see §9 |
| 12 | TUN on a mega port | A TUN whose target is a mega channel dials that channel; if the channel failed, the TUN is not started | done | see §9 |
| 13 | Docs and housekeeping | ADR-0240, ADR-0241, CHANGELOG, version `0.1.90`, report | done | see §9 |

## 2. Initial repository state

- Branch and commit at start: `main` at `803de24` (iteration 89 committed; not pushed).
- Uncommitted changes at start: none.
- One unrelated stash exists (`stash@{0}`, WIP on `1a98ca2`); it must not be applied or dropped.
- Iteration 89 delivered `RuntimeConnection.parent_port`, `aux()`/`mega()`/`mega_occupant`,
  `mega_key_intent`, `MegaKeyIntent`, the `base + 1000` run and `ChainSnapshot.mega`.
- `repo_recon.py` output: not re-run; the tree is the iteration-89 commit and its own report is the
  state description.

## 3. Code map

| File / module | Responsibility | What to change | What to verify |
|---|---|---|---|
| `crates/neko-runtime/src/plan.rs` | `RuntimePlan` | Add `mega: Vec<SlotPlan>` | serde default |
| `crates/neko-runtime/src/chain.rs` | pure chain JSON builders + port choices | `mega_in_inbound`, `mega_in_rule`, `choose_mega_in_ports` | unit tests |
| `crates/neko-runtime/src/singbox/compiler.rs` | config emission | `CompileInput.mega_in_ports`, `compile_aux` children, `compile_mega` | golden tests |
| `crates/neko-runtime/src/coordinator.rs` | process ownership and order | mega slots, order, partial failure, snapshot, observed, journal, hash | unit tests |
| `crates/neko-domain/src/runtime.rs` | runtime model | `RuntimeSlot::Mega`, `SlotStates.mega` | serde default |
| `crates/neko-store/migrations/0031_*.sql` | journal key | `(slot, plan_hash)`, `mega` admitted | `verify-static.py` |
| `crates/neko-store/src/{actor,migrations}.rs` | journal persistence | `mega` spelling, new key, schema 31 | store tests |
| `crates/neko-tui/src/state.rs`, `crates/neko-control/src/app.rs` | slot readiness | a `Mega` arm | no new surface |
| `crates/neko-runtime/tests/chain_golden.rs` | golden configs | mega-in, mega process, refusals, TUN | golden |

## 4. Hypotheses and checks

| # | Hypothesis about the cause | How to check | Result | Conclusion |
|---|---|---|---|---|
| H1 | The internal `mega-in` port must be stable across applies or every apply restarts the AUX and every child | Compare `SlotPlan.semantic_hash` for an unchanged plan built twice | to check | — |
| H2 | The journal's `slot` primary key cannot hold two mega rows | `0005_runtime_journal_zapret_slot.sql` | confirmed | key becomes `(slot, plan_hash)` |
| H3 | `validate_requested_ports` would call a running mega port "busy" | read the `owned` set's construction | confirmed | owned set must include running mega listeners |

## 5. Work plan

- [x] Step 1 — Working document (this file).
- [x] Step 2 — Domain: `RuntimeSlot::Mega`, `SlotStates.mega`.
- [x] Step 3 — Compiler: plan field, `mega-in`, `compile_mega`, refusals, golden tests.
- [x] Step 4 — Port allocation and the deferred parent check.
- [x] Step 5 — Coordinator: slots, order, partial failure, snapshot, observed, hash.
- [x] Step 6 — Journal schema 31 and store mapping.
- [x] Step 7 — ADR-0240, ADR-0241, CHANGELOG, version, report, verification.

## 6. Decisions, risks, must-not-break

- Decision: a third level is its **own process**, one `SlotPlan` per chain, because it may need a
  different engine and because its failure must not take the AUX down (`ADR-0240`).
- Decision: `mega-in` ports are allocated by the coordinator inside the `chain-in` window and kept
  between applies, because a changed port would restart the parent on every apply.
- Decision: a sidecar-backed exit (Xray, lx, WARP) is **refused** in this iteration rather than
  dialled directly; its sidecar needs the hop into `mega-in`, which is control's job in iteration 91.
  A direct dial would be a chain leak.
- Risk: `RuntimePlan`/`SlotPlan` are internal; the wire changes are `SlotStates.mega`,
  `RuntimeSlot::Mega` and `ChainSnapshot.mega` (already optional).
- Risk: the journal key changes; an existing database is rebuilt by migration 31 with the same rows.
- Must not break: an ordinary two-level installation renders byte-for-byte the config it did, and
  its journal rows keep their identity.
- Must not break: `chain` intent off still clears every third level (`normalize`) and no `mega-in`
  port is bound.

## 7. Open questions

- Question: may one AUX carry several mega children? → cautious option: yes in the model and the
  compiler (one `mega-in` per child); the UI may restrict it in iteration 92.
- Question: what should the mega slot's public listener bind when `share_lan` is set? → same as AUX:
  `0.0.0.0`; the internal `mega-in` is always loopback.

## 8. Verification log

| Date and time | Command | Result | Notes |
|---|---|---|---|
| 2026-11-23 | `cargo test -p neko-domain` | passed | 203 unit tests, 3 doc tests |
| 2026-11-23 | `cargo test -p neko-store` | passed | 60 unit tests, including two `mega` journal rows |
| 2026-11-23 | `cargo test -p neko-runtime --lib` | failed (pre-existing) | 525 passed, 4 failed — all `zapret::lan_relay`, `127.0.0.2` cannot be bound on this host; reproduced on the iteration-89 base |
| 2026-11-23 | `cargo test -p neko-runtime --test chain_golden` | passed | 15 tests, 5 of them new |
| 2026-11-23 | `cargo test -p neko-runtime --test chain_live s6 -- --ignored` | passed | pinned `sing-box` 1.14.4 accepts the emitted `mega-in` and child configs; misspelling refused |
| 2026-11-23 | `cargo check --workspace --all-targets` | passed | |
| 2026-11-23 | `cargo test --workspace --exclude neko-runtime` | passed | 28 test binaries, 0 failures |
| 2026-11-23 | `cargo +1.99.1 fmt --all -- --check` | passed | |
| 2026-11-23 | `cargo +1.99.1 clippy --workspace --all-targets --all-features` | passed for this change | no warning on a line added here; the pinned clippy is already red on the base (`neko-domain/src/dns.rs:527`) |
| 2026-11-23 | `python3 scripts/verify-static.py` | passed | 303 passed, 0 failed, 1 pre-existing warning |

## 9. Step log

- 2026-11-23 — Working document and design settled.
- 2026-11-23 — Domain: `RuntimeSlot::Mega`, `SlotStates.mega`; plan field `RuntimePlan.mega`.
- 2026-11-23 — Compiler: `mega-in` per child in the AUX, `compile_mega`, sidecar refusal, TUN on a
  mega channel; five golden tests.
- 2026-11-23 — Ports: `choose_mega_in_ports` with reuse and probing, four unit tests.
- 2026-11-23 — Coordinator: mega slot vector and remembered internal ports, third-level placement,
  deferred parent re-check, order Primary → AUX → mega → TUN, partial failure, snapshot, observed,
  plan hash, health poll, teardown; six unit tests.
- 2026-11-23 — Store: journal key `(slot, plan_hash)`, `mega` admitted, schema 31, one test.
- 2026-11-23 — ADR-0240, ADR-0241, CHANGELOG, version `0.1.90`, static checks, report.
