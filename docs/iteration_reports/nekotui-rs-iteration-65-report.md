# Iteration 65 — the TUN exits through a port, so an AUX channel can carry it

**Status:** `SUCCESS` (the plane can be attached to any AUX channel — chained or not — with no new
inbound, no new port and no engine change; `shift+t` asks first, refuses on zapret, and the snapshot
round-trips the target. The **live** attach/detach cycle over a real `sing-box` was **not** executed on
this machine — §5 says exactly what was and was not measured).
**Visual pass (after the first review):** §9 records the header, footer and modal changes the maintainer
asked for once the code was finished — a second round of this same iteration, with its own files and its
own checks. §1–§8 are the first round and are left as they were written.
**Base:** `6f27b09` (iteration 64's commit, pushed).
**Branch:** none — the changes are in the working tree, uncommitted.
**Working document:** `docs/working/nekotui-rs-iteration-65-working.md`
**Records:** `ADR-0169` (the TUN exits through a port, not a server), `ADR-0170` (the title row names
planes, not a mode), `ADR-0171` (a zapret exit is a SOCKS channel), `ADR-0172` (what you press is separate
from what you read).
**Artifact:** none — the deliverable is the code and the records; §7 lists what a maintainer runs.

---

## 1. The assignment, and where it ended

| # | Task | State |
| --- | --- | --- |
| 1.1 | The TUN must be able to exit not only through the Primary but through an AUX channel | **done** — `DesiredRuntime::tun_aux_port`, `compile_plan` hands `tun_config` the AUX's own port |
| 1.2 | …including an AUX channel in **chain mode** | **done** — the hop is on the AUX outbound and the TUN learns nothing; test `an_aux_tun_rides_the_chain_without_learning_about_it` |
| 1.3 | Must not break chain mode | **done** — `chain_golden` unchanged and passing; the TUN's config gains no chain key |
| 1.4 | Key binding `shift+t` | **done** — `Action::TunAux`, `Char('T')`, Russian `Е` through `normalize_russian_layout` |
| 1.5 | The gesture is about the row under the cursor in the active group | **done** — `state.cursor_id`, and a zapret row is recognised before it |
| 1.6 | A modal that prints address, port, name (24 chars), group in parentheses | **done** — `tun_aux_subject_lines`, `short_server_name` |
| 1.7 | No AUX connection → tell the user to connect one via `+` / `shift+<n>`, `Esc` only | **done** — `ModalState::TunAuxNeedsAux`, `Enter` also closes it |
| 1.8 | AUX connection exists → ask, `Enter` installs | **done** — `ModalState::TunAuxConfirm` |
| 1.9 | If a TUN is already on, `t` and `shift+t` behave identically — they turn it off | **done** — the TUI short-circuits to `TunToggle`; the service also turns an on-TUN off in either target |
| 1.10 | Switching the AUX server must not drop the TUN; losing the last member on that port must | **done** — `normalize`, one place, three domain tests |
| 1.11 | Any hung-TUN protection must apply to an AUX TUN too | **done** — the protection is the plane's, not the target's: same `RuntimeSlot::Tun`, same coordinator, same health watch |
| 1.12 | The `m` window must show which server (node + local SOCKS port) the TUN is on — for the Primary too | **done** — `· TUN` on the carrying row, `UiState::tun_carrier()` |
| 1.13 | zapret: exclude correctly, or refuse with a modal naming SOCKS5 | **done as the fallback** — refused, `ModalState::TunAuxZapret`; §3.6 says why no exclusion was found |
| 1.14 | All platforms; nothing existing may break | **done for compilation and tests** — no `cfg(target_os)` was added anywhere; §5 states what was run |
| 1.15 | `F`/`f` must round-trip an active AUX TUN | **done** — `RuntimeLayer::tun_slot`, schema 2, `build_layer`/`build_target`, `P13` |
| 1.16 | An old saved layer must fall back to "Primary TUN" **with an explicit log line** | **done** — `LayerWarning::LegacyPrimaryTun` + `layer.legacy_tun` |
| 1.17 | Check that custom ports do not break the bridge-port decision | **done** — §3.4; the AUX TUN binds nothing, so `tun_bridge_port(base)` is untouched |

---

## 2. What the change is, in one paragraph each

**The domain.** `DesiredRuntime` gains `tun_aux_port: Option<u16>` — `None` is a Primary TUN, which is
what every plan written before this iteration meant. `normalize` clears the target when SOCKS goes off,
when the TUN goes off, and when no non-Primary member holds the port; that last clause is the whole of
the maintainer's switching rule, in one place. `tun_aux_target()` and `tun_aux_connection()` are the
readers, and both answer `None` for a TUN that is off.

**The compiler.** `compile_plan` compiles the bridge only for a Primary TUN
(`desired.tun_enabled && tun_aux.is_none()`), and hands `tun_config` `upstream_port = tun_aux.unwrap_or(tun_bridge)`.
The "TUN requires a Primary" refusal is narrowed to the Primary case, so an AUX-only plan can carry a
TUN. `tun_config`'s parameter is renamed `bridge_port` → `upstream_port`, because it is no longer always
the bridge.

**The service.** `AppService::toggle_tun_aux(server_id)` takes the same `move_gate` as `toggle_tun`,
turns an on-TUN off (either target), else resolves the port from the **applied** snapshot by
`!primary && server_id == …`, else refuses with `InvalidArgument` naming `+` and `shift+<n>`. The four
paths that rebuild a plan — `connect_primary`, `toggle_aux_locked`, `disconnect_primary` and the
restore — carry the target through `carried_tun_target`, so no ordinary gesture silently moves a live
capture.

**The API.** `POST /v1/runtime/tun/aux` with a `ServerId` body (`TunAuxAction`), and
`Client::toggle_tun_aux` on both arms. `/v1/runtime/tun` keeps its meaning and its clients (`R-09`).

**The TUI.** `shift+t` → `Action::TunAux` → one of three modals, then `PlaneIntent::TunAux { server_id }`
on the plane's own pending-work slot. `tun_active()` drops the `primary_active()` requirement and asks
"is the slot up **and** is the thing it dials up". The `m` window marks the carrying row.

**The layer.** `RuntimeLayer::tun_slot`, `LAYER_SCHEMA_VERSION` 1 → 2, `I-8`, `P13` branching,
`SkipReason::TunChannelGone`, `LayerWarning::LegacyPrimaryTun`, and one log line at the restore's single
entry point.

---

## 3. Decisions worth defending

### 3.1 An AUX TUN needs no new inbound, and that is the load-bearing observation

`compile_aux` emits a config whose only rule is `{"inbound":["aux-socks-in-N"],"outbound":["aux-proxy-N"]}`
with `final: direct`, and **no user split rules at all**. That is precisely the semantics
`tun-bridge-in` exists to provide on the Primary — `single_config` adds it with the rule
`{"inbound":["tun-bridge-in"],"outbound":"proxy"}` placed **before** the user's split rules (`CD-06`),
because without it the captured traffic would enter the Primary's config and be subject to rules that
could send it somewhere the user did not ask. The AUX channel is a single-purpose listener by
construction, so it needs no shield.

The alternative — a second bridge inbound on the AUX config — would have been a second listener, a second
port, and a second chance for the two to disagree.

### 3.2 The target is a port, and a `ServerId` was the wrong field

The maintainer's rule is about the channel: `shift+<n>` onto another server replaces the occupant of the
**same port** and the TUN must stay up; removing the last member on that port must take it down. A port
expresses both; a server expresses neither. The rule lives in `normalize`, so it holds for every caller —
including a restore and a remote client — rather than in the one place that happened to think about it.

### 3.3 `t` and `shift+t` are the same gesture once the plane is up — in two places on purpose

The TUI short-circuits (`state.tun_active()` → `PlaneIntent::TunToggle`) so the user gets no modal for
an action that needs no confirmation. The service **also** turns an on-TUN off in `toggle_tun_aux`,
because a remote client has no such short-circuit. That is not a duplicated guard of one rule: the TUI's
copy decides *whether to ask*, and the service's decides *what the request means*. Removing either
leaves one caller wrong.

### 3.4 The bridge port question, answered with sources rather than with a guess

The maintainer asked whether `2208` was added for a reason that a custom port would break. It was — but
the reason is the **split-rule shield** (§3.1), not loopback safety. Loopback safety is a property of the
address, not of the number, and it was measured in `sing-tun@v0.9.3`:

* **macOS** `auto_route` installs sub-ranges starting at `1.0.0.0/8`, so `0.0.0.0/8` — which holds
  `127.0.0.1` — is never routed into the tun;
* **Linux** puts the tun's routes in a separate table behind an `ip rule` at
  `DefaultIPRoute2RuleIndex = 9000`, while the local table at priority 0 owns `127.0.0.0/8`;
* **Windows** uses longest-prefix match, where loopback's on-link `/8` beats `/0`.

So `2208` and `2083` are equally safe to dial, and `tun_bridge_port(base)`'s collision arithmetic for
bases `2193..=2208` (`ADR-0132`) is untouched — an AUX TUN binds nothing at all.

### 3.5 The layer stores a slot, and version 1 means a Primary TUN — with no migration step

A slot survives a change of base; a port does not. `tun_slot` is `#[serde(default)]`, `integrity` accepts
`1..=LAYER_SCHEMA_VERSION`, and `plan_restore` refuses only a **newer** schema. A version 1 payload
therefore deserialises into a valid version 2 layer, and the old layer's only possibility — a Primary TUN
— is exactly what `None` means. Nothing is lost and nothing is guessed at silently: the interpretation
is a `LayerWarning` in the plan (so the confirmation and the outcome both print it) and a
`layer.legacy_tun` log line in `begin_restore`, the one place both restore sources pass through.

### 3.6 zapret is refused, and the reason is a loop rather than an oversight

A zapret exit's egress is a container; that container's traffic already leaves through the TUN.
Separation was attempted on macOS and never worked, and the maintainer's instruction was explicit: if a
correct exclusion cannot be found, refuse and say so. No exclusion was found that is correct on all three
platforms — `bypass::mechanism()` offers `exclude_interface` on Linux, `pf route-to` on macOS and nothing
on Windows, and the macOS mechanism is the one that was tried. So `shift+t` on a strategy row raises
`ModalState::TunAuxZapret`, which names the loop and points at the exit's published `127.0.0.1:<port>`.

The refusal is in the **TUI**, before any request, because it is a fact about the row the user is looking
at. The service would have to look the strategy up again to say the same sentence.

---

## 4. What was measured

All numbers from this working tree, `export PATH="/opt/homebrew/bin:$PATH"`, Rust 1.99.0, macOS arm64.

| Check | Command | Result |
| --- | --- | --- |
| Formatting | `cargo fmt --all -- --check` | clean (run after the last edit) |
| Compilation | `cargo check --workspace --all-targets --locked` | 0 errors, 0 warnings |
| Compilation, all features | `cargo check --workspace --all-targets --all-features --locked` | 0 errors, 0 warnings |
| Tests, workspace | `cargo test --workspace --locked --no-fail-fast` | **1630 passed / 13 failed / 6 ignored** |
| Tests, `neko-domain` | `cargo test -p neko-domain --locked` | 144 passed / 0 failed (+3 doc-tests) |
| Tests, `neko-control` | `cargo test -p neko-control --locked --no-fail-fast` | 170 lib + 56 slice, 0 failed |
| Tests, `neko-store` | `cargo test -p neko-store --locked` | 49 passed / 0 failed |
| Tests, `neko-api` | `cargo test -p neko-api --locked` | 15 passed / 0 failed |
| Tests, `neko-tui` | `cargo test -p neko-tui --locked` | 342 passed / 0 failed |
| Clippy | `cargo clippy --workspace --all-targets --all-features --locked` | 437 findings, **0 on added lines** |
| Static verifier | `python3 scripts/verify-static.py` | **238 passed / 0 failed / 1 warned** |

### 4.1 The 13 failures, separated honestly

Ten are the **documented sandbox refusals**, present before this iteration and untouched by it:

| Test | Cause |
| --- | --- |
| `identity::tests::a_pid_no_process_can_hold_is_gone` | `ps failed: Operation not permitted` |
| `identity::tests::the_running_process_has_a_creation_time_identity` | same |
| `owner_lock::tests::a_live_foreign_process_is_reported` | same |
| `owner_lock::tests::a_recycled_pid_is_no_foreign_owner` | same |
| `warp::engine::tests::a_pid_file_whose_identity_does_not_match_is_left_alone` | same |
| `warp::engine::tests::an_orphan_with_our_own_identity_is_terminated` | same |
| `zapret::lan_relay::tests::a_forwarder_carries_a_connection_to_the_loopback_port` | `Can't assign requested address` |
| `zapret::lan_relay::tests::dropping_a_forwarder_frees_the_port` | same |
| `zapret::lan_relay::publisher_tests::a_port_published_by_someone_else_is_recognised_not_rebound` | same |
| `zapret::lan_relay::publisher_tests::a_shared_exit_is_reachable_on_the_address_the_endpoint_names` | same |

Three more appear **only** in the full-workspace run and are **load-induced**:

| Test | Symptom under load | In isolation |
| --- | --- | --- |
| `warp::engine::tests::a_fake_engine_that_binds_the_port_reaches_ready` | `the WARP sidecar did not bind 127.0.0.1:…` after its timeout | **passes** |
| `warp::engine::tests::an_engine_that_exits_during_startup_leaves_nothing_behind` | `Timeout` where `ExternalProcessFailed` was expected | **passes** |
| `warp::engine::tests::a_sidecar_that_dies_is_observed_and_swept` | `did not bind` | **passes** |

Measured both ways rather than argued: `cargo test -p neko-runtime --lib --locked --no-fail-fast` on its
own is **472 passed / 6 failed** — exactly the documented six — and
`cargo test -p neko-runtime --lib warp::engine --locked` is **12 passed / 2 failed**, again the two
documented ones. They are timing tests that spawn a fake engine and wait for a bind; under a 1630-test
parallel run the wait loses.

### 4.2 Clippy attribution, not a pass/fail claim

Clippy is red at `HEAD` and stays red; the number is not the measure. The measure is that **none** of the
437 findings lands on a line this iteration added: every `--> path:line` in the log was mapped against
`git diff -U0`'s added ranges (1764 added lines across 21 files), and the intersection is empty.

### 4.3 New tests, by intent

| Area | Tests |
| --- | --- |
| The plan keeps or drops the target | `an_aux_tun_target_survives_when_its_channel_is_a_member`, `an_aux_tun_comes_down_when_its_channel_is_removed`, `an_aux_tun_survives_a_switch_onto_the_same_port`, `a_tun_without_a_target_is_a_primary_tun`, `a_target_without_the_tun_is_cleared`, `switching_socks_off_clears_the_target_too` |
| The compiler dials the right port | `an_aux_tun_dials_the_channels_own_socks_port`, `an_aux_tun_leaves_the_primary_without_a_bridge_listener`, `a_primary_tun_still_binds_and_dials_the_bridge`, `an_aux_tun_rides_the_chain_without_learning_about_it`, `an_aux_only_plan_can_carry_a_tun`, `a_primary_tun_still_requires_a_primary` |
| The restore decides per target | `an_aux_tun_is_planned_onto_its_own_channel`, `an_aux_tun_needs_no_primary`, `an_aux_tun_goes_when_its_channel_goes`, `an_aux_tun_under_a_closed_chain_gate_names_the_chain`, `an_aux_tun_rides_the_chain_when_the_gate_is_open` |
| The layer, both directions | `a_plan_target_becomes_the_port_its_slot_pins_now`, `a_plan_without_a_target_builds_a_primary_tun`, `the_target_slot_comes_back_from_the_port`, `a_target_outside_the_block_records_no_slot`, `a_target_no_member_holds_records_no_slot`, `a_plan_without_the_tun_has_no_target` |
| The legacy fallback | `a_version_one_payload_reads_as_a_primary_tun`, `a_version_one_layer_without_a_tun_says_nothing`, `a_current_layer_with_a_primary_tun_is_not_called_legacy`, `the_tun_target_round_trips_through_the_wire` |
| `I-8` | `integrity_rejects_a_target_without_a_tun`, `integrity_rejects_a_target_no_channel_holds`, `integrity_rejects_a_target_outside_the_block` |
| The interface | `shift_t_is_the_aux_tun_and_t_stays_the_plane`, `an_aux_tun_is_active_without_a_primary`, `a_primary_tun_still_names_the_primary`, `the_row_carrying_the_tun_says_so`, `a_tun_that_is_not_running_marks_no_row`, `a_long_name_is_cut_to_twenty_four_characters`, `the_subject_names_the_row_its_group_and_its_address`, `a_row_without_a_port_prints_only_its_address`, `the_confirmation_names_the_channel_and_the_keys`, `the_zapret_refusal_points_at_the_cursor_and_the_exit` |
| The wire | `client_parity_tun_aux` |

---

## 5. What was not measured, stated plainly

1. **No live attach over a real `sing-box`.** No test here starts an engine and watches a packet leave
   through an AUX channel: `layer_slice.rs` deliberately has no engine (§16.8's `L1`/`L3`/`L5`/`L6` are
   live spikes), and the compiler tests assert the **config** — that `outbounds[0]` dials
   `127.0.0.1:<aux port>` and that the Primary carries no bridge listener. What is proven is that the
   config is right, not that the datapath carries.
2. **No live detach-and-switch.** The switching rule is proven at the `normalize` seam and at the
   service's port lookup, not by pressing `shift+<n>` twice on a running machine.
3. **macOS only, executed.** Windows and Linux were **compiled** (`--all-features`, all targets) and no
   `cfg(target_os)` was introduced anywhere in the change — the compiler path, the port arithmetic and the
   TUI are platform-free — but nothing was run there. The macOS-specific loopback claim in §3.4 is
   measured from `sing-tun`'s sources; the Linux and Windows claims are read from the same sources and
   were **not** run.
4. **zapret's loop was not re-attempted.** No exclusion was designed or tested; the refusal is the whole
   of the deliverable there, per the maintainer's instruction.
5. **A legacy layer was not restored from a real database.** The fallback is proven by deserialising a
   version 1 payload with `tun_slot` removed and by the plan's warning, not by upgrading a row written by
   an older build.
6. **`cargo test --all-features` was not run.** The suite was run at the default feature set (1630/13/6)
   and both `check` invocations were run with and without `--all-features`.

---

## 6. Checks

| Gate | Result |
| --- | --- |
| `cargo fmt --all -- --check` | clean |
| `cargo check --workspace --all-targets --locked` | clean |
| `cargo check --workspace --all-targets --all-features --locked` | clean |
| `cargo test --workspace --locked --no-fail-fast` | 1630 / 13 / 6 — the 13 are §4.1 |
| `cargo clippy --workspace --all-targets --all-features --locked` | 437 findings, 0 on added lines |
| `python3 scripts/verify-static.py` | 238 / 0 / 1 warned |

### Files

| File | Change |
| --- | --- |
| `crates/neko-domain/src/runtime.rs` | `tun_aux_port`, `normalize`'s target rule, `tun_aux_target`, `tun_aux_connection`, 6 tests |
| `crates/neko-domain/src/layer.rs` | `tun_slot`, schema 2 + `LAYER_SCHEMA_MIN`, `I-8`, `P13` branching, `SkipReason::TunChannelGone`, `LayerWarning::LegacyPrimaryTun`, `LAYER_LOG_LEGACY_TUN`, 12 tests |
| `crates/neko-runtime/src/singbox/compiler.rs` | `compile_plan` compiles the bridge for a Primary TUN only, `tun_config(upstream_port)`, 6 tests |
| `crates/neko-runtime/tests/chain_golden.rs` | the literal gains `tun_aux_port: None` |
| `crates/neko-control/src/app.rs` | `toggle_tun_aux`, `carried_tun_target`, the four plan rebuilds carry the target |
| `crates/neko-control/src/layer.rs` | `build_layer` captures `tun_slot`, `build_target` derives `tun_aux_port`, `tun_target_slot`, the legacy log line, 6 tests |
| `crates/neko-control/src/{auto_layer,chain,zapret}.rs`, `tests/layer_slice.rs` | literals |
| `crates/neko-store/src/layer.rs` | literal |
| `crates/neko-api/src/{wire,server,client}.rs` | `TUN_AUX_PATH`, `TunAuxAction`, the route, `Client::toggle_tun_aux`, `client_parity_tun_aux` |
| `crates/neko-tui/src/action.rs` | `Action::TunAux`, the `shift+t` binding |
| `crates/neko-tui/src/input.rs` | `Char('T')` → `TunAux`, 1 test |
| `crates/neko-tui/src/state.rs` | `tun_active` without the Primary, `tun_aux_target`, `tun_carrier`, 3 `ModalState` variants, 2 tests |
| `crates/neko-tui/src/app.rs` | `PlaneIntent::TunAux`, the handler, `tun_aux_port`, `short_server_name`, `tun_aux_subject_lines`, `tun_aux_subject`, the three prompts, 5 tests |
| `crates/neko-tui/src/modal/mod.rs` | the three render arms, the `· TUN` mark, 2 tests |
| `crates/neko-tui/src/layer_view.rs` | `TunChannelGone`'s sentence |
| `docs/adr/ADR-0169-…md`, `CHANGELOG.md`, the working document, this report | records |

---

## 7. Live acceptance, for the maintainer

1. Connect a Primary and one AUX (`+` on another row). Press `shift+t` on the AUX row: the modal names
   the node, its group, `address:port` and `socks5 127.0.0.1:20xx`; `Enter` installs. The header's `t`
   light comes on, and `m` shows `· TUN` on the AUX row.
2. With the TUN on, press `shift+<n>` on a **different** server for the same slot: the TUN must stay up
   and the `· TUN` mark must move to the new row. Then remove that member: the TUN must go off.
3. With the TUN on, press `t` and then `shift+t`: both turn it off, with no modal.
4. `shift+t` on a row with no AUX channel: the modal names `+` / `shift+<n>`; `Esc` and `Enter` both close
   it.
5. `shift+t` inside the zapret view: the modal names the loop and, when an exit is running, its
   `127.0.0.1:<port>`.
6. `F` with an AUX TUN on, then `f`: the TUN comes back on the same channel. Then restore a layer saved by
   the **previous** build: the TUN comes back on the Primary, and `layer.legacy_tun` appears in the log
   with `saved_schema=1`.
7. **Windows and Linux**, the same six: this is the path with no execution behind it.

---

## 8. What matters for the next iteration

1. **One meaning for one colour, one place for one rule.** The target's switching rule lives in
   `normalize`; a caller that re-implements it is a second answer waiting to disagree.
2. **A port is the unit of attachment, a slot is the unit of storage.** A port because `shift+<n>`
   replaces an occupant; a slot because the base moves. Both facts are older than this iteration and both
   would have been lost by storing the obvious `ServerId`.
3. **An AUX channel is a single-purpose listener, and that is a capability.** Anything that needs "this
   inbound, this outbound, nothing else" already has it there — no second listener is needed.
4. **A layer field added with `#[serde(default)]` is a migration that needs no step**, provided the old
   meaning is still a meaning. It is not provided when it is not, and then the version must be refused.
5. **A refusal must name the key that works.** `TunAuxNeedsAux` names `+` and `shift+<n>`;
   `TunAuxZapret` names the exit's SOCKS port. A modal that only says "no" is a dead end.
6. **A timing test under a 1630-test parallel run is not a measurement.** Three `warp::engine` tests fail
   only there; the package-scoped run is the number to quote, and the report must say which is which.
7. Next free ADR number: **0170**.

---

## 9. Visual pass after the first review

The maintainer read the finished iteration and asked for a set of interface changes — ten, once the
halves are counted. None of them
touches a plane, a port, a layer or a protocol: this section is the record of a second round of the same
iteration, kept separate because §1–§8 were written before it and are not being rewritten.

### 9.1 The assignment, and where it ended

| # | Task | State |
| --- | --- | --- |
| 9.1.1 | The header counts **all** channels including the Primary, shown whenever at least one is up | **done** — `effective_connection_count()` is the number; the old `(2 AUX)` denominator is gone |
| 9.1.2 | `(N LAN)` counts the LAN-shared subset, and the block is omitted when nothing is shared | **done** — `lan_shared_connection_count()`, no `(0 LAN)` |
| 9.1.3 | Drop `[Embedded]` — the backend is already on the right-hand buttons | **done** — `Engine: [temporary]`/`[background]` is the one place |
| 9.1.4 | `TUN` moves to the end of the group (where `SYSTEM` is), and is omitted while it is off | **done** — segments in the order count, `TUN`, `SYSTEM`, counter |
| 9.1.5 | `RUNTIME OFF` / `SERVER SELECTED` are not needed as header labels | **done** — `HeaderMode` is colour-only; the two idle rungs share a surface |
| 9.1.6 | …but `RUNTIME OFF` should still appear, in the slot the SOCKS count would occupy | **done** — the first segment, when `socks_channel_count() == 0` |
| 9.1.7 | A connected zapret must count as a SOCKS channel and turn the header green | **done** — `socks_channel_count()`, a green rung in `header_mode`, two tests |
| 9.1.8 | Footer: `m` in the slot `\ reset all` holds, `\ reset all` to the end or off-screen | **done** — `m pipes` sixth, both reset rows last, still `footer = true` |
| 9.1.9 | The `?` window must scroll with the arrows, so the bottom bindings are reachable | **done** — `ModalState::Help { scroll }`, six keys, clamped and written back, pinned hint |
| 9.1.10 | The three `shift+t` prompts: a heading above `Attempting TUN for server`, keys at the bottom | **done** — the heading is the **border title** (`AUX TUN: …`), `hint` field, pinned footer row |
| 9.1.11 | The heading belongs in the modal's **contour**, like the `m` and `f` windows — not on a line inside the box | **done** — `block.title(...)`; the body opens with `Attempting TUN for server` |
| 9.1.12 | The header's `1/1 srv` counter moves to the **second line**, which already carried the row total, and there it gains the cursor's position | **done** — `G:Main 2/94 · 1/12 srv`, `-` when no row is under the cursor |

### 9.2 What each one is, in a paragraph

**The title row is now one sentence.** *What this is* | *how many ways out* | *which planes are on top* |
*where you are in the table* — `🐱 NekoTUI — Proxy Servers | 3 SOCKS (2 LAN) | TUN | 1/1 srv`. Every part is
a fact that exists nowhere else in the frame; the three that were duplicates (the mode word, the Primary's
fixed address, the backend tag) are gone. `ADR-0170` has the argument, including why an idle header is no
longer painted blue: blue means "on and waiting" everywhere else in this interface.

**A zapret exit is a channel, and the header now says so** (`ADR-0171`). This is the one item on the list
that was a defect rather than a preference: with a strategy running and no server connected, the row said
`RUNTIME OFF` on grey while a listener answered on `127.0.0.1:<port>` and the `Zapret` button beside it was
lit purple — two readers of one fact, disagreeing in one frame. The cause was structural: the count read
`applied.connections`, which holds sing-box channels, and an exit's storage is a container, not a slot
(`ADR-0042`). The fix is one sum, `socks_channel_count()`, read by both the number and the colour, over
`ZapretExitRow::is_connected_channel()` — a running, non-probe row with a published port — and **not**
`RuntimeSlot::Zapret`, because the slot says the engine is up while the row says a listener answers.

**The footer is a priority list, and the `?` screen scrolls** (`ADR-0172`). The footer is filled left to
right until the width runs out, so its order *is* its priority: `m` now holds the visible slot, labelled
`pipes`, and both reset keys sit at the tail — registered, still `footer = true`, but past the edge of a
narrow terminal. The `?` screen was the other half of the same problem: forty rows in a window 86 % tall
whose modal swallows every press, so the bottom contexts could not be read at all. It now carries its own
offset, moves on the keys the `m` window already taught, and the draw clamps and writes it back.

**The three `shift+t` prompts got the shape the `m` and `f` windows have**: the verdict is the
**border title** (` AUX TUN: Confirmation `, ` AUX TUN: Not applicable `, ` AUX TUN: Not available with
zapret `, `TUN` in capitals as asked), the body opens with `Attempting TUN for server` and then the row's
facts, and the keys are a pinned row at the bottom instead of the last sentence of the body. The heading
spent one revision on a line *inside* the box, which was the wrong half of a right idea: every other
window in this file puts its subject in the contour, so an inner heading made this one look like a
different kind of screen rather than a member of the family.

**The row counter moved from the header to the group bar** (the maintainer's second pass on the same
screen). The header was carrying two different subjects — what the runtime is doing, and where the cursor
is in the table — and the bar already described the table, with a bare `1 srv` total. It now prints
`1/1 srv`: the cursor's position over the same population the table draws, through one helper
(`cursor_counter`) shared with the zapret view's `i/n strateg`. A `-` rather than a `0` when no row is
under the cursor, because `0/12` is a position no row holds.

### 9.3 Two things that went wrong while doing it, and how they were found

1. **`clippy` caught the write-back twice.** The first version of the offset write-back was two arms with
   identical bodies (`match_same_arms`); merging them into one or-pattern made clippy suggest `if let`
   instead (`single_match`), which is the shape `ModalState::Connections` already had. Both were found by
   the attribution pass — 450 findings, **2 then 1 then 0 on added lines** — and fixed rather than
   allowed, because "clippy is red at `HEAD`" is not a reason to add to it.
2. **`verify-static.py`'s header invariant broke twice**, and both times it was **repointed, not
   deleted**: it named `label: "AUX"`, which the restyle deleted, and then `lan_shared_connection_count`,
   which the zapret fix replaced with `socks_lan_channel_count`. It now names the two composers that
   replaced the tag (`segments.push("TUN"…)`, the channel count) and both zapret counters, so a build that
   lost either half still fails the gate.

### 9.4 Checks

| Gate | Result |
| --- | --- |
| `cargo fmt --all -- --check` | clean |
| `cargo check --workspace --all-targets --locked` | clean |
| `cargo check --workspace --all-targets --all-features --locked` | clean |
| `cargo test --workspace --locked --no-fail-fast` | **1644 / 11 / 6** — 10 are §4.1's sandbox refusals; the eleventh is `neko-runtime`'s `a_reserved_port_is_skipped_even_while_it_is_free`, which binds a port and passes in isolation (`cargo test -p neko-runtime --lib ports::` → 3/0/0) |
| `cargo test -p neko-tui --lib` | **354 / 0 / 0** (+12 over the first pass: 6 header — 4 for the row and 2 for the zapret count — 3 help-screen, 1 footer order, 1 refusal shape, 1 bar counter) |
| `cargo clippy --workspace --all-targets --all-features --locked` | 450 findings, **0 on added lines** (attribution: `-->` line numbers mapped against `git diff -U0` added ranges) |
| `python3 scripts/verify-static.py` | **238 / 0 / 1** warned |

### 9.5 Files

| File | Change |
| --- | --- |
| `crates/neko-tui/src/render.rs` | `header_line`'s `segments` (the counter leaves for the bar); `group_text`/`cursor_counter`; `HeaderMode` loses `marker`/`label`; `header_mode` gains the zapret rung; `RUNTIME OFF` as a segment; 7 tests |
| `crates/neko-tui/src/state.rs` | `lan_shared_connection_count`, `zapret_channel_count`, `zapret_lan_channel_count`, `socks_channel_count`, `socks_lan_channel_count`; `ModalState::Help { scroll }`; `hint` on the three `TunAux*` variants |
| `crates/neko-tui/src/action.rs` | `m`/`pipes` moved into the visible head; both reset rows appended at the tail |
| `crates/neko-tui/src/input.rs` | 1 test: the footer order and the `pipes` label |
| `crates/neko-tui/src/reducer.rs` | `Help { scroll: 0 }` at both open sites; `?` over an open help keeps the offset |
| `crates/neko-tui/src/app.rs` | the `Help` scroll keys; the three prompts' headings and hints; 2 tests rewritten, 1 added |
| `crates/neko-tui/src/modal/mod.rs` | the help screen's pinned hint + clamped offset; the three prompts' contour title + pinned footer; 3 tests |
| `scripts/verify-static.py` | the header-palette invariant repointed (twice) |
| `docs/adr/ADR-0170…`, `ADR-0171…`, `ADR-0172…`, `CHANGELOG.md`, the working document, this section | records |

### 9.6 What is still unverified

The layout is asserted in a `TestBackend` at fixed sizes (120×40, 100×20, 200×1), which proves the offsets,
the clamping and the presence of the strings — it does not prove how the row **looks** at 80 columns with
a Cyrillic server name and two planes lit. That is a human check, and §7's list is the one to run: item 1
now also reads the new title row, and a zapret-only machine is the state to look at for `1 SOCKS` on green.

The maintainer supplied two screenshots of the result (`tmp/f-restore.png`, `tmp/t-auxtun.png`) and read
them against the `m` and `f` windows. The `shift+t` prompt had put its heading on a line **inside** the
box, which the comparison exposed immediately: every other window carries its subject in the contour, so
that one modal read as a different kind of screen. It was moved back into the border title, and the
comparison was done against the two windows the maintainer named rather than against an abstract ideal.
