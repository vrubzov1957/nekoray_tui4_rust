# Working document: iteration 95 — router shuffling

> Document status: implementation complete and verified live (iteration 95, committed)
> Started: 2026-11-23 · Last updated: 2026-11-24
> This is the iteration's memory. After context compaction, re-read it in full and compare it with
> `git status`. It describes the working tree, not intentions.

## 1. Task

| # | Task item | Acceptance criterion (verifiable) | State | Evidence |
|---|---|---|---|---|
| 1 | Name the feature router shuffling | Window, settings, help, `P` hint and flashes say "router shuffling"/"shuffle"; `r` is gone (only `e` opens settings) | done | `modal/mod.rs`, `action.rs`, `render.rs`, `app.rs`, `docs/adr/ADR-0247-router-shuffling.md` |
| 2 | Fixed list order with `Off` first | `Off` is row 0, never reorders, non-deletable; stored routers in creation order; selecting never moves a row | done | `profile_manager_rows`, `actor::tests::selecting_a_router_does_not_reorder_the_list` |
| 3 | `Off` is a state of the active row | `routing_off` persisted; `Off` keeps the row id/ports/selection; the `*` sits on `Off`; base state is off | done | migration `0034`, `Profile::off_shape`, `layer_slice::the_off_entry_parks_routing_and_a_capture_remembers_it` |
| 4 | Inbound port selection | Settings lists every active channel; `Space` toggles the inbound set; rules apply only to selected ports | done | `Profile.ports`, `ProfileEdit`, compiler scope test |
| 5 | Shuffle rules: domain → port | Table of `# match pattern → target on`; target is another channel's port, never a node or action | done | `SplitRule { value, negate, target_port }` |
| 6 | Target is every active channel | The dialog offers all active ports, **including** the router's own inbounds; such a rule moves the other inbounds and omits only its own listener | done | `target_ports`, `a_rule_targeting_an_inbound_port_moves_the_other_inbounds` |
| 7 | Domain patterns only | `yandex.ru` = domain + subdomains; `.yandex.ru`/`*.yandex.ru` = subdomains; `ru`/`.ru`/`*.ru` = all `.ru`; no IP/process/package/geo/regex | done | `normalize_domain_pattern`, compiler `domain_suffix` |
| 8 | `has` / `not has` condition | `negate` is a `logical` AND of the scope and the inverted domain (a flat `invert` negates the whole rule and leaks); first match wins; order is priority | done | compiler `scoped_route_rule`, `shuffle_rules_keep_order_and_can_negate`, `J`/`K` |
| 9 | No default target | No "Default"/`otherwise` row, no `final_outbound`/`final_port`; a non-matching flow keeps its own channel | done | domain/DB/API/compiler/TUI cleanup; rendered-screen test asserts the words are absent |
| 10 | No loops, no hangs | The hop enters a private `shuffle-in` entry that never applies the table; a self-target/cycle is a wrong route, not a ring. Negated rules are `logical` so they cannot leak | done | `compile_route_rules_scoped`, `a_shuffle_hop_lands_on_the_private_entry_and_stops`, `shuffle_rules_keep_order_and_can_negate` |
| 11 | Missing target is non-fatal | Red name in `P`; `! missing` in the table; routing continues | done | `router_missing_ports`, `an_active_router_with_a_missing_target_is_red` |
| 12 | Nested `Esc`/`Enter` | Rule dialog → rule table → settings form → list → close | done | `app::router_gesture_tests::esc_walks_up_one_window_at_a_time` |
| 13 | Active router survives `f`/`F` | Capture/restore carries `routing_off`; restore activates the snapshot's router before apply; rollback restores the flag | done | `layer_slice::{restore_of_another_router_activates_it, restore_brings_back_the_saved_router}` |
| 14 | DNS never leaks | `plain_dns` keeps `final: remote`; the shuffle needs no DNS-side rule | done | compiler `primary_dns_routes_remote_queries_through_proxy`, `an_off_router_keeps_the_tuns_dns_on_the_tunnel` |
| 15 | Header `SHUFFLE` only while shuffling | `SHUFFLE` appears only when an unparked router serves ≥1 port | done | `render::tests::the_shuffle_is_named_after_the_channels_only_while_it_applies` |
| 16 | Backup/restore keeps routers | Ports + rules (`negate`/`target_port`) round-trip; pre-shuffle rules are dropped, not fatal | done | `restore_config`, `legacy_export_restores_into_a_real_catalog` |
| 17 | A parked router is deletable | While `Off` is selected, `D` deletes the active row and the next row takes the flag; a routed active row is still refused | done | `actor::tests::a_parked_router_can_be_deleted_and_a_successor_takes_over`, `layer_slice::a_parked_router_can_be_deleted_and_a_routed_one_cannot` |
| 18 | A missing router never blocks a restore | `plan_restore` warns (`ShuffleProfileGone`) instead of refusing; the restore applies with routing off and T11 logs one `warn` line | done | `domain::layer::tests::a_missing_router_is_planned_with_a_warning`, `layer_slice::a_snapshot_whose_router_was_deleted_restores_with_routing_off` |
| 19 | The `Off` row lines up | The same `" {:>2}. "` number column as a stored row | done | `modal::router_row_tests::the_off_row_lines_up_with_the_stored_rows` |

