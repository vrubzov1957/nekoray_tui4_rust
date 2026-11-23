# Working document: iteration 89 — the model can hold a third chain level

> Document status: done
> Started: 2026-11-23 · Last updated: 2026-11-23
> This is the iteration's memory. After context compaction, re-read it in full and compare it with
> `git status`. It must describe the real state of the working tree, not intentions.

## 1. Task

Iteration 89 is the first of the four iterations proposed in
`tmp/mega-chain-2026-11/research-report.ru.md` (§7). Its scope is **model and ports only**: the
domain types must be able to describe `Primary → AUX → AUXM` and the port block must own the third
level's numbers. No process, compiler, control gesture or TUI surface is added here; those are
iterations 90–92.

| # | Item | Acceptance criterion (verifiable) | State | Evidence |
|---|---|---|---|---|
| 1 | Mega port block | `MEGA_PORT_OFFSET = 1000`, `MEGA_BASE_PORT = 3080` for the default base, channels `3081…=+15`, `mega_base`, `mega_port`, `mega_range`, `is_mega_port` exist; slot 0 is reserved and not a channel | done | `ports.rs::mega_port_tests` |
| 2 | Block never collides | For **every** accepted base the mega run intersects neither the Primary/AUX block nor the TUN bridge; `is_chain_port` excludes it | done | property tests, including `base = 19500` inside the chain window and `base = 1200` on `2208` |
| 3 | Run follows the base | `mega_base(base) = base + 1000`; moving `NEKOTUI_BASE_PORT` moves the run (3055 → 4056…4070) | done | `moving_the_base_moves_the_mega_block` |
| 4 | Third-level member in the plan | `RuntimeConnection.parent_port: Option<u16>` names the AUX channel; old JSON without it deserialises to `None` and serialises unchanged | done | `an_older_connection_reads_without_a_parent`, `an_ordinary_plan_does_not_grow_a_parent_key` |
| 5 | Role queries | `aux()` returns first-level channels only; `mega()` returns third-level members; `tun_aux_target`/`tun_aux_connection` answer for a mega port | done | `the_role_iterators_stop_at_their_own_level`, `a_tun_can_exit_through_a_third_level_port` |
| 6 | Normalisation | depth is exactly 2, a member holds one role, parent must be a first-level AUX, AUX ≤ 15, mega ≤ 15 | done | `the_chain_is_a_tree_of_depth_two`, `a_server_cannot_hold_two_roles`, `the_mega_ceiling_is_the_mega_block` |
| 7 | Fail closed | `chain == None` drops every `parent_port` entry, so a restart without a chain session cannot resurrect a third level as a direct listener | done | `a_third_level_is_dropped_when_chain_intent_is_absent`, static check |
| 8 | Key intents | `aux_key_intent` refuses a third-level member; `mega_key_intent(parent_port, target_port, server)` is total over add/remove/move/replace and the role refusals | done | `the_mega_key_has_the_four_gestures`, `a_move_onto_an_occupied_port_reports_both_facts` |
| 9 | Chain snapshot | `ChainSnapshot.members` carries the channel port; `ChainSnapshot.mega` lists third-level members with parent server/port and exit port | done | `chain.rs` tests; coordinator fills `members` |
| 10 | Support table | A third-level node is judged against its **immediate parent**, not the Primary (`QuicOverQuic` over a QUIC AUX even when the Primary is TCP) | done | `a_third_level_is_judged_against_its_immediate_parent` |
| 11 | Static shape check | `scripts/verify-static.py` knows the new invariants it can see in source (no third level without intent, optional `mega`) | done | `python3 scripts/verify-static.py` |
| 12 | Version and docs | Workspace version `0.1.89`, CHANGELOG entry, ADR-0237…0239, working document and report | done | `Cargo.toml`, `CHANGELOG.md`, `docs/adr/` |

## 2. Initial repository state

- Branch `main`, `HEAD` `d4a0c44` (`feat: a chained result ends with ⇉, and the version catches up to
  0.1.88`), working tree clean, `main` synced with `origin/main`.
- **One stash exists** (`stash@{0}`, WIP on an old commit `1a98ca2` touching `neko-tui` files and
  `verify-static.py`). It is not this iteration's work and must not be applied or dropped.
- Iteration 88 shipped the importer/engine routing work (`6da34f2`, `d77daeb`, `d4a0c44`).
- Research artifacts for this feature are under `tmp/mega-chain-2026-11/` and are gitignored.
- Workspace version is `0.1.88`; this iteration moves it to `0.1.89`.

## 3. Code map

