# Working document: iteration 91 — the third level gets a gesture and a snapshot

> Document status: done
> Started: 2026-11-23 · Last updated: 2026-11-23
> This is the iteration's memory. After context compaction, re-read it in full and compare it with
> `git status`. It must describe the real state of the working tree, not intentions.

## 1. Task

Iteration 91 of the mega-chain track (`tmp/mega-chain-2026-11/research-report.ru.md` §7): control,
API and snapshots for `Primary → AUX → AUXM`. Iteration 89 shipped the model and ports (commit
`803de24`), iteration 90 the compiler and coordinator (`c1fb9fe`). The TUI is iteration 92.

| # | Task item | Acceptance criterion (verifiable) | State | Evidence |
|---|---|---|---|---|
| 1 | `toggle_mega` | Add / remove / move / replace on a named parent channel and target port, from `mega_key_intent` | done | see §9 |
| 2 | Mega pre-flight | A child is judged against its **parent** by `mega_support`; an unsupported child refuses before a process is touched | done | see §9 |
| 3 | Refusals | Chain intent off, primary/aux role, missing parent, ceiling: each a named error with a sentence | done | see §9 |
| 4 | AUX replacement preview | Replacing an AUX that carries children is visible before the act, and the children survive on the same port | done | see §9 |
| 5 | Chain off | Turning the mode off removes the third level (no direct listener) | done | see §9 |
| 6 | TUN and system proxy on a third level | `shift+t` / `shift+o` on a third-level row target its channel | done | see §9 |
| 7 | API | `MegaAction`, `MEGA_PATH`, server route, client method, parity test | done | see §9 |
| 8 | Layer schema 3 | `mega` members with parent and own slot; integrity `I-9…I-11`; older rows still read | done | see §9 |
| 9 | Capture | A live third level is captured with both slots | done | see §9 |
| 10 | Restore | Mega restored after AUX, in plan order, with skip reasons; gate closed → skipped | done | see §9 |
| 11 | Docs and housekeeping | ADR-0242, CHANGELOG, version `0.1.91`, report, static checks | done | see §9 |

## 2. Initial repository state

- Branch and commit at start: `main` at `c1fb9fe` (iteration 90 committed; not pushed).
- Uncommitted changes at start: none.
- One unrelated stash exists (`stash@{0}`, WIP on `1a98ca2`); it must not be applied or dropped.
- Iterations 89–90 delivered the model (`parent_port`, `mega_key_intent`, `mega_support`), the
  port run (`base + 1000`), the compiler (`mega-in`, `compile_mega`) and the coordinator (order,
  partial failure, `ChainSnapshot.mega`, journal).

## 3. Code map

| File / module | Responsibility | What to change | What to verify |
|---|---|---|---|
| `crates/neko-domain/src/chain.rs` | policy table | `mega_support_for(ProtocolKind, ProtocolKind)` | unit tests |
| `crates/neko-domain/src/layer.rs` | snapshot shape and policy | schema 3, `LayerMegaMember`, integrity, `plan_restore`, skip reasons | unit tests |
| `crates/neko-control/src/app.rs` | the gestures | `toggle_mega`, `mega_children_of`, pre-flight | unit tests |
| `crates/neko-control/src/chain.rs` | pre-flight policy | `check_mega_members`, texts | unit tests |
| `crates/neko-control/src/layer.rs` | capture and restore | capture `mega`, `build_target` from it | unit tests |
| `crates/neko-api/src/{wire,server,client}.rs` | wire | `MegaAction`, `MEGA_PATH`, route, client | parity |
| `scripts/verify-static.py` | invariants | layer schema, route | run |

## 4. Hypotheses and checks

| # | Hypothesis about the cause | How to check | Result | Conclusion |
|---|---|---|---|---|
| H1 | A third-level member's public port is outside the AUX block, so `slot_for` cannot record it | read `slot_of_port` | confirmed | the layer needs its own mega slot run |
| H2 | `tun_aux_connection` already admits a third level | read `runtime.rs` | confirmed | `shift+t` works unchanged; a test pins it |
| H3 | `connections_after_chain_off` keeps only the Primary | read `chain.rs` control | confirmed | chain off drops the third level by construction |