States: `not started` · `in progress` · `partial (remaining: …)` · `done` · `unclear (question: …)` · `not done (reason: …)`

## 2. Initial repository state

- Branch and commit at start: `main` at `2e30136` (iteration 94), clean tree.
- Iteration 95 is one uncommitted change; nothing is committed or pushed.
- The report came from a running build with chain + zapret + WARP, where the old `P` handler let a
  backend refusal end the event loop.
- The first half of the iteration built a profile-router model with modes, a default target and
  action-bearing rules. It was replaced in place by the shuffle model below; the old files and
  sections were removed rather than kept.

## 3. Code map

| File / module | Responsibility | What changed | What to verify |
|---|---|---|---|
| `crates/neko-domain/src/profile.rs` | `Profile`, `SplitRule` | `ProfileMode`/`RuleAction`/`RuleKind` removed; `negate` + required `target_port`; `is_self_target`/`shuffle_targets`; `off_shape` | domain unit tests |
| `crates/neko-store/migrations/0035_router_shuffle.sql` | persistence | rebuild `split_rules` (drop `action`/`kind`, require target, add `negate`); drop `profiles.mode/final_outbound/final_port` | migration on a 34 DB + fresh DB |
| `crates/neko-store/src/actor.rs` | CRUD | new columns; inbound targets stored as ordinary rules; parked-row deletion with a successor; old backup rules dropped | store tests |
| `crates/neko-api/src/{wire,server,client}.rs` | remote contract | `ProfileDraft { name, ports }`; create/update take two arguments | wire/API tests |
| `crates/neko-control/src/app.rs` | service | signatures; activation/edit reapply | control tests |
| `crates/neko-control/src/layer.rs` | snapshots | `routing_off` capture/restore/rollback | `layer_slice` |
| `crates/neko-runtime/src/singbox/compiler.rs` | routing | scoped rules per inbound; negated rules as `logical` scope + inverted domain; private `shuffle-in` entries; target outbounds dialling them; self-target omitted only on its own listener; `final` is the channel's own node; `plain_dns` only | compiler tests |
| `crates/neko-tui/src/{state,app,modal,reducer,render,action}.rs` | the window | shuffle list/settings/dialog; no default row; missing marks; `SHUFFLE` header; help heading | TUI tests |
| `docs/adr/ADR-0247-router-shuffling.md` | decision record | the shuffle contract | review |

## 4. Hypotheses and checks

| # | Hypothesis | How to check | Result | Conclusion |
|---|---|---|---|---|
| H1 | The `P` crash was `?` inside the modal key handler | Read `run` → `handle_modal_key` | every backend error returned from `run` and ended the UI | confirmed |
| H2 | The old profile model cannot express "shuffle to a port" | `ProfileMode`/`RuleAction`/`RuleKind` on `Profile`/`SplitRule` | actions were direct/proxy/block; no required port | confirmed |
| H3 | A self-target must move the other inbounds, not be dropped | the target is a destination, independent of the inbound set | each rule is emitted per inbound; the hop uses the target's private entry, so re-entry cannot loop | confirmed by the live chain ring: flat `invert` leaked the rule, and `to-2081` re-entered the public listener |
| H4 | sing-box supports a negated match | `/Users/user/Dev/sing-box/option/rule.go` has `invert`; `route/rule/rule_default.go` applies it | `invert: true` usable | confirmed |
| H5 | A bare `ru` suffix would match `peru` | suffix is a string suffix | normalise bare labels to `.ru`, so only `*.ru` names match | confirmed by design |
| H6 | Old backups carry rules with no target | `SplitRule` had no required `target_port` before iteration 95 | they cannot be expressed; drop them and keep the profiles | confirmed |

## 5. Work plan

