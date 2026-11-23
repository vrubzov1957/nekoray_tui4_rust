# Iteration 89 report: the model can hold a third chain level

**Project:** NekoTUI Rust · **Date:** 2026-11-23 · **Version:** 0.1.89 · **Working document:**
`docs/working/nekotui-rs-iteration-89-working.md`

## Status

**SUCCESS**

Iteration 89's scope — the domain model and the third-level port run — is complete and verified by
unit, property and static checks. Compiler, coordinator, control gesture, snapshots and TUI are
deliberately outside this iteration; they are iterations 90–92 of the plan in
`tmp/mega-chain-2026-11/research-report.ru.md`.

## What was done

1. **Third-level port run** — **done**. `MEGA_PORT_OFFSET = 1000`, so the run is `base + 1000`;
   the default base `2080` gives `3080` (reserved) and channels `3081…3095`. Moving
   `NEKOTUI_BASE_PORT` moves the run (`3055` → `4056…4070`). Evidence:
   `crates/neko-domain/src/ports.rs::{mega_base, mega_port, mega_range, is_mega_port}` and
   `ports::mega_port_tests::{the_mega_block_follows_the_base, moving_the_base_moves_the_mega_block}`.
2. **Every owner kept apart** — **done**. Property tests sweep every accepted base: no third-level
   channel is a Primary/AUX port or the TUN bridge; `is_chain_port` excludes the run; the run is
   excluded from the `chain-in` window when it lands inside it. Evidence:
   `the_mega_block_never_shares_a_port_with_another_owner`,
   `the_third_level_run_is_excluded_from_the_chain_window`,
   `the_tun_bridge_steps_over_a_third_level_run_that_holds_it`.
3. **`MAX_BASE_PORT` accounts for the run** — **done**. The ceiling is the base whose last
   third-level channel is `u16::MAX` (`64520`); `parse_base_port` refuses above it.
4. **Third-level member in the plan** — **done**. `RuntimeConnection.parent_port: Option<u16>` names
   the **public** AUX port, is optional in serde, and an ordinary plan serialises without the key.
   Evidence: `an_older_connection_reads_without_a_parent`,
   `an_ordinary_plan_does_not_grow_a_parent_key`.
5. **Role queries** — **done**. `aux()` stops at the second level, `mega()` returns third-level
   members, `mega_occupant(port)` returns the chain on a channel, and the TUN target accepts a
   third-level port. Evidence: `the_role_iterators_stop_at_their_own_level`,
   `the_occupant_of_a_mega_port_is_the_member_that_owns_it`,
   `a_tun_can_exit_through_a_third_level_port`.
6. **Normalisation** — **done**. Depth is exactly two, one server holds one role, a parent must be a
   first-level AUX, and the AUX and mega ceilings are 15 each. A parent whose port is not assigned
   yet is deferred rather than rejected. Evidence: `the_chain_is_a_tree_of_depth_two`,
   `a_server_cannot_hold_two_roles`, `the_mega_ceiling_is_the_mega_block`,
   `a_third_level_may_name_a_parent_whose_port_is_not_assigned_yet`.
7. **Fail closed** — **done**. `chain == None` drops every `parent_port` entry, so a restart without
   a session cannot start a third level as a direct listener. Evidence:
   `a_third_level_is_dropped_when_chain_intent_is_absent`; `scripts/verify-static.py`
   (`chain: a plan without chain intent keeps no third level`).
8. **Key intents** — **done**. `mega_key_intent(parent_port, target_port, server)` answers `Add`,
   `Remove`, `Move`, `Replace`, `RefusePrimaryRole`, `RefuseAuxRole`, `RefuseParentMissing`; the AUX
   key refuses a third-level row with `ServerHoldsMegaRole`. Evidence:
   `the_mega_key_has_the_four_gestures`, `a_move_onto_an_occupied_port_reports_both_facts`,
   `the_aux_key_refuses_a_third_level_member`.
