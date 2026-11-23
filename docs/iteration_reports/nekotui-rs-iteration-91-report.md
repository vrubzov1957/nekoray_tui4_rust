# Iteration 91 report: the third level gets a gesture and a snapshot

**Project:** NekoTUI Rust · **Date:** 2026-11-23 · **Version:** 0.1.91 · **Working document:**
`docs/working/nekotui-rs-iteration-91-working.md`

## Status

**PARTIAL**

`Primary → AUX → AUXM` can now be created, removed, moved and rebuilt through one daemon gesture, and
a saved snapshot carries the chain and restores it in order. The TUI screen and the `shift+m` mode are
iteration 92 by the plan in `tmp/mega-chain-2026-11/research-report.ru.md`; this iteration gives that
screen a service, an API route and a layer to read.

**What is missing from the research report's iteration 91** is the sidecar-backed third level (Xray,
`sing-box-lx`, WARP). Its sidecar must dial the parent's internal `mega-in` port, which the coordinator
allocates during `apply`; handing that port to a process that must start before the apply needs a
pre-apply allocation or a new coordinator command. The compiler therefore still refuses such a child,
which is the safe state. It is described under "Not done and limitations".

## What was done

1. **`toggle_mega`** — **done**. `AppService::toggle_mega(server_id, parent_port, target_port)` asks
   `DesiredRuntime::mega_key_intent` and performs add, remove, move or rebuild. Evidence:
   `crates/neko-control/src/app.rs`; `a_mega_key_without_an_applied_chain_is_refused`.
2. **Mega pre-flight** — **done**. `check_mega_members` and `mega_warning` judge the child against its
   **immediate parent** through `mega_support`; `mega_support_for` is the protocol-only entry point the
   snapshot layer uses. Evidence: `crates/neko-control/src/chain.rs`,
   `crates/neko-domain/src/chain.rs::mega_support_for`; `a_third_level_is_judged_against_its_parent`,
   `a_quic_child_over_a_quic_parent_is_warned`.
3. **Refusals** — **done**. Chain not applied → `ChainRequiresPrimary` naming `shift+c`; Primary row →
   `AuxMatchesPrimary`; AUX row → the new `MegaMatchesAux`; missing parent → `InvalidArgument`;
   ceiling → `ConnectionLimit`. Evidence: the same three tests and
   `a_plan_without_an_applied_chain_still_refuses_a_mega_key`.
4. **AUX replacement preview** — **done**. `DesiredRuntime::mega_children(port)` names the children a
   replacement keeps, and nothing in the pinned AUX path touches them: the port is the identity, so
   the chain is rebuilt against the new node. The replacement itself re-runs `mega_support` for every
   child against the incoming node, so a QUIC pair that cannot stack is refused there too. Evidence:
   `the_children_of_a_channel_are_named_by_its_port`, the pinned branch of `toggle_aux_locked`.
5. **Chain off** — **done**. `connections_after_chain_off` keeps only the Primary, so the third level
   goes with the mode and no direct listener remains (`normalize` would drop it anyway). Evidence:
   `chain_off_releases_the_third_level`.
6. **TUN and system proxy on a third level** — **done**. `tun_aux_connection` already admits every
   non-Primary connection by port, so `shift+t`/`shift+o` need no new mechanism; the snapshot side
   records `tun_mega_slot`. Evidence: `runtime.rs`, `a_tun_can_ride_a_third_level_channel`.
7. **API** — **done**. `MegaAction`, `MEGA_PATH = /v1/runtime/mega`, the server route, the client
   method and two tests. Evidence: `crates/neko-api/src/{wire,server,client}.rs`;
   `the_mega_request_round_trips`, `client_parity_mega`.
8. **Layer schema 3** — **done**. `RuntimeLayer.mega: Vec<LayerMegaMember>` (parent slot and own slot),
   `tun_mega_slot`, `I-8` extended and `I-9`/`I-10` added; a version 1 or 2 row reads with no third
   level. Evidence: `crates/neko-domain/src/layer.rs`;
   `a_third_level_is_planned_after_its_aux`, `a_third_level_without_the_chain_is_a_corrupt_layer`,
   `a_third_level_must_enter_through_one_of_its_own_aux_slots`, `an_older_layer_reads_with_no_third_level`.
