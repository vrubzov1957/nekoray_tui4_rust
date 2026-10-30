# Working document: iteration 65 — TUN on an AUX channel (`shift+t`)

> Document status: in progress
> Started: 2026-10-30 09:10 · Last updated: 2026-10-30 09:10
> This is the iteration's memory. After context compaction, re-read it in full and compare it with
> `git status`. It must describe the real state of the working tree, not intentions.

## 1. Task

The TUN plane captures the whole machine and hands the traffic to **one** connection. Today that
connection is always the Primary, through a dedicated `tun-bridge-in` listener on the Primary's own
sing-box (`neko-domain::ports::tun_bridge_port`, `ADR-0132`). The assignment extends the **choice of
where the TUN exits** — nothing about the capture itself, nothing about the AUX channels, nothing
about chain mode.

| # | Task item | Acceptance criterion (verifiable) | State |
|---|---|---|---|
| 1 | TUN can exit through an AUX channel, including a chained AUX | `DesiredRuntime.tun_aux_port` selects the channel; the compiled TUN slot's `proxy` outbound is `127.0.0.1:<aux port>`; `compile_plan` test asserts it for a plain and for a chained AUX | not started |
| 2 | `shift+t` is the key | `map_key(Char('T')) == Action::TunAux`; registry row `shift+t`; Russian `Е` maps too; `T` was unbound before | not started |
| 3 | The gesture is about the **cursor's server** in the active group | the modal names address, port, name (≤ 24 chars) and the group; both modal states are composed from the snapshot at keypress | not started |
| 4 | No AUX for that server → modal that only `Esc` closes, naming `+` / `shift+<n>` | `ModalState::TunAuxNeedsAux`; `Enter` does nothing | not started |
| 5 | AUX exists → confirm; `Enter` starts TUN on it | `ModalState::TunAuxConfirm` → `PlaneIntent::TunAux { server_id }` → `POST /v1/runtime/tun/aux` | not started |
| 6 | TUN on (either target) → `t` and `shift+t` both just turn it off | `Action::TunAux` short-circuits to `TunToggle` when `state.tun_active()`; the daemon clears the target on every disable | not started |
| 7 | Switching the AUX server keeps TUN; removing the last connection on that port turns TUN off | the target is a **port**, not a server id: `shift+<n>` replaces the occupant of the same port; `normalize` drops TUN when no non-Primary member holds the port | not started |
| 8 | Existing hung-TUN protection applies to an AUX TUN too | the TUN slot, its supervisor and `detect_runtime_exit` are target-agnostic — verify by reading, no new code | not started |
| 9 | `m` window names the TUN's target (server + local SOCKS port), Primary included | a `TUN` row in the "Runtime slots / AUX channels" block | not started |
| 10 | `F`/`f` snapshot round-trips an AUX TUN; an old layer falls back to Primary TUN **with a log line** | `RuntimeLayer.tun_slot`; `LAYER_SCHEMA_VERSION` 1 → 2 with 1 accepted as legacy; `plan_restore` P13 branches on the target; a legacy layer warns and logs | not started |
| 11 | zapret is not a TUN target; the refusal is a modal | `ModalState::TunAuxZapret` on a strategy row, naming the exit's SOCKS port | not started |
| 12 | Nothing that works today changes | `t` on a Primary-only runtime renders the byte-identical TUN config (golden test), the layer schema reads v1 rows, chain and WARP untouched | not started |

States: `not started` · `in progress` · `partial (remaining: …)` · `done` · `unclear (question: …)` · `not done (reason: …)`

## 2. Initial repository state

- Branch `main`, commit `6f27b09` ("docs: fix docs"), working tree **clean**, one stash entry
  (`git stash list` — not mine, left alone).
- Previous iteration 64 = launch scripts for a staged bundle (`ADR-0168`); nothing in flight.
- Disk: 97 % full, 13 GiB free, `target/` 834 MiB — enough for an incremental build, no clean needed.

## 3. Code map