9. **Chain snapshot** — **done**. `ChainSnapshot.members` is now `Vec<ChainMember { server, port }>`
   and `mega: Vec<ChainMegaMember>` carries both ends and both channels; the field is
   `#[serde(default)]`. Evidence: `chain.rs` tests
   (`a_second_level_member_carries_its_channel_port`, `a_third_level_member_carries_both_channels`,
   `a_snapshot_without_a_third_level_reads_as_none`); the coordinator fills the AUX port.
10. **Support table** — **done**. `mega_support(child, parent)` reads the one protocol table with the
    immediate upstream, so a QUIC exit over a QUIC transit AUX is `QuicOverQuic` even when the
    Primary is TCP. Evidence: `a_third_level_is_judged_against_its_immediate_parent`.
11. **Docs and housekeeping** — **done**. ADR-0237…0239, CHANGELOG entry, version `0.1.89`, working
    document, static checks, research report updated to the settled `base + 1000` rule.

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-domain/src/ports.rs` | modified | Third-level run (`base + 1000`), predicates, `MAX_BASE_PORT`, TUN-bridge exception, 8 tests |
| `crates/neko-domain/src/runtime.rs` | modified | `parent_port`, `aux()`/`mega()`/`mega_occupant`, `normalize` invariants, `MegaKeyIntent`, 16 tests |
| `crates/neko-domain/src/chain.rs` | modified | `ChainMember`, `ChainMegaMember`, `ChainSnapshot.mega`, `mega_support`, tests |
| `crates/neko-domain/src/error.rs` | modified | `ErrorCode::ServerHoldsMegaRole` |
| `crates/neko-runtime/src/coordinator.rs` | modified | Snapshot fills `ChainMember { server, port }`; `mega` stays empty until iteration 90 |
| `crates/neko-runtime/src/zapret/exit.rs` | modified | Pool-span test follows the new derived ceiling |
| `crates/neko-control/src/app.rs` | modified | `+` on a third-level row refuses; the new intent arm |
| `crates/neko-control/src/{chain,layer,zapret}.rs` | modified | `parent_port: None` in plan literals |
| `crates/neko-runtime/{tests/chain_golden.rs,src/singbox/compiler.rs}` | modified | `parent_port: None` in fixtures |
| `crates/neko-tui/src/{app,chain_view,state,render,modal/mod,reducer}.rs` | modified | Read `ChainMember`; no new surface |
| `scripts/verify-static.py` | modified | Fail-closed and optional-`mega` checks |
| `Cargo.toml`, `Cargo.lock` | modified | Version `0.1.89` |
| `CHANGELOG.md` | modified | Iteration 89 entry |
| `docs/adr/ADR-0237-…`, `ADR-0238-…`, `ADR-0239-…` | new | Model/fail-closed, port run, four gestures |
| `docs/working/nekotui-rs-iteration-89-working.md` | new | Iteration memory |

## Key decisions

- The third level is a member with `parent_port`, a **public AUX port**, and fails closed without
  chain intent — ADR-0237: `docs/adr/ADR-0237-a-third-chain-level-is-a-member-with-a-parent-channel.md`.
- The third-level run is derived as `base + 1000`, not a fixed 3080 — ADR-0238:
  `docs/adr/ADR-0238-the-third-level-port-run-follows-the-base.md`.
- The mega key has four gestures and an occupied channel is rebuilt — ADR-0239:
  `docs/adr/ADR-0239-the-mega-key-has-four-gestures.md`.
- Deviation from the research proposal: the run follows the base by a constant offset instead of
  shifting above the AUX block on collision. The maintainer settled the rule during the iteration;
  the research report was updated to match.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo test -p neko-domain` | passed | 201 unit tests, 3 doc tests, 0 failures |