| File / module | Responsibility | What to change | What to verify |
|---|---|---|---|
| `crates/neko-domain/src/ports.rs` | The one distribution port block and everything derived from it | Add the mega block, the shift rule, collision predicates and tests | Every accepted base; boundary bases 3064/3065/3095/3096 |
| `crates/neko-domain/src/runtime.rs` | `RuntimeConnection`, `DesiredRuntime::normalize`, role helpers | `parent_port`, `mega()`, `aux()` narrowed, `mega_key_intent`, normalisation and fail-closed | Unit tests in the module; whole-workspace compile |
| `crates/neko-domain/src/chain.rs` | Chain snapshot and the one support table | `ChainMember`, `ChainMegaMember`, `ChainSnapshot.mega`, `mega_support` | Snapshot round trip; QUIC child over QUIC parent |
| `crates/neko-runtime/src/coordinator.rs` | Builds `ChainSnapshot` from the applied plan | Fill `members` with the channel port; `mega` stays empty until iteration 90 | Compile; existing coordinator tests |
| `crates/neko-tui/src/{chain_view,state,render,modal,app,reducer}.rs` | Read the snapshot | Mechanical adaptation to `ChainMember` | Existing TUI tests |
| `crates/neko-control/src/{app,layer,chain}.rs` | Build/consume plans | Adapt `RuntimeConnection` literals; no new gesture | Existing control tests |
| `scripts/verify-static.py` | Source-level invariants | Add the fail-closed check it can see | Script runs green |

## 4. Hypotheses and checks

| # | Hypothesis about the cause | How to check | Result | Conclusion |
|---|---|---|---|---|
| H1 | `ChainSnapshot.members: Vec<ServerId>` has no port, so the `m` map cannot print the channel port the user asked for | Read `chain_view.rs::ChainMap::of` and the coordinator's snapshot construction | confirmed | Change the member type now, while it is a model change, and adapt all readers in the same iteration |
| H2 | `DesiredRuntime::normalize` currently counts every non-Primary as AUX, so a third level would be counted twice and checked against the wrong ceiling | Read `normalize`'s `aux_count` | confirmed | Split `aux()` and add a separate mega ceiling |
| H3 | `chain` is `#[serde(skip)]`, so a restored `desired_json` has `chain = None` while its connections may still name a parent | Read `DesiredRuntime::chain` and `normalize` | confirmed | Drop `parent_port` in `normalize` when `chain` is `None` |
| H4 | Port assignment runs **after** `normalize`, so a parent AUX may legitimately have no `socks_port` when `normalize` asks whether the parent exists | Read `coordinator.rs::apply` order | confirmed | Accept a parent that is a first-level AUX with an unassigned port; refuse only when every AUX has a port and none matches |
| H5 | `sing-box check` does not detect `detour` cycles, so depth must be a model invariant | Research report §1.7 and §3.8 | confirmed in research | Enforce depth 2 in `normalize` and test it |

## 5. Work plan

- [x] Step 1 — Working document and recon (this file).
- [x] Step 2 — `ports.rs`: `base + 1000` run, predicates, collision tests, `MAX_BASE_PORT`, TUN bridge.
- [x] Step 3 — `runtime.rs`: `parent_port`, role queries, `normalize`, key intents, tests.
- [x] Step 4 — `chain.rs`: member types, `mega` snapshot field, `mega_support`, tests.
- [x] Step 5 — Adapt every reader to `ChainMember`; coordinator fills the port.
- [x] Step 6 — `scripts/verify-static.py` and static run.
- [x] Step 7 — `cargo fmt`, `cargo clippy`, `cargo test` (workspace), report.

## 6. Decisions, risks, must-not-break