- [x] Step 1 — domain model: shuffle table, conditions, self-target helper
- [x] Step 2 — migrations `0033`/`0034`/`0035` + store CRUD + restore
- [x] Step 3 — API and control signatures
- [x] Step 4 — compiler: per-inbound scoped shuffle, `invert`, no default, no loop
- [x] Step 5 — TUI: list, settings form, inbound list, shuffle table, dialog
- [x] Step 6 — tests, docs (ADR/CHANGELOG/report), verification counts

## 6. Decisions and assumptions

- **A router is the active row only.** One router applies at a time; the list's `Off` parks it.
- **`Off` is a flag on the active row, not the absence of one.** Parking keeps the id, the inbound
  set and the remembered node. A parked active row is deletable (it is memory, not the plan); a
  routed one is refused. Losing a router never blocks a snapshot restore: it applies with routing
  off and logs one `warn` line at the end.
- **The target is any active channel, independent of the inbound set.** A target on an inbound port
  is a real redirect from the other inbounds; only the listener it names omits it. The structural
  guard is different: the hop dials the target's **private** `shuffle-in` entry, which has one rule
  (its own upstream) and no table, so a flow is shuffled at most once. The private entries exist
  only while rules are emitted, so `Off` compiles the pre-router shape byte for byte.
- **A negated rule is a `logical` AND of scope and inverted domain.** sing-box's `invert` negates
  the whole rule; a flat `{inbound, domain_suffix, invert}` leaks onto every other listener (the
  live AUX loop). The logical form is one object and keeps first-match order.
- **No mode.** A non-matching flow is unchanged by definition, so `global/direct/block` have no
  meaning in a shuffle table. The stored `mode`/`final_outbound` columns are dropped.
- **Rule matching is suffix-only.** No IP, process, package, geosite, geoip, keyword or regex. The
  stored string encodes apex vs subdomains vs TLD.
- **DNS stays on the tunnel.** `plain_dns` (`final: remote`) is the only resolver block; the shuffle
  is decided from the destination name.

## 7. Verification log

| Date | Command | Result | Notes |
|---|---|---|---|
| 2026-11-23 | `cargo test -p neko-tui --lib` (pre-pivot) | 464 passed | old model |
| 2026-11-23 | `cargo test -p neko-store` (pre-pivot) | 67 passed | old model |
| 2026-11-24 | `cargo test -p neko-domain --lib` | 219 passed | final model |
| 2026-11-24 | `cargo test -p neko-store --lib` | 69 passed | includes the `0035` upgrade test and parked deletion |
| 2026-11-24 | `cargo test -p neko-tui --lib` | 468 passed | gestures + rendered screens + `Off` alignment |
| 2026-11-24 | `cargo test -p neko-control --lib` | 203 passed, 1 ignored | — |
| 2026-11-24 | `cargo test -p neko-control --tests` | 67 passed, 1 ignored | chain 18, LAN 6, layer 23, recovery 2, WARP 11, Zapret 7; `mega_live` ignored |
| 2026-11-24 | `cargo test -p neko-runtime --lib` | 544 passed, 4 failed | the pre-existing `zapret::lan_relay` failures (`127.0.0.2`, os error 49) |
| 2026-11-24 | `cargo test -p neko-api -p neko-import -p neko-platform` | 19 + 273 + 141 passed | — |
| 2026-11-24 | `cargo test -p neko-runtime --test chain_golden --test zapret_argv_parity --test zapret_toml_golden` | 15 + 3 + 7 passed | live suites remain ignored by design |
| 2026-11-24 | `cargo fmt --all -- --check` | passed | — |
| 2026-11-24 | `python3 scripts/verify-static.py` | 308 passed, 0 failed, 1 warned | the warning is the pre-existing build-cache check |
| 2026-11-24 | live AUX Clash API (`GET 127.0.0.1:9099/connections`) | proved the flat-`invert` leak | a rule written for `aux-socks-in-1` matched `aux-socks-in-2`: `!(inbound=aux-socks-in-1 domain_suffix=.ru) => route(to-2081)` |
| 2026-11-24 | sing-box 1.14.4, two listeners, logical `and` | passed | scoped non-`.ru` → blocked; `.ru` → direct; the other listener untouched |
| 2026-11-24 | `just package-macos` | staged | the release bundle carries the private entries and the logical rule |
| 2026-11-24 | live run of the staged bundle (`just run-package`) | passed | `primary-2.json`/`aux-2.json` carry the `logical` AND rule, `shuffle-in` entries and `to-2081 → 20002`; `/connections` settled at 2 (AUX) and 4 (Primary) instead of 13 798, with no `shuffle-in → to-2081` chain |
| 2026-11-24 | `cargo clippy … --all-targets` | no new findings | the base's unrelated warnings remain |