| File / module | Responsibility | What to change | What to verify |
|---|---|---|---|
| `crates/neko-domain/src/runtime.rs` | `DesiredRuntime`, `normalize`, role helpers | new `tun_aux_port: Option<u16>`; `normalize` keeps the invariant "the target is a live non-Primary member of this plan" | unit tests for the invariant |
| `crates/neko-runtime/src/singbox/compiler.rs` | the plan's three configs | `compile_plan` resolves the TUN's upstream port; `tun_config` takes it; the bridge inbound exists only for a Primary TUN | new golden tests + the existing `chain_golden` must stay green |
| `crates/neko-runtime/src/coordinator.rs` | apply, ports, supervision | **no logic change expected** — `assign_missing_ports` runs before `compile_plan`, the slot order is Primary → AUX → TUN, `detect_runtime_exit` is target-agnostic | read + `cargo test` |
| `crates/neko-control/src/app.rs` | `toggle_tun`, apply, plan edits | `toggle_tun` sets/clears the target; new `toggle_tun_aux`; every `DesiredRuntime` literal preserves the field | service tests |
| `crates/neko-api/src/{client,server}.rs` | HTTP surface | `POST /v1/runtime/tun/aux` + client arm | route test |
| `crates/neko-tui/src/action.rs` | the binding registry | `Action::TunAux`, `bind!("shift+t", …)` | registry test |
| `crates/neko-tui/src/input.rs` | key mapping | `Char('T')` → `TunAux` (and `Е` via the Russian table) | mapping test |
| `crates/neko-tui/src/state.rs` | `ModalState`, predicates | three modal variants; `tun_active()` no longer requires a Primary | predicate tests |
| `crates/neko-tui/src/app.rs` | key handling, plane intents | `Action::TunAux` arm, `PlaneIntent::TunAux`, confirm handling | — |
| `crates/neko-tui/src/modal/mod.rs` | rendering | three modal bodies; the `TUN` row in the `m` window | manual |
| `crates/neko-domain/src/layer.rs` | the layer's shape and `plan_restore` | `tun_slot`, `LAYER_SCHEMA_VERSION = 2`, I-1 accepts 1 as legacy, P13 branches | layer tests |
| `crates/neko-store/src/layer.rs` | one row, read whole | nothing structural — the version check already refuses only *newer* rows | store tests |
| `crates/neko-control/src/layer.rs` | capture, `build_target`, restore | capture `tun_slot`, restore it, log the legacy fallback | slice tests |

## 4. Hypotheses and checks

