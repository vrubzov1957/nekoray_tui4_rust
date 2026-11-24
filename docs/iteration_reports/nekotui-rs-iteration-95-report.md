# Iteration 95 report: router shuffling

**Project:** NekoTUI Rust · **Date:** 2026-11-24 · **Working document:** `docs/working/nekotui-rs-iteration-95-working.md`

## Status

**SUCCESS**

The `P` window is now **router shuffling**: a list of inbound ports whose traffic the router may
touch, and an ordered table of `domain → another port` rules. A rule whose condition matches sends
the flow out through the channel listening on that port; a flow no rule matches keeps the port it
dialled. There is no mode, no default target and no `direct`/`block`/`proxy` action left in the
object, the database, the API, the compiler or the window.

The name was carried through the interface in this pass: the window, its settings screen, the help
heading and the flashes all say **router shuffling** / **shuffle**, and the decision record is
`docs/adr/ADR-0247-router-shuffling.md`.

## What was done

1. **The rule target is every active channel, including an inbound port** — **done**.
   `target_ports()` no longer subtracts the router's own inbound set: the target is a destination,
   chosen independently of the scope. Choosing an inbound port is the normal case — the rule moves
   the **other** inbounds and says nothing to its own listener. Evidence:
   `app::router_gesture_tests::the_rule_dialog_toggles_the_condition_and_cycles_the_target`,
   `modal::router_modal_render_tests::an_inbound_target_is_ordinary_and_a_missing_target_is_marked`.
2. **The inbound set is the whole scope** — **done**. The settings form lists every active channel
   (Primary, AUX, third level, whatever the plan offers); the checked rows are the only listeners
   that receive the rules. Every other listener keeps its own upstream. Evidence:
   `migrations`/store round-trip tests,
   `compiler::tests::a_routers_rules_are_scoped_to_the_ports_it_serves`.
3. **A rule is `has`/`not` + a domain pattern + a target port** — **done**. A positive rule is
   `inbound + domain_suffix → to-<port>`. A negated rule is a `logical` **and** of the scope and the
   inverted domain, because sing-box's `invert` negates the whole rule and a flat form leaks onto
   every other listener — measured on 1.14.4 with the Clash API
   (`!(inbound=aux-socks-in-1 domain_suffix=.ru)` matched `aux-socks-in-2`). The first match wins and
   the table's order is the priority (`J`/`K`). Evidence:
   `compiler::tests::{shuffle_rules_keep_order_and_can_negate,
   a_rule_targeting_an_inbound_port_moves_the_other_inbounds}`.
4. **Domain suffixes only** — **done**. `yandex.ru` covers the domain and its subdomains;
   `.yandex.ru`/`*.yandex.ru` cover subdomains only; `ru`/`.ru`/`*.ru` cover every `.ru` name. No IP,
   process, package, geosite, geoip, keyword or regex matcher exists. Evidence:
   `normalize_domain_pattern` tests and the compiler's `domain_suffix` assertions.
5. **No default target** — **done**. The `Default`/`otherwise` row, `final_outbound`, `final_port`,
   `ProfileMode` and `RuleAction` are gone. On a served listener the compiler emits only the matching
   rules, and the process's own `final` is the channel's own node. Evidence:
   `compiler::tests::a_router_with_no_ports_routes_nothing`,
   `modal::router_modal_render_tests::the_settings_screen_shows_the_form_and_the_shuffle_table`
   (asserts `Default`/`otherwise`/`Mode` are absent).
6. **A self-target cannot loop, but it is not dropped** — **done**. A rule whose target is also an
   inbound is emitted on every inbound **except** that target's listener. `not .ru → 2081` with
   `2080` and `2081` both inbound therefore moves 2080's traffic to the channel on 2081, and a flow
   that arrived on 2081 keeps its own channel. Evidence:
   `compiler::tests::a_rule_targeting_an_inbound_port_moves_the_other_inbounds`,
   `domain::profile::tests::a_self_target_is_not_a_missing_channel`.

