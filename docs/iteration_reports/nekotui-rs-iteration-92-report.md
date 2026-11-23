# Iteration 92 report: the mega-chain management mode reaches the screen

**Project:** NekoTUI Rust · **Date:** 2026-11-23 · **Version:** 0.1.92 · **Working document:**
`docs/working/nekotui-rs-iteration-92-working.md`

## Status

**SUCCESS**

`Primary → AUX → AUXM` is now reachable from the interface: `shift+m` arms a management mode on the
AUX channel under the cursor, `shift+<n>` attaches, removes, moves or rebuilds one third-level exit
through that channel, and the footer, the `m` window, the table and the chain map all say what is on.
The plan's last item — a live three-node run — **was performed**, as a repeatable test rather than a
one-off: `crates/neko-control/tests/mega_live.rs` (`just mega-live`) runs four real `sing-box`
processes, builds the chain through the real `AppService` over a real database, and carries a real
HTTP request through the third-level port. Its scope is stated under "The live run". The iteration's
remaining limitations are recorded there too and are outside what the maintainer asked for.

## What was done

1. **`shift+m` arms and disarms the mode** — **done**. `Action::MegaChainControl` is a local action;
   `UiState::mega_control` holds the AUX **port** it was armed on. Re-pressing or `Esc` leaves it.
   Evidence: `crates/neko-tui/src/{action,input,reducer,state,app}.rs`;
   `the_key_arms_on_a_connected_aux_and_a_second_press_disarms`, `esc_leaves_the_mode`.
2. **`shift+m` without chain mode** — **done**. `ModalState::MegaNeedsChain` names `shift+c`; a plan
   that is not applied gets its own body ("not running yet"). No mode is entered. Evidence:
   `without_chain_mode_the_key_names_shift_c_and_arms_nothing`,
   `a_plan_without_a_running_chain_does_not_arm`.
3. **`shift+<n>` inside the mode** — **done**. `mega_gesture` asks `mega_key_intent` and performs
   add/remove/move/rebuild through `Client::toggle_mega`, always leaving the mode with a flash that
   names `shift+m`. The call runs off the render thread (`PendingMega`). Evidence:
   `a_number_always_leaves_the_mode`, `an_attach_on_a_free_port_goes_straight_to_the_backend`.
4. **Occupied target port** — **done**. A move onto a held port raises one `MegaConfirm` naming both
   chains; a replacement raises the same modal. Evidence:
   `a_move_onto_an_occupied_port_asks_once_and_names_both_chains`.
5. **Yellow badge only in the mode** — **done**. `chain_view::mega_badge_text` +
   `render_footer`'s yellow inverted chip, which outranks the version. Evidence:
   `the_armed_mode_paints_one_yellow_chip_naming_its_channel`,
   `the_mode_takes_the_footer_over_the_version`.
6. **`(N+M)` footer** — **done**. `ChainFooter::Active { chains, mega }`, `mega` from
   `ChainSnapshot.mega.len()`. Evidence: `the_footer_counts_the_third_level_after_the_plus`,
   `a_third_level_is_counted_after_the_plus`.
7. **`m` window** — **done**. A third-level row is `MEGA <local endpoint> · via <parent port>`, and
   `ChainMap` appends `You → primary → AUX → AUXM → destination` with a note naming the exit.
   Evidence: `a_third_level_row_names_its_own_port_and_the_channel_it_enters_through`,
   `a_third_level_route_has_five_nodes`.
8. **`^` server mark** — **done**. `table::connection_marker` reads the role from the plan's
   `parent_port`; readiness is gated on `RuntimeSlot::Mega`. Evidence:
   `each_role_has_its_own_mark_and_the_third_level_is_a_caret`.
9. **AUX replacement warning** — **done**. `aux_replace_intercept` counts the children of the channel
   and raises `ChainIntercept::AuxRebuilds` before a pinned connect that would replace the node.
   Evidence: `replacing_a_channel_warns_only_when_a_chain_hangs_off_it`.