| # | Hypothesis | How checked | Result | Conclusion |
|---|---|---|---|---|
| H1 | The TUN is a separate sing-box whose only upstream is the `proxy` SOCKS outbound, so pointing it at another port is enough | `compiler.rs:493-509` — `outbounds[0]` is `socks → 127.0.0.1:bridge_port`, `final` = profile final | read | **confirmed** — the TUN's capture is independent of its exit |
| H2 | An AUX process already exposes a SOCKS inbound that routes to its own outbound | `compile_aux`: `{"inbound":[aux-socks-in-N],"outbound":aux-proxy-N}`; `final: direct` | read | **confirmed** — no new inbound is needed; the AUX port *is* a bridge |
| H3 | A chained AUX keeps working when something other than a client dials its port | the hop lives on the **outbound** (`set_detour`), not on the inbound | read | **confirmed** — TUN → aux port → `aux-proxy-N` → `detour` → `chain-in` |
| H4 | The TUN's own packets cannot re-enter the TUN | `process_path` rule lists every engine binary + the daemon; all three slots are the same binary | read (`coordinator.rs:1255-1274`) | **confirmed** |
| H5 | A zapret exit can be a TUN target without a loop | the container's egress is the host's route lookup; the bypass is `exclude_interface` (Linux) / `pf route-to` (macOS) / **nothing** (Windows); the maintainer measured that the separation does not work in practice on macOS | maintainer's report + `ADR-0055` Decision 1 table | **rejected** — refuse with a modal (task item 11) |
| H6 | `normalize` is the right place for "the target must still exist" | it is the invariant keeper, called by both `compile_plan` and `apply` | read | **confirmed** |
| H7 | The layer can gain the target without breaking saved snapshots | `read_singleton` refuses only `schema_version > LAYER_SCHEMA_VERSION`; `integrity` I-1 demands equality | read (`neko-store/src/layer.rs:65`, `layer.rs:190`) | **confirmed with a change** — bump to 2 and accept 1 |
| H8 | Why the bridge port exists at all, and whether an AUX port is its equal | read `single_config`'s bridge arm and `compile_aux`'s rule list | `single_config` binds `tun-bridge-in` and adds `{"inbound":["tun-bridge-in"],"outbound":"proxy"}` **before every user split rule** (`CD-06`); `compile_aux` carries **no** split rules and its only rule is `{"inbound":[aux-socks-in-N],"outbound":[aux-proxy-N]}` | **confirmed** — the bridge is "a dedicated inbound whose route cannot be re-routed by a user rule". The AUX process has no user rules at all, so its own port is the exact functional equivalent, not an approximation |
| H9 | The TUN's dial to `127.0.0.1:<port>` cannot re-enter the TUN — for *any* port | `sing-tun@v0.9.3` `tun_rules.go:109-140` (`BuildAutoRouteRanges`) and `tun.go:60` | macOS `auto_route` installs eight sub-ranges starting at **`1.0.0.0/8`** — `0.0.0.0/8`, which holds `127.0.0.1`, is deliberately **not** routed into the tun; Linux puts the tun's routes in a separate table behind an `ip rule` at `DefaultIPRoute2RuleIndex = 9000`, above the `local` table's priority 0, which owns `127.0.0.0/8`; Windows uses longest-prefix match and the loopback interface's on-link `127.0.0.0/8` beats the tun's `/0` | **confirmed** — the safety of the loopback dial is a property of the *address*, not of the port number, so `2208` and `2083` are equally safe. This is the answer to "the bridge port was added for a reason": the reason is the split-rule shield, not the loopback |
| H10 | A custom base port breaks nothing in the new path | `tun_bridge_port(base)` (`ADR-0132`) exists because the bridge is bound **beside** the AUX block; an AUX TUN binds nothing new | `ports.rs:148-155`, `chain_reserved_ports` (`app.rs:7791`) still reserves the bridge | **confirmed** — the collision rule is untouched; the TUN's upstream is an already-bound member port, so a custom base changes only which number it is |

## 5. Work plan

- [x] 1. Domain: `DesiredRuntime.tun_aux_port` + `normalize` invariant + tests; fix every literal.
- [x] 2. Compiler: TUN upstream resolution + `tun_config` argument + tests.
- [x] 3. Control: `toggle_tun` semantics, `toggle_tun_aux`, preserve the field in every plan edit.
- [x] 4. API: route, client, parity.
- [x] 5. TUI: action, binding, key, three modals, confirm path, `tun_active`, `m` window.
- [x] 6. Layer: `tun_slot`, version 2 with 1 as legacy, capture/restore/`build_target`, log line.
- [x] 7. Docs: `ADR-0169`, `CHANGELOG`, working doc, report.
- [x] 8. Checks: fmt, check (both feature sets), test, clippy attribution, `verify-static.py`.
- [x] 9. **Visual pass after the first review** (report §9): the title row rebuilt from segments, `HeaderMode`
      reduced to colour, a zapret exit counted as a channel, the footer reordered, the `?` screen made
      scrollable, and the three `shift+t` prompts given a heading and a pinned key row. Records:
      `ADR-0170`, `ADR-0171`, `ADR-0172`.

## 6. Decisions, risks, must-not-break

- **Decision (D1):** the TUN target is a **port**, not a server id. `shift+<n>` on another server
  replaces the occupant of that port in one apply, so a TUN bound to the port survives the switch;
  removing the occupant leaves no member holding the port and `normalize` turns TUN off. A server id
  would have to be rewritten by every plan edit and would break the switch the maintainer asked for.
- **Decision (D2):** the AUX channel is its own bridge. The Primary has a *dedicated* `tun-bridge-in`
  port because `socks-in` also serves the user and carries user split rules; the AUX process has no
  split rules at all and its one rule is "this inbound → this outbound", so the AUX's own SOCKS port
  is already exactly what the bridge is for. No new port, no new inbound, nothing to allocate.