## 5. Work plan

- [x] Step 1 — Working document (this file).
- [x] Step 2 — Domain policy: `mega_support_for`.
- [x] Step 3 — Control: `toggle_mega`, pre-flight, previews.
- [x] Step 4 — API: action, path, route, client.
- [x] Step 5 — Layer schema 3: shape, integrity, policy.
- [x] Step 6 — Control layer: capture and restore.
- [x] Step 7 — ADR-0242, CHANGELOG, version, report, verification.

## 6. Decisions, risks, must-not-break

- Decision: `toggle_mega` takes the parent's **public AUX port** and the target **mega port**, both
  explicit. The caller (`shift+3`) names the slot; the coordinator never guesses it for a gesture.
- Decision: the child is judged against its **immediate parent** (`mega_support`), not the Primary.
- Decision: replacing an AUX keeps its children, because they enter by port (`ADR-0237`); the
  control layer exposes the fact so the TUI can warn, and never dismantles a chain to free a row.
- Risk: the layer wire changes (`mega`, schema 3). Older rows deserialise with `mega: []`; a newer
  row is refused by the store, unchanged.
- Must not break: an ordinary layer keeps its exact JSON shape (`#[serde(default,
  skip_serializing_if = "Vec::is_empty")]`) and restores byte-for-byte as before.
- Must not break: chain off still leaves no third-level listener.

## 7. Open questions

- Question: may a third-level member be captured when its parent is not? → No: a chain with no entry
  is not restorable, so the child is skipped with `MegaParentGone`.
- Question: does the snapshot store the internal `mega-in` port? → No. It is the coordinator's, and
  a restore rebuilds it.

## 8. Verification log

| Date and time | Command | Result | Notes |
|---|---|---|---|
| 2026-11-23 | `cargo test -p neko-domain` | passed | 215 unit tests, 3 doc tests |
| 2026-11-23 | `cargo test -p neko-store` | passed | 60 unit tests, including the schema-3 layer round trip |
| 2026-11-23 | `cargo test -p neko-api` | passed | wire and client parity, including `MEGA_PATH` |
| 2026-11-23 | `cargo test -p neko-control --lib` | passed | 202 unit tests; layer builders, the third-level run and the policy |
| 2026-11-23 | `cargo test -p neko-control --test chain_slice` | passed | the mega key refuses without an applied chain |
| 2026-11-23 | `cargo test --workspace --exclude neko-runtime` | passed | 28 test binaries, 0 failures |
| 2026-11-23 | `cargo test -p neko-runtime --test chain_golden` | passed | 15 tests (the compiler is unchanged) |
| 2026-11-23 | `cargo +1.99.1 fmt --all -- --check` | passed | |
| 2026-11-23 | `cargo +1.99.1 clippy -p … --all-targets` | passed for this change | no warning on a line added here |
| 2026-11-23 | `python3 scripts/verify-static.py` | passed | 305 passed, 0 failed, 1 pre-existing warning |

## 9. Step log

- 2026-11-23 — Working document and design settled.
- 2026-11-23 — Domain: `mega_support_for`, `mega_children`, `first_free_mega_port`,
  `ErrorCode::MegaMatchesAux`; layer schema 3 (`LayerMegaMember`, `tun_mega_slot`, `I-8…I-10`,
  `Skipped::Mega`, `MegaParentGone`, `WarnedMegaNode`); 12 unit tests.
- 2026-11-23 — Control: `toggle_mega`, `check_mega_members`, `mega_warning`, capture of the third
  level and both TUN runs, restore after the AUX with a post-apply skip; 4 unit tests, 2 slice tests.
- 2026-11-23 — API: `MegaAction`, `MEGA_PATH`, route, client, parity and round-trip tests.
- 2026-11-23 — ADR-0242, CHANGELOG, version `0.1.91`, static checks, report.