- **Decision:** the third level is modelled by `parent_port` (the AUX channel's public SOCKS port),
  not by `ServerId`. Replacing the server on that port rebuilds the third level without rewriting the
  plan, which is the gesture the maintainer described (`shift+1` on another row). `ADR-0237`.
- **Decision:** the mega block is derived as `base + 1000`, not configurable. The default
  installation gets 3080 and channels 3081…3095; moving `NEKOTUI_BASE_PORT` moves the run. There is
  no `NEKOTUI_MEGA_BASE_PORT`. `ADR-0238`.
- **Decision:** the mega key has four gestures — add, remove, move, replace — and an occupied channel
  is rebuilt with the row under the cursor. A move that also lands on an occupied channel is answered
  by `Move` plus `mega_occupant`, so control asks one combined confirmation. `ADR-0239`.
- **Decision:** the snapshot's `members` gains the channel port in this iteration, because the port is
  the identity the `m` map and the future mega badge print. Readers are adapted in the same change so
  every iteration boundary still builds.
- **Decision:** `normalize` refuses a plan where a server holds two roles. Until now the model relied
  on the key handlers; the third level makes a duplicate server a real WARP-sidecar conflict.
- **Risk:** `ChainSnapshot` is part of the daemon/TUI wire. Adding fields is forward-compatible
  (`#[serde(default)]`); changing `members`' element type is not. The daemon and the TUI are shipped
  together, and the research report accepts this. Recorded in `ADR-0237`.
- **Risk:** enforcing role uniqueness in `normalize` can turn a previously accepted hand-edited
  `desired_json` into an error. The failure is explicit and fails closed, which is the chain track's
  rule (`R2`).
- **Risk:** `MAX_BASE_PORT` falls from 65520 to 64520 so the third-level run fits. A base above it is
  refused with a message naming the derived ports. `ADR-0238` records the trade.
- **Must not break:** an ordinary two-level chain (no `parent_port` anywhere) must serialise, restore,
  compile and paint exactly as it does today. The existing chain tests are the guard.
- **Must not break:** `tun_aux_port` remains a port, so a TUN attached to an AUX keeps working; a
  third-level port is now an admissible value for the same reason (`ADR-0169`).
- **Must not break:** the `chain` session is still `#[serde(skip)]` and its password never reaches a
  snapshot or a log (`R11`, `CD-01`).

## 7. Open questions

- **Question:** should `mega_key_intent` answer *move* when the exit node is already a child of another
  parent, or should control refuse? → **settled by the maintainer:** a `shift+<n>` in management mode
  behaves like the AUX key for the exit row. The model returns `Remove { index }` when the row is
  already this parent's child on that port, `Move { index }` when it is a child on another port or
  parent, and `Replace { index }` when the **target port** is occupied by another server — the chain
  there is rebuilt with the row under the cursor. Control composes the confirmation in iteration 91.
- **Question:** what if a move also lands on an occupied port? → **settled by the maintainer:** the
  exit row may already be a third-level member **through another AUX**, while the target port holds
  yet another chain. `shift+<n>` then rebuilds both ends at once: the exit leaves its old parent and
  the chain on the target port is rebuilt with it, under the AUX being managed. The model exposes the
  two facts separately (`Move { index }` for the exit's own entry and `mega_occupant(target_port)`
  for the displaced chain), and control asks one combined confirmation in iteration 91. No gesture
  displaces an occupant silently.
- **Question:** should `+` on a third-level row remove it? → settled: no. It refuses with
  `ServerHoldsMegaRole`; the mega key owns that chain (`ADR-0239`).
- **Question:** how many third levels may one AUX carry? → cautious option: the block allows any
  distribution, and `normalize` enforces the total ceiling of 15; the UI may still restrict to one per
  AUX in iteration 92 if the maintainer prefers.
- **Question:** should an unpinned AUX (no slot number) be allowed as a parent? → cautious option: yes
  in the model, because `parent_port` is a port and does not need a slot; the snapshot layer will
  restore only pinned parents (iteration 91).

## 8. Verification log

| Date and time | Command | Result | Notes |
|---|---|---|---|
| 2026-11-23 | `python3 …/scripts/repo_recon.py .` | passed | stack, git state and docs inventoried |
| 2026-11-23 | `cargo test -p neko-domain` | passed | 201 unit tests + 3 doc tests |
| 2026-11-23 | `cargo check --workspace --all-targets` | passed | after adapting every `RuntimeConnection` literal |
| 2026-11-23 | `cargo test --workspace --exclude neko-runtime` | passed | 26 test binaries, 0 failures |
| 2026-11-23 | `cargo test -p neko-runtime --lib` | failed | 515 passed, **4 failed** — all `zapret::lan_relay`, `127.0.0.2` cannot be bound on this macOS host. **Pre-existing:** reproduced on a clean worktree at `d4a0c44` (`cargo test -p neko-runtime zapret::lan_relay` → 5 passed, 4 failed). |
| 2026-11-23 | `cargo test -p neko-runtime zapret::exit::tests::the_pool_span…` | passed | after updating the test to the new ceiling |
| 2026-11-23 | `python3 scripts/verify-static.py` | passed | 299 passed, 0 failed, 1 warning (build caches) |
| 2026-11-23 | `cargo +1.99.1 fmt --all -- --check` | passed | pinned toolchain from `rust-toolchain.toml` |
| 2026-11-23 | `cargo +1.99.1 clippy --workspace --all-targets --all-features` | passed for this change | the pinned clippy reports pre-existing warnings in `coordinator.rs`, `render.rs`, `reducer.rs`, `compiler.rs`, `zapret/exit.rs`, `chain_golden.rs` and many crates; **none** are on a line added by this iteration. `-D warnings` on the whole workspace is red on the base commit (e.g. `assert_is_empty` in `dns.rs`), so the run is recorded as warnings, not as a clean gate. |

## 9. Step log

- 2026-11-23 — Recon and working document.
- 2026-11-23 — Port block: `base + 1000`, reserved base, collision properties, TUN bridge exception,
  `MAX_BASE_PORT`; 8 tests.
- 2026-11-23 — Runtime model: `parent_port`, `aux()`/`mega()`/`mega_occupant`, `normalize`
  (fail-closed, depth 2, one role, two ceilings, deferred parent), `MegaKeyIntent`, `RefuseMegaRole`,
  16 tests.
- 2026-11-23 — Chain snapshot: `ChainMember`, `ChainMegaMember`, `mega`, `mega_support`; every reader
  adapted; coordinator fills the channel port.
- 2026-11-23 — Static checks, ADR-0237…0239, CHANGELOG, version `0.1.89`; research report updated to
  the settled `base + 1000` rule.
- 2026-11-23 — Verification and iteration report. Next: iteration 90 (compiler and coordinator).