- **Decision (D3):** the bridge inbound is compiled **only** for a Primary TUN, so an AUX TUN leaves
  2208 unbound — the port's existence is not a second, silent claim about where the TUN exits.
- **Decision (D4):** zapret is refused as a TUN target. The container's egress is captured by the
  host's TUN on this machine (the separation was attempted and did not work), and a TUN whose exit is
  the container whose traffic it captured is a loop that never reaches the network. The modal names
  the exit's SOCKS port, which is the supported way to send a client through a strategy.
- **Decision (D5):** `LAYER_SCHEMA_VERSION` 1 → 2, and `integrity` accepts 1 as **legacy**: a v1
  layer cannot name a target, so its TUN is a Primary TUN — the only thing it could have meant. The
  restore says so in the log and in the report's warnings. No saved snapshot is lost.
- **Risk:** a `DesiredRuntime` literal that forgets the new field silently turns an AUX TUN into a
  Primary TUN. Mitigated by `normalize` (the target must be a member) and by compiling every literal
  by hand — the compiler is the guard.
- **Must not break:** `t` on a Primary-only runtime must produce a byte-identical TUN config and a
  byte-identical Primary config (`chain_golden.rs`, `ADR-0132`); chain mode; the AUX pool's two
  writers; the WARP sidecar; the snapshot layer's v1 rows; the zapret container bypass, which is
  reconciled from `tun.is_some()` and therefore already follows the slot, not its target.

## 7. Open questions

- Question: should `shift+t` on a **WARP** node behave like a server? → cautious option: yes, a WARP
  node is an ordinary server row and an ordinary AUX member; only a zapret **strategy** row is refused.
- Question: does the `m` window need the TUN target when TUN is off? → no row at all; the block is
  the list of things that are up.

## 8. Verification log

| Date and time | Command | Result | Notes |
|---|---|---|---|
| 2026-10-30 09:10 | `python3 scripts/repo_recon.py .` | passed | tree clean, 169 ADRs, iterations 60-64 documented |
| 2026-10-30 12:40 | `cargo test -p neko-domain --locked` | 144 passed / 0 failed | +12 new: the plan's target, the legacy fallback, `I-8`, the wire |
| 2026-10-30 12:55 | `cargo test -p neko-control --locked --no-fail-fast` | 170 lib + 56 slice, 0 failed | `toggle_tun_aux` compiles; `tun_target_slot` + `build_target` both directions |
| 2026-10-30 13:00 | `cargo test -p neko-store --locked` | 49 passed / 0 failed | the v1 row still reads (`read_singleton` refuses only newer) |
| 2026-10-30 13:05 | `cargo test -p neko-api --locked` | 15 passed / 0 failed | `client_parity_tun_aux` |
| 2026-10-30 13:20 | `cargo test -p neko-tui --locked` | 342 passed / 0 failed | 9 new across input/state/modal/app |
| 2026-10-30 13:40 | `cargo fmt --all -- --check` | clean | after the last edit |
| 2026-10-30 13:42 | `cargo check --workspace --all-targets --locked` | clean | 0 errors, 0 warnings |
| 2026-10-30 13:44 | `cargo check --workspace --all-targets --all-features --locked` | clean | |
| 2026-10-30 13:55 | `cargo test --workspace --locked --no-fail-fast` | **1630 / 13 / 6** | 10 documented sandbox refusals + 3 load-flaky `warp::engine` timing tests |
| 2026-10-30 14:02 | `cargo test -p neko-runtime --lib --locked --no-fail-fast` | 472 / **6** / 0 | the same package alone: exactly the documented six |
| 2026-10-30 14:05 | `cargo test -p neko-runtime --lib warp::engine --locked` | 12 / **2** / 0 | the three load-flaky tests pass in isolation |
| 2026-10-30 14:15 | `cargo clippy --workspace --all-targets --all-features --locked` | 437 findings, **0 on added lines** | attribution against `git diff -U0` (1764 added lines, 21 files) |
| 2026-10-30 14:20 | `python3 scripts/verify-static.py` | **238 / 0 / 1 warned** | the warning is the known `dist`/`target`/`.git` hygiene notice |
| 2026-10-30 15:20 | `cargo test -p neko-tui --lib --locked` | **353 / 0 / 0** | +11 over 13:20 — 6 header (4 row, 2 zapret), 3 help-screen, 1 footer order, 1 refusal shape |
| 2026-10-30 15:22 | `cargo test --workspace --locked --no-fail-fast` | **1642 / 10 / 6** | the 10 are the documented sandbox refusals; the 3 `warp::engine` timing failures of 13:55 did not reproduce |
| 2026-10-30 15:25 | `cargo clippy --workspace --all-targets --all-features --locked` | 450 findings, **0 on added lines** | two were mine and were fixed (`match_same_arms` → `single_match`, `format_push_string` → one `format!`) |
| 2026-10-30 15:28 | `python3 scripts/verify-static.py` | **238 / 0 / 1 warned** | the header invariant repointed twice during the pass, never dropped |
| 2026-10-30 15:45 | `cargo test --workspace --locked --no-fail-fast` | **1644 / 11 / 6** | 10 documented sandbox refusals + `neko-runtime`'s port-binding test, which passes in isolation (`-p neko-runtime --lib ports::` → 3/0/0) |
| 2026-10-30 15:47 | `cargo test -p neko-tui --lib --locked` | **354 / 0 / 0** | +1 over 15:20: the bar's counter test |
| 2026-10-30 15:50 | `cargo clippy --workspace --all-targets --all-features --locked` | 450 findings, **0 on added lines** | |