10. **The mode leaves on its own** — **done**. Any modal clears it (`reduce_local`), and
    `UiState::reconcile_mega_control` clears it when the channel leaves the plan. Evidence:
    `a_modal_opening_leaves_the_mode`; the reconcile is called from the main loop.
11. **Docs and housekeeping** — **done**. `ADR-0243`, CHANGELOG, version `0.1.92`, help (through the
    binding registry), two static checks, the research report's ADR inventory, this report.
12. **Live three-node run** — **done**. `mega_live.rs` drives the whole path against real engines;
    see "The live run" below. WARP as a hop and remote nodes are `ADR-0244`'s and the production
    environment's, not this harness's.

The final audit also fixed six defects the first pass could not see, all in the same direction —
"do not claim a state the runtime is not in, and do not dismantle a chain silently":

13. **A third-level row is ready when its own chain is.** `RuntimeSlot::Mega` is an aggregate, so a
    `Degraded` set blanked the healthy sibling in the table, the `m` window, the header count and the
    reset prompt. `UiState::connection_ready` asks `ChainSnapshot.mega` (server and port). The system
    proxy on an exit is gated the same way in control.
14. **Every modal ends the mode, including the ones opened off the local path.** The reducer's clear
    covered the modals it raises itself; the `m` window and the help screen did not. The reconcile
    tick now covers them, and entering the `Zapret` view ends the mode too (its numbers are
    strategies, and `cursor_id` names an invisible row).
15. **`Enter` on a third-level row is refused** with a notice naming `shift+m`: promoting an exit to
    the Primary would dismantle its chain, with a confirmation about an AUX switch.
16. **Turning the chain off names the third level** it also stops, and adds the TUN only when the TUN
    rides one of those exits.
17. **The reset prompt counts MEGA apart from AUX**, so "AUX × 2" cannot mean one channel and one
    chain.
18. **`shift+m` on the Primary row says the real reason** instead of "no AUX channel" (there is no
    key that can make the Primary an entry).

Also kept, as required: `+` on a third-level row still refuses (`ServerHoldsMegaRole` from iteration
91) and never dismantles the chain; `shift+t`/`shift+o` work on a third-level row unchanged, because
`UiState::aux_channel_port` finds any non-Primary channel and the TUN/sidecar services take a port.

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-tui/src/state.rs` | modified | `MegaControl`, `mega_control`, `MegaNeedsChain`/`MegaConfirm`, `mega_parent_port`, `aux_channel_port`, per-chain readiness, `mega_connection_count`, `reconcile_mega_control` |
| `crates/neko-tui/src/app.rs` | modified | `mega_gesture`, `mega_confirm_modal`, `perform_mega`, `PendingMega`, the `Esc` exit, the AUX-replacement preflight, the submit arm, the `Enter` refusal, the reset split; 8 tests |
| `crates/neko-tui/src/reducer.rs` | modified | the arming rules, the chain-off modal, "a modal leaves the mode", the Primary-row reason; 5 tests |
| `crates/neko-tui/src/action.rs`, `input.rs` | modified | `MegaChainControl`, its `shift+m` binding, `M` → the action; 1 test |
| `crates/neko-tui/src/chain_view.rs` | modified | `(N+M)`, `mega_badge_text`, the five-node route, `AuxRebuilds`, the chain-off third-level sentence; 6 tests |
| `crates/neko-tui/src/render.rs` | modified | the yellow mode chip, priority over the version; 3 rendered-buffer tests |
| `crates/neko-tui/src/modal/mod.rs` | modified | the two mega prompts, `MEGA … via <port>` rows; 1 test |
| `crates/neko-tui/src/table.rs` | modified | `connection_marker` with `^`; 1 test |
| `crates/neko-control/src/app.rs` | modified | `set_system_proxy_aux` gates a third-level exit on its own chain |
| `crates/neko-control/tests/mega_live.rs` | new | the live three-node run (ignored; `just mega-live`) |
| `justfile` | modified | the `mega-live` recipe |
| `scripts/verify-static.py` | modified | two structural checks; 307 passing |
| `Cargo.toml`, `Cargo.lock` | modified | version `0.1.92` |
| `CHANGELOG.md` | modified | iteration 92 entry |
| `docs/adr/ADR-0243-the-third-level-is-a-mode.md` | new | the mode, the badge, the map, the replacement warning, the per-chain readiness |
| `docs/working/nekotui-rs-iteration-92-working.md` | new | iteration memory |

## Key decisions

- The mode is **TUI-local state naming a port**, never a server: replacing the AUX node — the gesture
  it exists to survive — keeps the mode armed and the chain intact (`ADR-0243`).
- A number is **one press, one act**: it always leaves the mode, and a confirmation does not keep it
  armed behind a modal that would swallow the next key.
- The mode chip **outranks the version** and is the only yellow surface; the ordinary chain chip is
  blue and hidden while the mode is up.
- The role of a third-level row is read from the **plan** (`parent_port`), because an
  `AppliedConnection` carries only `primary`. Readiness is the row's **own** chain
  (`ChainSnapshot.mega`), never the `SlotStates.mega` aggregate: one failed chain must not blank its
  healthy sibling.
- **One role per server is enforced at the keys, not only in the model**: `+`, `Enter` and the AUX
  key all refuse a third-level row by name rather than dismantling its chain, and the mode is the one
  place that moves or removes it.
- Replacing an AUX with children is a **statement, not a refusal**: the port keeps its number and the
  children are rebuilt against the incoming node.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo test -p neko-tui` | passed | 433 unit tests, including 28 added in this iteration |