6a. **The hop enters a private listener** — **done**. While the router emits rules, every channel
   binds a loopback-only `shuffle-in` SOCKS entry on an internal `chain`-window port; its only rule
   is that channel's own upstream. `to-<port>` dials it, so a flow is shuffled at most once and no
   rule — self-target, cycle or overlapping pattern — can re-enter the table. The entries exist
   only while routing is on and disappear from a parked plan. The coordinator allocates and
   remembers them like `mega-in`. Evidence:
   `compiler::tests::{a_shuffle_hop_lands_on_the_private_entry_and_stops,
   a_channel_the_router_does_not_serve_still_gets_a_private_entry,
   the_seal_follows_the_private_port_a_rule_dials}`,
   `ports::tests::the_shuffle_in_allocator_reuses_its_previous_answer`,
   `coordinator::tests::shuffle_entries_follow_the_rules_and_are_remembered`.
7. **`Off` is row 0 and the base state** — **done**. It is persisted as `routing_off` on the active
   row, so parking keeps the router's id, its inbound set and its remembered node. The `*` moves to
   `Off`; selecting a router dials it back in. Fresh and upgraded databases start parked. Evidence:
   `modal::router_row_tests::the_off_row_is_first_and_takes_the_star_while_parked`,
   `neko-control/tests/layer_slice.rs::the_off_entry_parks_routing_and_a_capture_remembers_it`.
8. **The settings screen is three entered sections** — **done**. The form (name, inbound door, rules
   door, save), the inbound list and the always-visible shuffle table. `Enter` enters a half, `Esc`
   returns one level, the cursor is a full-width highlight, `Space` toggles, `a` adds, `Enter` edits,
   `d` deletes and `J`/`K` reorder. Only `e` opens settings; `r` and its hint are gone. Evidence:
   `app::router_gesture_tests::{esc_walks_up_one_window_at_a_time,
   the_ports_row_opens_the_port_list_and_esc_returns_to_it}`,
   `modal::router_modal_render_tests::the_entered_port_section_says_how_to_toggle_and_the_rules_stay_visible`.
9. **The target list is independent of the inbound list** — **done**. The dialog allows any active
   channel and explains what an inbound target does: it moves the other inbounds, and its own
   listener keeps its channel. Evidence: the dialog render and
   `compiler::tests::a_rule_targeting_an_inbound_port_moves_the_other_inbounds`.
10. **A missing target stays a warning** — **done**. The active router's name is red, the row says
    `! missing`, and every other destination keeps routing. Evidence:
    `modal::router_row_tests::an_active_router_with_a_missing_target_is_red`,
    `state::router_tests::a_missing_target_is_named_only_while_the_runtime_is_up`.
11. **A backend refusal cannot end the interface** — **done**. A refused switch, a refused rule write
    and a dead target are sentences in the window they came from. Evidence:
    `app::router_gesture_tests::{a_refused_router_switch_stays_in_the_window,
    a_refused_rule_toggle_reopens_the_stored_copy}`.
12. **DNS never leaves the tunnel** — **done**. `plain_dns` keeps `final: remote`; the shuffle needs
    no DNS-side rule and an `off` router removes rules, not the channel's resolver. Evidence:
    `compiler::tests::primary_dns_routes_remote_queries_through_proxy`,
    `an_off_router_keeps_the_tuns_dns_on_the_tunnel`.
13. **Snapshots carry the router and its posture** — **done**. `RuntimeLayer.profile_id` and
    `routing_off` are captured and restored together; a failed apply rolls the previous row and flag
    back. Evidence: `layer_slice::restore_of_another_router_activates_it`,
    `restore_brings_back_the_saved_router`.
14. **Old rules are dropped, not misread** — **done**. Migration `0035` rebuilds `split_rules` around
    a required `target_port` and `negate`, drops `action`/`kind`, and removes `mode`,
    `final_outbound` and `final_port` from `profiles`; rows with no target are deleted. The legacy
    backup drops them too and says how many. Evidence:
    `migrations::tests::the_router_shuffle_step_keeps_profiles_and_expressible_rules`,
    `legacy_backup::tests::legacy_export_restores_into_a_real_catalog`.
15. **The interface is renamed to router shuffling** — **done**. Window title, settings title, help
    heading, `P` hint and flashes; the ADR file is `ADR-0247-router-shuffling.md`. Evidence: the
    render tests above, `action::HotkeyContext::title`, and the help window.