### What was not measured

- No live `sing-box` run: the compiler tests assert the **config**, not the datapath.
- macOS only, executed. Windows and Linux compiled under `--all-features`; no `cfg(target_os)` was added.
- zapret's exclusion was not attempted; the refusal is the deliverable (D4).
- A legacy layer was proven by deserialising a v1 payload, not by upgrading a real database row.

## 9. Step log

- 2026-10-30 09:10 — recon finished: read `compiler.rs`, `coordinator.rs`, `app.rs` (control), the
  TUI's action/input/state/modal layers, `neko-domain::layer`, `neko-store::layer`, ADR-0030/0048/0055/0132.
  Next: step 1, the domain model.
- 2026-10-30 10:30 — step 1 done. `tun_aux_port` on `DesiredRuntime`; `normalize` clears it when SOCKS is
  off, when the TUN is off, and when no non-Primary member holds the port — the maintainer's switching
  rule in one place. Two of my own tests were wrong first (a replacement with `socks_port: None`, and a
  `socks_enabled = false` branch that TUN's own precedence makes unreachable); both are now commented with
  the precedence they depend on.
- 2026-10-30 11:10 — step 2 done. The bridge is compiled for a Primary TUN only, and `tun_config` takes
  `upstream_port`. The test harness had to be split three ways (`build` / `plan_with_tun` /
  `plan_with_primary_tun`) because `plan_with_tun(shape, None)` meant "TUN off", not "Primary TUN" — the
  panic at "the TUN slot" is what found it.
- 2026-10-30 11:40 — steps 3 and 4 done. `toggle_tun_aux` turns an on-TUN off first (so `t` and `shift+t`
  agree), then resolves the port from the **applied** snapshot; `carried_tun_target` keeps the target
  alive across the four plan rebuilds. The API is a sibling route, not a flag on `/v1/runtime/tun`.
- 2026-10-30 12:20 — step 5 done. `Action::TunAux`, `Char('T')` (Russian `Е` already mapped),
  `PlaneIntent::TunAux`, three modal variants, `tun_active()` without the Primary requirement, and the
  `· TUN` mark in `m`. The zapret fallback body was rewritten once because its first version named `+` but
  not SOCKS5 — the test I wrote for it is what caught that.
- 2026-10-30 12:50 — step 6 done. `tun_slot`, schema 2 with `LAYER_SCHEMA_MIN = 1`, `I-8`, `P13`
  branching, `SkipReason::TunChannelGone`, `LayerWarning::LegacyPrimaryTun`, `LAYER_LOG_LEGACY_TUN` in
  `begin_restore`. `build_layer` filters the slot against the members so a saved layer can never fall
  outside `I-8` — a snapshot this build refuses to read is worse than one that names the Primary.
- 2026-10-30 14:25 — steps 7 and 8 done. `ADR-0169`, the CHANGELOG block, this document, the report. All
  six gates green by their own definitions; the 13 workspace failures separated into 10 documented and 3
  load-flaky, measured both ways rather than argued.
- 2026-10-30 15:10 — **step 9, the visual pass**, in the order the maintainer gave it.
  1. **The title row** (`ADR-0170`): `header_line` builds a `segments` vector — channel count (or
     `RUNTIME OFF`), `TUN`, `SYSTEM` — and joins it with ` | ` before the counter. `HeaderMode` lost
     `marker`/`label` and became `accent`/`surface`/`neutral`; the two idle rungs collapsed into one. First
     draft kept `left.push_str(&format!(…))` for the counter and clippy's `format_push_string` caught it;
     folding the counter in as the last segment was shorter than the workaround.
  2. **The zapret bug** (`ADR-0171`): the count read `applied.connections`, which structurally cannot hold
     an exit. `socks_channel_count()` sums the ready connections and
     `ZapretExitRow::is_connected_channel()` rows, and both the number and the colour read it. The rung sits
     **above** `ADR-0064`'s AUX-only one: an exit can never be the Primary, so the "no Primary" nudge has
     nothing to suggest.
  3. **The footer** (`ADR-0172`): `m`/`pipes` into slot six, both reset rows to the tail — still registered
     with `footer = true`, because the demotion is of position and `\` is the only form some terminals
     deliver. The test asserts both halves and the label.
  4. **The `?` screen**: `ModalState::Help { scroll }`, six keys, `End` as a sentinel, the draw clamping and
     writing back through the same `clamped_scroll` the `m` window uses. The height is measured per `Line`
     through `wrapped_line_count`, so a wrapped key row counts as the rows it occupies. Three tests at
     120×40 assert the first page, the last page and that the clamp is idempotent.
  5. **The three `shift+t` prompts**: `title` became the heading *inside* the box, a new `hint` field became
     the pinned row, and `app.rs`'s tests now assert the body does **not** contain `Enter`/`Esc`.
  Two clippy findings and two `verify-static.py` invariant breaks were caught by the gates during this pass;
  the invariants were repointed, never dropped (report §9.3).
- 2026-10-30 15:30 — step 9 checks: `cargo test --workspace --locked --no-fail-fast` **1642 / 10 / 6** (the
  10 are the documented sandbox refusals; the three `warp::engine` timing failures of the first pass did not
  reproduce), `neko-tui` lib **353 / 0 / 0**, clippy 450 findings with **0 on added lines**,
  `verify-static.py` **238 / 0 / 1**, `fmt` and both `check` runs clean. `ADR-0170`–`0172`, the CHANGELOG
  sub-block and report §9 written last, from the code rather than from memory.
- 2026-10-30 15:40 — **step 10, the second review round**, driven by two screenshots the maintainer
  dropped in `tmp/` (`f-restore.png`, `t-auxtun.png`).
  1. **The `shift+t` prompt's heading went back into the contour.** I had put it on a line *inside* the
     box; the `m` and `f` windows put their subject in the **border title**, and reading the two
     screenshots side by side showed the difference at once — my modal looked like a different kind of
     screen. `block.title(" AUX TUN: Confirmation ")` now, the body opens with `Attempting TUN for
     server`, and the keys stay pinned at the bottom (that half was right).
  2. **The row counter left the header for the group bar.** The header was saying two things — what the
     runtime is doing *and* where the cursor is in the table — while the bar already described the table
     with a bare `1 srv`. The bar now prints `1/1 srv` (cursor over the projection) through one
     `cursor_counter` helper, `-` when no row is under the cursor, and the zapret view's bar prints
     `i/n strateg` the same way. `group_text` was extracted out of the draw so it could be asserted.
  Gates after the change: `cargo test --workspace --locked --no-fail-fast` **1644 / 11 / 6** (the 11 are
  the 10 documented sandbox refusals plus `neko-runtime`'s port-binding test, which passes in isolation),
  `neko-tui` lib **354 / 0 / 0**, clippy **450 findings, 0 on added lines**, `verify-static.py`
  **238 / 0 / 1**, `fmt` and both `check` runs clean.