9. **Capture** — **done**. A live third level is captured with both slots; the TUN run is captured in
   its own field. Evidence: `crates/neko-control/src/layer.rs::build_layer`;
   `the_third_level_slot_comes_from_its_own_run`,
   `a_third_level_tun_target_comes_back_from_its_port`.
10. **Restore** — **done**. The child is planned after the AUX set, built with
    `parent_port = aux_port(base, parent_slot)` and `socks_port = mega_port(base, slot)`, and skipped
    with a reason when its parent, server, port or protocol cannot serve it; a child the coordinator
    could not start becomes `Skipped::Mega { StartFailed }`, not a rollback. Evidence:
    `build_target`, `plan_restore`, `begin_restore`;
    `a_third_level_target_carries_its_parent_and_its_own_channel`,
    `a_third_level_whose_parent_was_skipped_is_skipped`,
    `a_third_level_under_a_closed_chain_gate_names_the_chain`,
    `a_third_level_on_a_busy_port_is_skipped`.
11. **Docs and housekeeping** — **done**. `ADR-0242`, CHANGELOG, version `0.1.91`, working document,
    two static checks, research report updated.

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-domain/src/chain.rs` | modified | `mega_support_for(ProtocolKind, ProtocolKind)` |
| `crates/neko-domain/src/runtime.rs` | modified | `mega_children`, `first_free_mega_port`; 4 tests |
| `crates/neko-domain/src/error.rs` | modified | `ErrorCode::MegaMatchesAux` |
| `crates/neko-domain/src/layer.rs` | modified | Schema 3: `LayerMegaMember`, `mega`, `tun_mega_slot`, `I-8…I-10`, `Skipped::Mega`, `MegaParentGone`, `WarnedMegaNode`; 12 tests |
| `crates/neko-control/src/app.rs` | modified | `toggle_mega`, `mega_needs_chain` |
| `crates/neko-control/src/chain.rs` | modified | `check_mega_members`, `mega_warning`; 2 tests |
| `crates/neko-control/src/layer.rs` | modified | Third-level capture, restore, skip-on-partial, busy ports, target slots; 4 tests |
| `crates/neko-control/tests/chain_slice.rs` | modified | 2 refusal tests |
| `crates/neko-api/src/wire.rs` | modified | `MegaAction`, `MEGA_PATH`; round-trip test |
| `crates/neko-api/src/server.rs` | modified | The route and its handler |
| `crates/neko-api/src/client.rs` | modified | `toggle_mega`, parity test |
| `crates/neko-tui/src/layer_view.rs`, `app.rs` | modified | `Skipped::Mega`, `MegaParentGone`, the two new plan fields |
| `crates/neko-store/src/layer.rs`, `auto_layer.rs` | modified | Test fixtures for the new fields |
| `scripts/verify-static.py` | modified | Two structural checks; `toggle_mega` in the gated-mutator list |
| `Cargo.toml`, `Cargo.lock` | modified | Version `0.1.91` |
| `CHANGELOG.md` | modified | Iteration 91 entry |
| `docs/adr/ADR-0242-…` | new | The gesture, the policy and the snapshot shape |
| `docs/working/nekotui-rs-iteration-91-working.md` | new | Iteration memory |

## Key decisions

- The gesture is one service call answered by the model, with three explicit facts — ADR-0242:
  `docs/adr/ADR-0242-the-third-level-is-a-gesture-and-a-snapshot.md`.
- A child is judged against its **immediate parent**, in the pre-flight and in the snapshot.
- Replacing an AUX keeps its children: they enter by port, and the port keeps its number.
- The layer stores two **slots** per child and a separate `tun_mega_slot`, because the two port runs
  overlap numerically.
- A restore that cannot start a child reports a skip; it does not roll the two-level chain back.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo test -p neko-domain` | passed | 215 unit tests, 3 doc tests |
| `cargo test -p neko-store` | passed | 60 unit tests |
| `cargo test -p neko-api` | passed | wire round trip and client parity |
| `cargo test -p neko-control --lib` | passed | 202 unit tests |
| `cargo test -p neko-control --test chain_slice` | passed | 18 tests, 2 new |
| `cargo test --workspace --exclude neko-runtime` | passed | 28 test binaries, 0 failures |
| `cargo test -p neko-runtime --test chain_golden` | passed | 15 tests; the compiler did not change |
| `cargo +1.99.1 fmt --all -- --check` | passed | pinned toolchain from `rust-toolchain.toml` |
| `cargo +1.99.1 clippy -p neko-domain -p neko-control -p neko-api -p neko-tui --all-targets` | passed for this change | no warning is on a line added here |
| `python3 scripts/verify-static.py` | passed | 305 passed, 0 failed, 1 pre-existing warning (build caches) |