16. **A parked router can be deleted** — **done**. While `Off` is selected the active row is memory,
    not the plan: `D` deletes it and the next row takes the active flag in one transaction, with the
    parked flag untouched. A routed active row is still refused. Evidence:
    `store::actor::tests::a_parked_router_can_be_deleted_and_a_successor_takes_over`,
    `layer_slice::a_parked_router_can_be_deleted_and_a_routed_one_cannot`.
17. **A deleted router never blocks a restore** — **done**. `plan_restore` no longer has a profile
    refusal: the connections are the snapshot's subject, and the router is a property of the run. A
    missing row becomes a `ShuffleProfileGone` warning; `run_restore` skips the switch, applies with
    routing off, and T11 writes the outcome as one yellow `warn` line at the end. Evidence:
    `domain::layer::tests::a_missing_router_is_planned_with_a_warning`,
    `layer_slice::a_snapshot_whose_router_was_deleted_restores_with_routing_off`.
18. **The `Off` row lines up with the stored rows** — **done**. It is numbered with the same
    `" {:>2}. "` column as a stored router, so the marker and the name start where the other rows'
    do. Evidence: `modal::router_row_tests::the_off_row_lines_up_with_the_stored_rows`.

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-domain/src/profile.rs` | modified | `SplitRule { value, negate, target_port }`; `Profile::is_self_target`/`shuffle_targets`; `off_shape`; `ProfileMode`/`RuleAction`/`RuleKind` removed |
| `crates/neko-store/migrations/0035_router_shuffle.sql` | new | rebuild `split_rules`, drop the mode/final columns |
| `crates/neko-store/migrations/0033_router_ports_and_targets.sql`, `0034_router_off.sql` | new | the inbound set and the parked flag, kept as their own steps |
| `crates/neko-store/src/{actor,migrations,profiles}.rs` | modified | shuffle CRUD, inbound targets stored as real rules, parked-row deletion with a successor, schema 35, upgrade test |
| `crates/neko-api/src/{wire,client,server}.rs` | modified | `ProfileDraft { name, ports }`; create/update take two arguments |
| `crates/neko-control/src/{app,layer,legacy_backup}.rs` | modified | plan/reapply with `routing_off`; parked deletion; snapshot restore with a missing router; legacy rules dropped with a count |
| `crates/neko-control/tests/*.rs` | modified | the new signatures and the shuffle expectations |
| `crates/neko-runtime/src/singbox/compiler.rs` | modified | per-inbound scoped rules, `logical` scope + inverted domain, private `shuffle-in` entries, target outbounds dialling them, per-listener self-target omission, no default, `plain_dns` |
| `crates/neko-runtime/tests/{chain_golden,chain_live}.rs` | modified | fixtures without the removed fields |
| `crates/neko-tui/src/state.rs` | modified | modal variants (`ProfileEdit`, `SplitRuleEdit`), `routing_off`, candidate/listening/missing helpers |
| `crates/neko-tui/src/app.rs` | modified | list/settings/dialog handlers, `persist_rule_table`, gesture tests |
| `crates/neko-tui/src/modal/mod.rs` | modified | `Off` row, inbound list, shuffle table, rule dialog, render tests |
| `crates/neko-tui/src/{action,reducer,render,layer_view}.rs` | modified | `SHUFFLE` header, `P` hint and help title, action routing; dead profile refusals removed |
| `docs/adr/ADR-0247-router-shuffling.md` | new | the contract |
| `CHANGELOG.md` | modified | iteration 95 entry |
| `Cargo.toml`, `Cargo.lock` | modified | version `0.1.95` |
| `docs/working/nekotui-rs-iteration-95-working.md` | new | iteration memory |
| `docs/iteration_reports/nekotui-rs-iteration-95-report.md` | new | this report |

## Key decisions

- **A router is a shuffle table.** Inbound ports + ordered `domain → port` rules; nothing else. No
  mode, no default target, no rule kind — `docs/adr/ADR-0247-router-shuffling.md`.
- **A non-match is the identity.** A flow no rule matches keeps the channel it dialled, so
  `direct`/`block`/`proxy` would each be a second way to say the same thing — ADR-0247.
- **The target is any active channel.** It is chosen independently of the inbound set; a target on
  an inbound port is a real redirect from every other inbound, and the one listener it names omits
  it. The structural guard is the target's private `shuffle-in` entry, which never applies the
  table — ADR-0247. Negated rules are `logical` ANDs so they cannot leak to other listeners.
- **`Off` is a flag on the active row**, not a deleted row: parking must not cost the user the ports,
  the name or the remembered node — ADR-0247.
- **Domain suffixes are the only matcher**, and the stored text encodes apex vs subdomain vs TLD.
  There is no geo/process/keyword surface left to explain — ADR-0247.
- **One router at a time.** "These ports shuffled, the rest untouched" is exactly one active row
  with an inbound set — ADR-0247.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo test -p neko-domain --lib` | passed | 219 tests, 0 failures |
| `cargo test -p neko-store --lib` | passed | 69 tests, 0 failures |
| `cargo test -p neko-tui --lib` | passed | 468 tests, 0 failures |
| `cargo test -p neko-control --lib` | passed | 203 tests, 0 failures, 1 ignored |
| `cargo test -p neko-control --tests` | passed | 18 chain, 6 LAN, 23 layer, 2 recovery, 11 WARP, 7 Zapret; `mega_live` 1 ignored |
| `cargo test -p neko-runtime --lib` | failed | 544 passed, 4 failed — the pre-existing `zapret::lan_relay` tests (`127.0.0.2`, os error 49) |
| `cargo test -p neko-runtime --test chain_golden --test zapret_argv_parity --test zapret_toml_golden` | passed | 15 + 3 + 7; five `chain_live`, one WARP and one xhttp live test are ignored |
| `cargo test -p neko-api -p neko-import -p neko-platform` | passed | 19 + 273 + 141, 0 failures |
| `cargo test -p nekotui -p nekotui-helper -p nekotuid -p xtask` | passed | 16 + 10 + 5 + 21, 0 failures |
| `cargo fmt --all -- --check` | passed | — |
| `python3 scripts/verify-static.py` | passed | 308 passed, 0 failed, 1 warned (generated build caches, pre-existing) |
| `cargo clippy -p neko-domain -p neko-store -p neko-control -p neko-api -p neko-runtime -p neko-tui --all-targets` | no new findings | the base's unrelated warnings remain |

**Pre-existing errors** (not regressions):
- Four `zapret::lan_relay` tests bind `127.0.0.2`, which this machine refuses with `os error 49`
  (`AddrNotAvailable`): `a_forwarder_carries_a_connection_to_the_loopback_port`,
  `dropping_a_forwarder_frees_the_port`, and the two publisher tests.
- `verify-static.py` keeps its one pre-existing warning about generated build caches.

**Fixed errors and their regression tests** (test failed before the fix):
- A backend refusal used to end the event loop — `a_refused_router_switch_stays_in_the_window`,
  `a_refused_rule_toggle_reopens_the_stored_copy`: `crates/neko-tui/src/app.rs`.
- A rule targeting an inbound port used to be dropped along with its outbound, so `not .ru → 2081`
  did nothing when 2081 was also an inbound. The live catalog had exactly that (`router1` with
  `[2080, 2081, 2083, 2085]`, rule `.ru`/not → 2081), and the generated `primary-1.json`/`aux-1.json`
  carried no `domain_suffix` rule at all. Now emitted on every listener except 2081 —
  `a_rule_targeting_an_inbound_port_moves_the_other_inbounds`:
  `crates/neko-runtime/src/singbox/compiler.rs`.
- **The live chain ring was a flat `invert`.** `{inbound:["aux-socks-in-1"], domain_suffix:[".ru"],
  invert:true}` negates the whole rule in sing-box, so the Clash API on the running AUX showed
  `!(inbound=aux-socks-in-1 domain_suffix=.ru) => route(to-2081)` matching `aux-socks-in-2` and the
  private entry as well. A negated rule is now a `logical` **and** of the scope and the inverted
  domain (`shuffle_rules_keep_order_and_can_negate`,
  `a_rule_targeting_an_inbound_port_moves_the_other_inbounds`). Verified on 1.14.4: the logical
  form blocks only the scoped non-`.ru` flow and leaves `.ru` and the other listener alone.
- **The hop re-entered the public listener.** `to-<port>` dialled the target's public SOCKS port,
  which applies the table. Every served channel now has a private `shuffle-in` entry whose only rule
  is its own upstream; `to-<port>` dials that (`a_shuffle_hop_lands_on_the_private_entry_and_stops`).
  The entries exist only while the router emits rules.
- A legacy rule with no target used to break the restore — `a_rule_with_no_target_is_dropped`
  and `legacy_export_restores_into_a_real_catalog`.
- `D` on the parked `Default` row used to refuse because the row was active —
  `a_parked_router_can_be_deleted_and_a_successor_takes_over`.
- A snapshot of a deleted router used to refuse with `NoProfile` —
  `a_snapshot_whose_router_was_deleted_restores_with_routing_off`.
- The `Off` row used to start one column left of the stored rows —
  `the_off_row_lines_up_with_the_stored_rows`.

**Live verification** (packaged bundle, the maintainer's catalog: `router1`, ports
`[2080, 2081, 2083, 2085]`, rule `.ru`/not → 2081):

- `primary-2.json`: `socks-in` 2080, `chain-in` 20000, `shuffle-in` 20001 (loopback);
  `to-2081` dials `server_port: 20002`; the only domain rule is
  `{"type":"logical","mode":"and","rules":[{"inbound":["socks-in"]},{"domain_suffix":[".ru"],"invert":true}]}`
  — no flat `invert` at the top level.
- `aux-2.json`: one `aux-shuffle-in-N` per channel (20003, 20002, 20004, all `127.0.0.1`); the
  rule is emitted for `aux-socks-in-1` and `aux-socks-in-3` and **omitted** for `aux-socks-in-2`,
  the listener it targets; the sidecar `resolve` rule covers `["socks-in", "shuffle-in"]`.
- Live `/connections` after the fix: AUX 2 entries (chain `aux-proxy-2`), Primary 4 (chains
  `to-2081` and `proxy`). Before the fix the same AUX held 13 798 entries, all
  `!(inbound=aux-socks-in-1 domain_suffix=.ru) => route(to-2081)`.

## Commands

```bash
# build the release bundle that carries the fix
just package-macos

# run the staged bundle against the real catalog
just run-package

# the checks in the table above
cargo test -p neko-runtime --lib
cargo test -p neko-runtime --test chain_golden --test zapret_argv_parity --test zapret_toml_golden
cargo test --workspace --no-fail-fast --exclude neko-runtime
cargo fmt --all -- --check
cargo clippy -p neko-domain -p neko-store -p neko-control -p neko-api -p neko-runtime -p neko-tui --all-targets
python3 scripts/verify-static.py

# live check: the generated plans and the connection table
python3 -m json.tool /var/folders/8p/*/T/NekoTUI-501/primary/primary-2.json
curl -s http://127.0.0.1:9099/connections
```

**Manual verification:**
1. Start the packaged app with the router active (`P`, `router1`, ports 2080/2081/2083/2085, the
   `.ru`/`not` rule targeting 2081).
2. `curl -x socks5h://127.0.0.1:2080 https://2ip.io` — the address of the channel on 2081.
3. `curl -x socks5h://127.0.0.1:2080 https://yandex.ru` — stays on the 2080 channel.
4. `curl -x socks5h://127.0.0.1:2081 https://2ip.io` — stays on the 2081 channel.
5. `curl -s http://127.0.0.1:9099/connections` — a handful of entries, no growth, and no chain that
   starts at a `shuffle-in` entry and ends in `to-2081`.

## Not done and limitations

none

## Notes for the next iteration

- **Deliberate non-goals are scope, not gaps.** TUN-wide shuffling, non-domain matchers and a live
  run on Windows/Linux are excluded on purpose: `docs/adr/ADR-0247-router-shuffling.md` (`## Decision`,
  `## Alternatives rejected`).
- **Orphaned sidecars survive a force-killed app.** After the maintainer stopped the previous run, 12
  `xray run` processes stayed alive with `PPID 1`, the oldest for 2 h 23 min, holding their loopback
  ports. The next run happened to take other ports, so nothing broke, but a restart that reuses a
  port would fail to bind. A reaper (or a parent-death signal) is a candidate for the next iteration.
- **The flat-`invert` class is worth a compiler-level guard.** A future rule shape that mixes a scope
  with `invert` must be compiled as a `logical` AND; a test that asserts "no rule carries both
  `inbound` and `invert` at the top level" would catch a regression mechanically.
- The private `shuffle-in` ports come from the `chain-in` window and are remembered like `mega-in`;
  if the window is ever widened or narrowed, the allocator's tests are the place to re-check that no
  private port can collide with a public one.