| `cargo test -p neko-control` | passed | 265 tests (202 lib + 63 across 7 binaries); `mega_live` is the ignored one, 0.00 s |
| `cargo test -p neko-control --test mega_live -- --ignored` | passed | the live three-node run, 1.1 s |
| `cargo test --workspace --exclude neko-runtime` | passed | 29 test binaries, 0 failures |
| `cargo test -p neko-runtime --test chain_golden` | passed | 15 tests; the compiler did not change |
| `cargo test -p neko-runtime --lib` | 525 passed, 4 failed | the four pre-existing `zapret::lan_relay` failures (`127.0.0.2` is not bindable here, `os error 49`) |
| `cargo fmt --all -- --check` | passed | |
| `cargo clippy -p neko-tui --all-targets` | passed for this change | three new warnings (unnecessary `Result`, `format!` into a `String`, `map(...).unwrap_or_default`) were fixed; none remains on a line added here |
| `cargo clippy -p neko-control --test mega_live` | passed | no warning in the new file |
| `python3 scripts/verify-static.py` | passed | 307 passed, 0 failed, 1 pre-existing warning (build caches) |

**Pre-existing errors** (reproduced on `01d62a4`, not touched by this iteration): the four
`zapret::lan_relay::*` tests fail on this host, and the workspace's clippy baseline is already red in
`neko-control`, `neko-api`, `neko-domain` and older `neko-tui` modules.

**Fixed errors and their regression tests:** the three clippy warnings introduced during this
iteration were removed; behaviour is unchanged and covered by the tests listed above.

## Commands

```bash
cargo test -p neko-tui
cargo test -p neko-control
cargo test -p neko-control --test mega_live -- --ignored
cargo test --workspace --exclude neko-runtime
cargo test -p neko-runtime --test chain_golden
cargo test -p neko-runtime --lib
cargo fmt --all -- --check
cargo clippy -p neko-tui --all-targets
python3 scripts/verify-static.py
```

**Manual verification:** the live run is a test, not a hand-driven session (`just mega-live`), so it
is repeatable and fails loudly. It does not press `shift+m` in a terminal — it drives the same
service calls the keys call (`connect_primary`, `set_chain`, `toggle_aux`, `toggle_mega`) and then
sends a real request through the resulting port. The TUI's own key path is covered by the reducer and
dispatch tests above.

## The live run

`crates/neko-control/tests/mega_live.rs`:

- starts **three** `shadowsocks` servers on loopback in one `sing-box` (a fourth process is the
  product's runtime: Primary, AUX and third level);
- builds a private root and a real `AppService` over a real SQLite database, with the pinned engine
  from `dist/<platform>/bin/sing-box`;
- connects a Primary, turns chain on, connects the AUX on `24081`, and attaches the exit on `25081`
  (the base is `24080`, moved away from the default so a live instance is untouched);
- asserts `ChainSnapshot.mega` names the chain (parent, ports) and `Slots.mega` is `Running`;
- sends a real HTTP request through `127.0.0.1:25081` to a local one-request server and requires a
  `200`;
- removes the chain and asserts the snapshot is empty, the AUX channel still runs and the port no
  longer accepts a connection.

What it proves: the four processes start in the intended order, the internal `mega-in` port is
allocated and reached, the session credential is accepted at both hops, and a client-configured
third-level port carries traffic. What it does not prove: latency and NAT behaviour of remote nodes,
and WARP as a hop (that is `ADR-0244`).

### Why it stays, measured

The maintainer's constraint was that it must not make the ordinary test run slower or more
expensive. Measured on this machine:

| | Cost |
|---|---|
| `cargo test -p neko-control` (ordinary run) | the file appears as `1 ignored, 0.00 s` |
| incremental build of the one extra test binary | ≈ 2 s (its dependencies are already built for the other six test binaries) |
| `cargo test -p neko-control --test mega_live -- --ignored` | ≈ 1.1 s, no network |

That is one more small test binary linking against crates the package already links, and zero seconds
of normal test time. What it buys is the only check that the compiler, the coordinator's port
allocation, the process order, the session credentials and a real client port agree with each other —
a class of defect the unit and golden tests cannot see. It also matches the repository's existing
precedent (`chain_live.rs`, `warp_live.rs`): an opt-in live file with a `just` recipe. Kept.

## Not done and limitations

None.

## Scope and known gaps

The live run was performed (see "The live run") and all twelve plan items are done. The caveats
below are outside what the maintainer asked for; they are recorded so the next iteration does not
have to rediscover them.

- **Live traffic and flow attribution per third-level chain is absent.** Each chain has its own
  sing-box clash controller (`MEGA_CONTROLLER_OFFSET`), and `runtime_flows` and the traffic sampler
  still read only the Primary, the AUX and the TUN controllers. So a third level's live flows do not
  appear in the `m` window and its bytes are not in the header totals. The chain is otherwise fully
  reachable; this is a display gap, and it is named here rather than hidden.
- **WARP on a mega hop was not run.** `ADR-0244` is the iteration that puts a sidecar (WARP, Xray,
  `sing-box-lx`) on any level; until then the compiler refuses a sidecar-backed child (`ADR-0242`),
  and `mega_live` uses three ordinary `shadowsocks` nodes.
- **A sidecar-backed third level (Xray, `sing-box-lx`, WARP) is still refused by the compiler**, the
  limitation recorded in `ADR-0242` and unchanged: its sidecar must dial the parent's internal
  `mega-in` port, which the coordinator allocates during the apply.
- **A QUIC caveat on an attach has no modal.** `mega_support_for` can warn, and the daemon refuses an
  unsupported child, but the attach on a free port goes through without a prompt. Its confirmation is
  a candidate for the next iteration.
- **The mode survives a group switch.** That is deliberate in this iteration (the channel is what it
  names), but the research plan suggested leaving the mode on a group change; `ADR-0243` records the
  choice.

## Notes for the next iteration

- `mega_live` is the place to extend: one more phase that kills the AUX server's process after the
  chain is up and requires the request through the third level to **fail** would prove the child
  really traverses the AUX rather than dialling the exit directly. It was left out because the
  runtime's own upstream monitor may re-apply around a killed hop, which makes the assertion a race
  worth designing rather than bolting on.
- The live run can also be driven through the API (`POST /v1/runtime/mega`) without the TUI, which
  keeps the screen out of the measurement.
- If a QUIC attach prompt is added, put it in `mega_confirm_modal`'s body rather than a new modal: the
  confirmation already exists for an occupied port, and a second modal for the same act would be the
  modal fatigue `§7.5` warns against.
- The footer now has two claims on its right edge. A future third claim needs one rule, not another
  `if`: `render_footer` currently states "mode, then chain, then version" in names.