**Pre-existing errors** (not touched by this iteration, reproduced on `c1fb9fe`): the four
`zapret::lan_relay` tests fail on this host because `127.0.0.2` is not a bindable loopback alias
(`os error 49`), and the pinned clippy is already red on `neko-domain/src/dns.rs:527`.

**Fixed errors and their regression tests:** three clippy warnings introduced during this iteration —
two `map(…).unwrap_or…` patterns and two identical match arms — were removed before the report; the
behaviour is unchanged and covered by the tests listed above.

## Commands

```bash
cargo test -p neko-domain
cargo test -p neko-store
cargo test -p neko-api
cargo test -p neko-control --lib
cargo test -p neko-control --test chain_slice
cargo test -p neko-runtime --test chain_golden
cargo test --workspace --exclude neko-runtime
cargo +1.99.1 fmt --all -- --check
cargo +1.99.1 clippy -p neko-domain -p neko-control -p neko-api -p neko-tui --all-targets
python3 scripts/verify-static.py
```

**Manual verification:** none. There is still no TUI key that reaches `toggle_mega` (iteration 92), so
a live three-node run is not reachable from the product's interface. The configs it would use are the
ones iteration 90's `S6` gate already runs through the pinned `sing-box`.

## Not done and limitations

- **A sidecar-backed third level (Xray, `sing-box-lx`, WARP) is still refused by the compiler.**
  Its sidecar has to dial the parent's internal `mega-in` port, which the coordinator allocates
  during `apply`; handing that port to a process that must start **before** the apply needs a
  pre-apply allocation or a new coordinator command. The refusal is the safe state: a direct dial
  would leave the chain. Planned for a later iteration, recorded in ADR-0242.
- **The AUX-replacement warning has a data source but no modal.** `mega_children` answers "what will
  be rebuilt", and `toggle_aux` preserves the children; the confirmation that shows it is iteration
  92's.
- **`shift+m` and the yellow badge are not implemented** — iteration 92.

## Notes for the next iteration

- The mega mode needs one piece of state in the TUI: the **parent port** it was armed on. Everything
  else (`shift+<n>` → `mega_port(base, n)`, the row under the cursor, the restart of the mode after a
  numeric key) is a call to `Action::ToggleMega { server_id, parent_port, target_port }`.
- `toggle_mega`'s refusal detail carries the exact sentence for "turn chain on first", so the
  `shift+m`-without-chain modal should print `error.detail` rather than compose its own.
- `DesiredRuntime::mega_occupant(target_port)` names the chain a `shift+<n>` would displace, and
  `mega_key_intent` returns `Move`/`Replace` — the combined move+rebuild confirmation the maintainer
  asked for is built from those two answers, before the call.
- The footer's `(N+M)` must use `ChainSnapshot.mega.len()`; `SlotStates.mega` is the aggregate and
  says nothing about how many chains are up.
- `RuntimeLayer` schema is 3. The list summary still names only the AUX count; iteration 92 may add a
  third-level count to it if the layer modal needs one.