| `cargo check --workspace --all-targets` | passed | after adding `parent_port` to every plan literal |
| `cargo test --workspace --exclude neko-runtime` | passed | 26 test binaries, 0 failures |
| `cargo test -p neko-runtime --lib` | failed | 515 passed, 4 failed — all `zapret::lan_relay`; `127.0.0.2` cannot be bound on this macOS host. **Pre-existing**, reproduced on a clean worktree at `d4a0c44` (5 passed, 4 failed). |
| `cargo +1.99.1 fmt --all -- --check` | passed | pinned toolchain from `rust-toolchain.toml` |
| `cargo +1.99.1 clippy --workspace --all-targets --all-features` | passed for this change | No warning is on a line added here. The pinned clippy already reports many pre-existing warnings; `-D warnings` is red on the base commit (`neko-domain/src/dns.rs:527`, `assert_is_empty`), verified in a baseline worktree. |
| `python3 scripts/verify-static.py` | passed | 299 passed, 0 failed, 1 pre-existing warning (build caches) |

**Pre-existing errors** (verified on the base commit `d4a0c44`):

- `zapret::lan_relay` — four tests fail because `127.0.0.2` is not a bindable loopback alias on this
  host (`Can't assign requested address`, os error 49). No source change in this iteration touches
  `lan_relay`.
- `cargo clippy … -D warnings` — the pinned 1.99.1 clippy flags pre-existing code (for example
  `assert_is_empty` in `neko-domain/src/dns.rs`), so the gate cannot be green on the base commit in
  this environment. This iteration's new lines produce no warning.

**Fixed errors and their regression tests:**

- `neko-runtime`'s pool-span test asserted the last AUX port of `MAX_BASE_PORT` was `u16::MAX`; the
  third-level run is now the highest run, so the assertion moved to `last_mega_port`. The test is
  `zapret::exit::tests::the_pool_span_is_the_aux_block_and_has_no_base_of_its_own`
  (`crates/neko-runtime/src/zapret/exit.rs`), and it failed before the update.

## Commands

```bash
# build and unit tests
cargo check --workspace --all-targets
cargo test -p neko-domain
cargo test --workspace --exclude neko-runtime

# pinned toolchain (the repository's rust-toolchain.toml)
cargo +1.99.1 fmt --all -- --check
cargo +1.99.1 clippy --workspace --all-targets --all-features

# source invariants
python3 scripts/verify-static.py
```

**Manual verification:** none for this iteration. There is no user-visible surface yet — the gesture
and the badge are iteration 92 — so the model is covered by the unit and property tests above. Live
verification of the third-level process is scheduled for iteration 90 and the TUI for 92.

## Not done and limitations

none

## Notes for the next iteration

No item of iteration 89 is undone. The following work is **outside its scope by the plan** and is
listed here so the next executor knows where the model stops:

| Item | Planned iteration | Evidence |
|---|---|---|
| Third-level process, compiler configs, coordinator order | 90 | `tmp/mega-chain-2026-11/research-report.ru.md` §7 |
| Control gesture, API, snapshots | 91 | same |
| TUI badge, `shift+m`, five-node map, help | 92 | same |
| Live runtime check of a real three-node path | 90, then 92 | model only in this iteration |

- Iteration 90 starts from `RuntimePlan.mega`, `compile_mega`, a password-authenticated `mega-in`
  (Xray requires password auth; measured `no matching auth method` with `noauth`), and the
  Primary → AUX → mega → TUN order. `ADR-0240` is the separate-process/start-order contract.
- The `ChainSnapshot.members` wire shape changed from a server id to `{server, port}`. The daemon and
  the TUI ship together and the snapshot is not persisted, but an older daemon talking to a newer TUI
  would not deserialise. If that combination must be supported, a compatibility reader is needed.
- `MAX_BASE_PORT` fell from `65520` to `64520`. The refusal names the ceiling; no existing test or
  configuration uses a base above it.
- `normalize` defers the parent check when an AUX has no port yet. `apply` must re-ask it after
  `assign_missing_ports`, or a removed AUX can leave a child pointing at a dead port in iteration 90.
- `assign_missing_ports` still walks every non-Primary connection, so it would place a third-level
  member on an AUX-range port. Nothing creates such a member in this iteration, but iteration 90 must
  split that loop and take `mega_port(base, slot)` for `parent_port` members.
- `mega_key_intent` answers `Move` for an exit under another parent and `mega_occupant` answers the
  displaced chain; iteration 91 must compose one confirmation rather than two.
