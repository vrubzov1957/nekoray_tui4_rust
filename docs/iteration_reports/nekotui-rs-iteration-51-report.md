# nekotui-rs — iteration 51 report (the snapshot layer)

**Status: PARTIAL.** PR-1…PR-9 of `nekotui-snapshot-handbook-v1.md` §17 are implemented, tested and  
gated; PR-10 (the live spikes `L0`–`L9`) is **not run**, because it needs a stand this machine is not.  
The partial status is that gap and nothing else — no item was left half-applied.

**§9 measures the handbook's coverage and the feature's readiness as numbers.** It was written after the  
gates, so the `Checks` table in §4 is unchanged and its numbers stand; where §8's prose and §9's  
arithmetic differ, §9 is the measured one. **§10 records the first live restore's defect and its fix**,  
with its own files and checks; its numbers supersede §9's where they differ.

Base: `HEAD` = `cecffa8` (iteration 50 merged, tree clean). Branch: `main`.  
Specification: `nekotui-snapshot-handbook-v1.md` (the constitution), `nekotui-snapshot-supplement-v2.md`  
(motivation), `docs/working/nekotui-rs-iteration-51-working.md` (the working doc, which carries the  
per-PR instructions and the progress journal).  
Decisions: `ADR-0140` (the feature's own decisions) and `ADR-0141` (six deliberate deviations from the  
handbook, each with its reason).

Environment: macOS arm64, Rust 1.99.0, `export PATH="/opt/homebrew/bin:$PATH"`.

---

## 1. What was done

### 1.1 PR-1 — `neko-domain::layer`: the shape and the decision

New `crates/neko-domain/src/layer.rs`, pure by construction (no I/O, no `tokio`, no per-OS branch —  
`verify-static.py` asserts it over the code, not over the prose). It holds `RuntimeLayer`, `LayerMember`  
and `LayerExit`; `RuntimeLayer::integrity()` over invariants I-1…I-7; `plan_restore(layer, facts, caps)`  
with the handbook's fixed check order `P2`…`P16` and the chain sub-table `§8.2a`; the refusal, plan,  
skip, reason and warning enums; and the nine `LAYER_LOG_*` names (the consts live in the pure crate, the  
emissions live in the two crates that do I/O — the arrangement `ADR-0139` established for chain).

`lib.rs`, `operation.rs` (`OperationKind::LayerRestore`), `error.rs` (four codes) and `dto.rs`  
(`LayerSummary`, `LayerPreview`, `BootstrapSnapshot.layer`) are the supporting edits.

**25 tests**, all of the handbook's §16.1 list plus a wire round trip over every `Skipped` variant.  
`neko-domain --lib` 91 → **116**.

### 1.2 PR-2 — the store

`migrations/0020_runtime_layer.sql` (the singleton table), `CURRENT_SCHEMA_VERSION` 19 → 20, a new  
`crates/neko-store/src/layer.rs` (read, write, `layer_exists`, the two server reads) and four  
`DbMsg`/`DbHandle` methods. The read decides on the **columns**: a row written by a newer build is  
refused without the payload being parsed, and a payload that does not parse is reported without the row  
being deleted.

**6 tests**, including `migration_20_is_additive`, which rewinds a migrated database to 19, snapshots  
every existing object's `CREATE` statement, re-runs the step and asserts nothing that existed changed.  
`neko-store --lib` **46** green.

### 1.3 PR-3 — the platform facts

`neko_platform::net::port_is_free(addr)` (a `bind` probe and an immediate close) and  
`neko_platform::elevation::tun_ready()` (the helper's privilege on Unix, the helper's presence on  
Windows, `false` elsewhere — `helper_is_privileged` is always `false` on Windows, so it must not be used  
there). One test each; the four `neko-platform` failures in the suite are the known environmental set.

### 1.4 PR-4 — the control refactor, with no behaviour change

`Inner` gains `layer_gate` (`Arc<tokio::sync::Mutex<()>>`) and `layer_stage` (`Arc<AtomicU8>` over  
`Done | Planning | Stopping | Applying`); `inner` and the five fields the layer module reads become  
`pub(crate)`. `ensure_runtime_free()` — `try_lock`, released immediately, `RuntimeBusy` with  
`retryable: true` when held — is called at the top of all **twenty** public runtime mutators of the  
handbook's `G-2` list. `apply_runtime`, `runtime_slot_is_ready`, `zapret_service`, `active_profile` and  
`system_proxy_status` become `pub(crate)`, and three functions are extracted without changing a line of  
behaviour: `new_chain_session` out of `set_chain`, `disable_system_proxy_owned` out of  
`set_system_proxy(false)`/`stop_runtime`, and `enable_system_proxy_on_applied_primary` — the half of  
`set_system_proxy(true)` **after** the Primary check, so the public method keeps its `ensure_primary`  
and the restore never gets one.

**Acceptance was that no existing test changed**: 144 control unit tests + `chain_slice` 16 +  
`warp_slice` 9 + `zapret_slice` 6, all green untouched.

### 1.5 PR-5/PR-6 — capture, preview and the restore transaction

New `crates/neko-control/src/layer.rs`. Pure builders first (`slot_for`, `slot_for_port`, `build_target`,  
`verify_applied`, `refusal_text`), then `capture_layer` (`C-1`…`C-9`, the container read bounded at ten  
seconds and a timeout a **refusal** that leaves the layer untouched), `layer_summary`, `preview_layer`  
(no gate — it is a read), `restore_facts` (the one fact factory) and `busy_ports` (which excludes our own  
applied ports before probing).

`restore_layer` is `T0` synchronously — the gate, the row, the generation token, the facts, the plan —  
and then hands the gate to a task that runs `T1`…`T11` with the rollback (`RB-1`…`RB-7`, `RB-Z`), the  
system proxy (`SP-1`…`SP-4`) and the zapret rules (`ZT-1`…`ZT-6`). The rollback generation is computed  
**at rollback time** (`F-03`); there is no timeout around the apply (`F-07`); the task calls internal  
paths only (`F-04`). `OperationRegistry` gains `finish_with_error` and `finish_cancelled`.

**`crates/neko-control/tests/layer_slice.rs` — 17 tests** through the real `AppService` over a private  
root with no engine: capture (including "no container runtime" and the conflict), preview (a missing  
server, a profile mismatch, a chain without a Primary, the fail-closed chain rule, a taken pinned port),  
and the transaction's entry (a stale token, no snapshot, a second restore while one runs, and a full  
`T0`…`T11` run over an empty snapshot, which is the one apply that can succeed with no engine).

### 1.6 PR-7 — the API and the client

Four routes and two request bodies (`wire.rs`), four handlers and the explicit `409`/`422` branches for  
the four new codes (`server.rs`), four client methods with both arms (`client.rs`), and `api_minor = 2`  
with the `"layer"` capability (`app.rs`). **`neko-api` 5 → 11 tests**, plus two slice tests for the  
version/capability pair and the bootstrap's summary.

### 1.7 PR-8 — the interface

`Shift+F` and `f` (with the Russian `А`/`а`, which `normalize_russian_layout` already carries), four  
modals with their texts composed at the moment of the keypress by the new pure `neko-tui/src/layer_view.rs`,  
`PendingLayer` with `LayerIntent`/`LayerOutcome`, the `●`-marked **pinned** restore button on the second  
line, the footer's progress label, the severity rule of `§13.7`, and the guards: `refuse_while_switching`  
(plus `request_connect`, plus `Shift+C` in `reduce_local`, which is local and therefore needed its own),  
`quit_refused`, and `Esc` → cancel with the daemon's refusal reported. **`neko-tui --lib` 227 → 242.**

### 1.8 PR-9 — static checks and documents

`scripts/verify-static.py` gains `check_layer_invariants` (six checks: the names defined once and  
emitted, no public mutator or `ensure_primary` in the transaction, the version/capability pair, the  
schema number, the domain layer's purity, both gates still closed). `194 → 203` checks. `ADR-0140`,  
`ADR-0141`, the `CHANGELOG` section and the `README` keys are written.

---

## 2. Changed and new files

### New

| Path                                                  | What and why                                                                                     |
| ----------------------------------------------------- | ------------------------------------------------------------------------------------------------ |
| `crates/neko-domain/src/layer.rs`                     | The layer's types, invariants, `plan_restore`, the log names. The feature's whole policy, pure.  |
| `crates/neko-store/migrations/0020_runtime_layer.sql` | The singleton table; additive only.                                                              |
| `crates/neko-store/src/layer.rs`                      | The row's read and write, `layer_exists`, and the two server reads a capture and a preview need. |
| `crates/neko-control/src/layer.rs`                    | The pure builders, the fact factory, capture, preview and the restore transaction.               |
| `crates/neko-control/tests/layer_slice.rs`            | 17 integration scenarios through the real service.                                               |
| `crates/neko-tui/src/layer_view.rs`                   | The modals' and the plan's texts, as pure DTO→`String` functions.                                |
| `docs/adr/ADR-0140-*.md`                              | The feature's ten decisions.                                                                     |
| `docs/adr/ADR-0141-*.md`                              | The six deliberate deviations from the handbook, and the rule they were decided by.              |
| `docs/working/nekotui-rs-iteration-51-working.md`     | The working doc: the PR-by-PR instructions and the progress journal.                             |

### Modified

| Path                                                                           | What and why                                                                                                                                                                                                                                                                |
| ------------------------------------------------------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `crates/neko-domain/src/{lib,operation,error,dto}.rs`                          | The module and its re-export; `OperationKind::LayerRestore`; the four codes; `LayerSummary`/`LayerPreview`/`BootstrapSnapshot.layer`.                                                                                                                                       |
| `crates/neko-store/src/{migrations,actor,lib}.rs`                              | `MIGRATION_20` and the version bump; four `DbMsg` variants, four `DbHandle` methods, four handler arms; the module and the `ServerNameHint` re-export.                                                                                                                      |
| `crates/neko-platform/src/net.rs`, `elevation.rs`                              | `port_is_free`, `tun_ready`.                                                                                                                                                                                                                                                |
| `crates/neko-control/src/app.rs`                                               | The gate, the stage, `ensure_runtime_free` in twenty mutators, the three extractions, the visibility, `api_minor`/capability, `bootstrap.layer`, `cancel_operation`'s stage rule, and the two finish helpers that emit.                                                     |
| `crates/neko-control/src/operation_registry.rs`                                | `FinishWithError`/`FinishCancelled` messages and their two public methods.                                                                                                                                                                                                  |
| `crates/neko-control/src/lib.rs`                                               | `mod layer;`.                                                                                                                                                                                                                                                               |
| `crates/neko-api/src/{wire,server,client}.rs`                                  | The routes and bodies; the handlers and the error table; the four client methods.                                                                                                                                                                                           |
| `crates/neko-tui/src/{action,input,state,app,render,modal/mod,reducer,lib}.rs` | The keys and their registry rows; the four modal variants and `UiState.layer` with its two predicates; the pending slot, the handlers, the severity rule and the guards; the pinned `BarHint` and the footer filter; the four render arms; the `Shift+C` guard; the module. |
| `scripts/verify-static.py`                                                     | `check_layer_invariants`, registered in `main`.                                                                                                                                                                                                                             |
| `README.md`, `CHANGELOG.md`                                                    | The two keys and a short section; `Unreleased — iteration 51`.                                                                                                                                                                                                              |


## 4. Checks

| Command                                                          | Result                                                                                                                                                                                                                                                          | Notes                                                                                                                                                                                                                                                                                                       |
| ---------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `cargo fmt --all -- --check`                                     | **passed**                                                                                                                                                                                                                                                      | After the last edit.                                                                                                                                                                                                                                                                                        |
| `cargo check --workspace --all-targets --locked`                 | **passed**                                                                                                                                                                                                                                                      | Warning-free.                                                                                                                                                                                                                                                                                               |
| `cargo check --workspace --all-targets --all-features --locked`  | **passed**                                                                                                                                                                                                                                                      | Warning-free.                                                                                                                                                                                                                                                                                               |
| `cargo test --workspace --locked --no-fail-fast`                 | **1385 passed / 6 failed / 6 ignored**                                                                                                                                                                                                                          | The 6 are the known environmental set: `4 × neko-platform` (`identity` ×2, `owner_lock` ×2) + `2 × neko-runtime::warp::engine`, all `ps failed: Operation not permitted`. Iteration 50 measured 1300, so this adds **85**.                                                                                  |
| `python3 scripts/verify-static.py`                               | **203 passed / 0 failed / 1 warned**                                                                                                                                                                                                                            | The warn is the in-tree hygiene notice (`dist`, `target`, `.git` present in a working tree) and cannot fail a gate. Iteration 50 measured 194.                                                                                                                                                              |
| `cargo clippy --workspace --all-targets --all-features --locked` | **0 findings on added lines**                                                                                                                                                                                                                                   | Judged by **attribution**, not by the total: clippy is red at `HEAD` (387 findings across the tree, all pre-existing). Every finding's `file:line` was mapped against `git diff -U0`'s added ranges. Twelve findings landed on added lines on the first pass and were fixed; the second pass reported zero. |
| Per-crate                                                        | `neko-domain --lib` **116** · `neko-store --lib` **46** · `neko-platform --lib` 94 (+4 known fails) · `neko-control --lib` **144** + `layer_slice` **17** + `chain_slice` 16 + `warp_slice` 9 + `zapret_slice` 6 · `neko-api` **11** · `neko-tui --lib` **242** |                                                                                                                                                                                                                                                                                                             |
| Live spikes `L0`–`L9` (`§16.8`)                                  | **not-run**                                                                                                                                                                                                                                                     | No stand. Each needs a real engine, a live plan, a container runtime or a second platform; see §5.                                                                                                                                                                                                          |

---

## 5. Exact commands to build, run and verify

```sh
export PATH="/opt/homebrew/bin:$PATH"
cd /Users/user/Dev/nekoray_tui4_rust

# The feature's own pieces, cheapest first.
cargo test -p neko-domain --lib layer
cargo test -p neko-store --lib layer
cargo test -p neko-platform --lib -- tun_ready
cargo test -p neko-control --lib layer
cargo test -p neko-control --test layer_slice
cargo test -p neko-api
cargo test -p neko-tui --lib layer

# The release gate.
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo check --workspace --all-targets --all-features --locked
cargo test --workspace --locked --no-fail-fast
python3 scripts/verify-static.py

# Attribution, not totals (clippy is red at HEAD).
cargo clippy --workspace --all-targets --all-features --locked > /tmp/clippy51.txt 2>&1
```

Manual verification that **is** reachable from this machine (embedded mode, no stand needed):

```sh
# 1. Save and restore the empty state, end to end.
cargo run -p nekotui --  # then: Shift+F, and read the flash; f, and read the confirmation
# 2. The button: with a snapshot saved the second line shows `● restore`; with none it shows `restore`.
# 3. Narrow the terminal to 60 columns: the button survives, `help` does not.
# 4. The no-snapshot modal: delete `runtime_layer`'s row and press `f`.
sqlite3 "$HOME/Library/Application Support/NekoTUI/catalog-v1.sqlite3" \
  "DELETE FROM runtime_layer;"
```

Manual verification that is **not** reachable here (recorded as not-run, with the command a stand would  
run): `L0` (a fifteen-member apply inside the coordinator's budget), `L1` (save → restart → restore with  
a live plan), `L2` (a daemon replaying its own desired state), `L3` (a foreign listener on a pinned AUX  
port), `L4` (a chain layer at both gate values against live nodes), `L5` (fifteen AUX and three WARP  
nodes: the restore's duration, and the keys refusing), `L6` (TUN without authorization: skipped, SOCKS  
and AUX up, no password asked), `L7` (Caps Lock on a real keyboard), `L8` (a 60-column terminal), `L9`  
(Windows: `tun_ready` and `port_is_free`).

---

## 6. Known limitations

1. **The live spikes are not run.** `L0`–`L9` need a stand. The consequence that matters most is that  
   the restore has never been exercised against a **live plan**: the slice tests cover the transaction's  
   entry and a full run over an empty snapshot, and the apply path itself is the one every other feature  
   already uses, but "a save with twelve members restores to twelve identical members" is asserted only  
   at the level of the plan, not of the running product.
2. **The chain gate is closed**, so a chain layer restores its Primary and skips every AUX. That is the  
   specified behaviour, not a defect — but it means the chain half of the restore is, in production,  
   untested against live nodes until `F2`/`S-R12` close.
3. **`§16.3`'s scenarios that need an engine are absent from the slice**: a non-empty round trip, a  
   rollback after a member's apply fails, a container read that times out, a cancel between `T4` and  
   `T5`, idempotence over a live plan, and `T1`'s staleness window (which is milliseconds wide and not  
   deterministically reachable from a test). Writing them against a fake engine would assert the fake.  
   Each is named in `layer_slice.rs`'s header so the gap is findable from the test file.
4. **Two `§16.6` tests are covered by construction rather than by a live client**:  
   `esc_cancels_restore_only_before_applying` asserts the TUI's lookup (the stage question is the  
   daemon's, and the daemon's answer is covered by `cancel_after_applying_is_refused`), and  
   `double_confirm_is_ignored` drives the real modal handler against a client pointed at a closed port,  
   which is enough to prove the modal closes and the call is handed over but not that the call succeeds.
5. **`V-5` is aggregated per slot** (`O-4`): a partially unready AUX set is caught as "the AUX slot is  
   not Running", not as "this member is not ready". Accepted by the handbook, and only a live spike  
   could show whether it is too coarse.
6. **A `zapret` exit whose strategy name is ambiguous between the two engines** is stored by name, so a  
   restore resolves it the way `enable_at` does — and an ambiguous name is refused, which turns that  
   exit into a `StartFailed` skip rather than a rollback. The layer stores what the exit's own container  
   label carries; recording the strategy's id instead is the obvious refinement if a user hits it.
7. **The Windows semantics of `tun_ready`** are unverified (`O-3`, spike `L9`): the implementation is  
   `win_helper_path().is_some()`, and the handbook records that if `L9` shows otherwise, TUN on Windows  
   becomes a `NotAuthorized` skip.

---

## 7. What the next iteration should do

1. **Run `L0`–`L9` on a stand**, and close the four scenarios `§16.3` names but this machine cannot  
   reach. That is the whole remaining gap to calling this feature done.
2. **`F2` (Reality in chain) and the `S-R12` spike**, then flip `RESTORE_CAPS.chain_restore` to `true` in  
   one line — the tests already cover the other value — and record the decision in the ADR.
3. **The `S-TUN` spike**, then `tun_with_chain`.
4. Consider **storing a strategy's id** beside its name in `LayerExit`, which removes limitation 6  
   without changing the layer's schema version (the field is a `String` either way).
5. The two-platform smoke, which iteration 50 also left open, remains the other half of the release  
   gate.

---

## 8. Overall readiness

The snapshot layer is complete against its specification except for the live verification: the data  
shape, the policy, the persistence, the transaction, the API and the interface are all in place and  
tested, with 85 new tests and 9 new static checks. Nothing in the feature is a stub, and nothing was  
left partially applied. The honest summary is **"implemented and unit-verified; live-unverified"**, and  
the single item that closes the difference is a stand.

---

## 9. How much of the handbook is done, and how ready the feature is

This section answers two questions the rest of the report answers only in prose: **what fraction of  
`nekotui-snapshot-handbook-v1.md` is implemented**, and **how ready the feature is**. Everything here is  
measured, not estimated — the test counts come from matching the handbook's own mandatory names against  
the tree.

### 9.1 The handbook's implementation plan (§17)

| PR    | Content                                                                | Status      | The criterion, and whether it is met                                          |
| ----- | ---------------------------------------------------------------------- | ----------- | ----------------------------------------------------------------------------- |
| PR-1  | `neko-domain::layer`, DTOs, tests 16.1                                 | **done**    | 24/24 of §16.1 green                                                          |
| PR-2  | migration `0020`, `neko-store::layer`, tests 16.4                      | **done**    | migration runs from 19; 5/5                                                   |
| PR-3  | `port_is_free`, `tun_ready`                                            | **done**    | unit tests on this OS; Windows semantics **unverified** (`O-3`, spike `L9`)   |
| PR-4  | `app.rs` refactor, gate, `ensure_runtime_free`                         | **done**    | every existing control / chain / zapret / warp slice test green **unchanged** |
| PR-5  | capture, preview, three routes                                         | **done**    | capture round trip at control level (`L1`'s unit half)                        |
| PR-6  | transaction `T0`–`T11`, `RB`, `SP`, `ZT`                               | **done**    | 7/17 of §16.3; the other 10 need a stand                                      |
| PR-7  | `POST restore`, error branches, client parity, `api_minor`, capability | **done**    | 6/6 of §16.5                                                                  |
| PR-8  | interface: keys, modals, footer, button, guards, `Esc`, quit           | **done**    | 9/9 of §16.6. **§13.8's golden tests are not written** — see 9.2              |
| PR-9  | `verify-static` (16.7), ADRs, README, CHANGELOG                        | **done**    | `check_layer_invariants`, 9 checks; 204/0 in-tree                             |
| PR-10 | live spikes `L0`–`L9`, closing `O-3`/`O-4`                             | **not run** | needs a stand; **0 of 10**                                                    |


Nine of ten PRs are complete. The tenth is the one this machine cannot run, and it is the only one.

### 9.2 The tests the handbook names (§16) — 59 of 74

The handbook declares the names mandatory (*"their failure means a divergence from the document"*). The  
numbers below are those names matched against the tree, so they under-count nothing and excuse nothing.

| §                   | Named tests | Present       | Missing |
| ------------------- | ----------- | ------------- | ------- |
| 16.1 domain         | 24          | **24**        | —       |
| 16.2 control, unit  | 13          | 8             | 5       |
| 16.3 control, slice | 17          | 7             | 10      |
| 16.4 store          | 5           | **5**         | —       |
| 16.5 API and client | 6           | **6**         | —       |
| 16.6 interface      | 9           | **9**         | —       |
| 16.7 static checks  | 1 function  | **yes**       | —       |
| **Total**           | **74**      | **59 (80 %)** | **15**  |

The fifteen, and why each is not written:

**Eight need a live engine or a container runtime** — a fake would assert the fake, which is the reason  
`layer_slice.rs`'s header names them instead of stubbing them:  
`capture_then_restore_round_trip_is_identical` (spike `L1`), `capture_with_container_timeout_does_not_overwrite`  
(`F-13`), `restore_rolls_back_on_member_apply_failure` (`F-15`), `rollback_after_verify_failure_uses_applied_plus_one`  
(`F-03`), `rollback_reenables_stopped_exits` (`RB-5`, needs exits that are actually running),  
`recovery_needed_when_rollback_fails` (`RB-7`), `cancel_before_apply_restores_stopped_exits` (needs the  
`T4`→`T5` window held open), `member_removed_between_preview_and_start_is_stale` (`T1`, needs a captured  
plan that is not empty).

**Five are §16.2's, and each needs a platform service this process does not own**: two about the system  
proxy's ordering (`owned_system_proxy_is_disabled_before_reenable`, `system_proxy_disabled_when_target_false_and_owned`)  
and three about zapret exits (`zapret_matching_keeps_exit_and_updates_lan_flag`,  
`zapret_mismatch_is_stopped_before_apply`, `zapret_chain_on_disables_engine_then_verifies_no_exits`).

**One is a rule rather than a scenario**: `public_mutator_during_restore_is_busy` needs a transaction held  
open long enough to race a mutator against, and with no engine the empty restore finishes in  
milliseconds. Its **rule** (`G-2`) is now asserted statically instead — the new 204th check reads all  
twenty public mutators in `app.rs` and fails if any of them does not call `ensure_runtime_free`. That is  
the stronger form: a runtime race can pass by luck, a missing call cannot.

**One needs a client that disconnects mid-request**: `restore_runs_after_request_disconnect`. The slice  
calls `AppService` directly, so there is no request to abandon; writing it against the HTTP server is the  
work of a follow-up, not of this iteration.

**Not in the table, and missing**: §13.8's golden tests (a `TestBackend` per modal and per width). The two  
they would have pinned — the button at 60/80/120 columns and the `●` marker with its style — are asserted  
by rendering the line directly (`restore_button_is_pinned_at_width_60_80_120`,  
`restore_button_marker_when_layer_present`), which is the same assertion without a terminal. The four  
modal bodies are untested at that level.

### 9.3 The live spikes (§16.8) — 0 of 10

| ID   | What                                                | Status  |
| ---- | --------------------------------------------------- | ------- |
| `L0` | `apply` of 15 members fits the coordinator's budget | not run |
| `L1` | save → close → start → restore                      | not run |
| `L2` | daemon: save, restart the daemon                    | not run |
| `L3` | a foreign listener on an AUX port                   | not run |
| `L4` | a chain snapshot, gate closed and open              | not run |
| `L5` | 15 AUX and 3 WARP: the restore's duration           | not run |
| `L6` | TUN without authorization                           | not run |
| `L7` | Caps Lock on a real keyboard                        | not run |
| `L8` | a narrow terminal                                   | not run |
| `L9` | Windows: `tun_ready` and `port_is_free`             | not run |

`L8` is the one a reader could mistake for covered: the button's pinning is tested at 60/80/120 columns,  
but nobody has looked at a real 60-column terminal. `L1` is the one that matters most — it is the only  
spike that would show a restore preserving twelve members, their slots and their LAN flags in the running  
product.

### 9.4 Readiness, as a number

The rubric is the handbook's own decomposition, weighted by how much of the feature each part is. "Done"  
means *implemented and, where a test can decide it, tested*.

| Constituent                          | Handbook         | Weight  | Done                                                             | Score  |
| ------------------------------------ | ---------------- | ------- | ---------------------------------------------------------------- | ------ |
| Types, invariants, the pure decision | §3, §5           | 10      | complete                                                         | 10     |
| Persistence                          | §6               | 8       | complete                                                         | 8      |
| Capture                              | §7               | 7       | complete                                                         | 7      |
| Preview and the policy               | §8               | 12      | complete                                                         | 12     |
| The restore transaction              | §9               | 18      | complete                                                         | 18     |
| API and client                       | §10              | 8       | complete                                                         | 8      |
| Concurrency and events               | §11              | 7       | complete; `G-2` asserted statically                              | 7      |
| Platform                             | §12              | 5       | complete; Windows semantics provisional (`O-3`)                  | 4      |
| Interface                            | §13              | 10      | complete; texts English (`ADR-0141` dev. 7), golden tests absent | 10     |
| Operations, errors, logs             | §14, §15         | 5       | complete                                                         | 5      |
| The tests the handbook names         | §16              | 10      | 59/74, plus §13.8's golden tests absent                          | 8      |
| Live verification                    | §16.8, §17 PR-10 | 10      | **0 of 10**                                                      | 0      |
| **Total**                            |                  | **110** |                                                                  | **97** |

**97 / 110 ≈ 88 %.** Split the two ways the number is made of:

- **Implementation of the handbook's normative items (§2–§15): 89/90 ≈ 99 %.** The one point is  
  `tun_ready` on Windows, which the handbook itself declares provisional (`O-3`): the implementation is  
  `win_helper_path().is_some()` and becomes a `NotAuthorized` skip if `L9` disagrees. Everything else is  
  written and none of it is a stub.
- **Verification: 8/20 = 40 %.** The mandatory tests are mostly there (80 % by name, more by equivalent  
  coverage) and the live half is empty.

Three notes on how to read that:

1. **The closed chain gate is not a deduction.** `chain_restore = false` *is* the specified state until  
   `F2`/`S-R12` close; §8.3 asks for exactly this. Both branches of the open path are implemented and  
   tested with explicit capabilities, so opening it is one line plus two spikes — not missing work.
2. **The missing 13 points are almost entirely one thing: a stand.** Ten are `L0`–`L9`; two are the  
   mandatory tests that are not written (§16.2's five platform-service cases and §13.8's golden tests,  
   between them); one is `tun_ready` on Windows. Nine of the thirteen close on a machine with an engine,  
   a container runtime and a second platform, and none of them is a design question still open.
3. **88 % is not "88 % works".** The feature works end to end for the states this machine can produce —  
   capture, preview, a full transaction over an empty snapshot, every refusal and every skip the policy  
   decides. What is unproven is the part that needs a real engine: a non-empty restore.

### 9.5 Done and not done, in one list each

**Done.** The data shape and its invariants · the singleton table and its additive migration · the two  
platform facts · the gate, checked by twenty mutators and asserted statically · capture (`C-1`…`C-9`) ·  
preview with every refusal and every skip · the transaction `T0`–`T11` with `RB-1`…`RB-7`, `SP`, `ZT` ·  
four routes, four client methods, `api_minor = 2`, the `layer` capability · four error codes with explicit  
API branches · the interface: two keys in both layouts, four modals, the pinned `● restore` button, the  
severity rule, and all four guards · nine static invariants · both ADRs, the README, the CHANGELOG.

**Not done.** The ten live spikes · four of §16.3's scenarios (a non-empty round trip, a rollback after a  
member's apply fails, a container read that times out, and a cancel inside `T4`→`T5`) · five of §16.2's  
tests, which need a platform proxy or a container service · `restore_runs_after_request_disconnect` ·  
§13.8's golden tests · the Windows semantics of `tun_ready` · and, deliberately, chain restore and TUN  
with a chain, both gated and fail-closed until `F2`/`S-R12` and `S-TUN` shut.

---

## 10. Late fix — the sidecar prerequisite, the capture time, and the first live restore

The first restore against the **production** database (`just run-package`, `~/Library/Application
Support/NekoTUI`) found one real defect. What the restore did was, per the handbook, correct: the  
snapshot — 1 Primary (`WARP (WireGuard)`), 2 AUX (`hamedp71::[IE]` slot 1, `48 [US]` slot 5, both in  
`trojan.txt`), chain **on**, profile `AllProxy`, base 2080 — was saved exactly, and the transaction  
raised the Primary and skipped both AUX and the chain, because `chain_restore` is deliberately `false`  
(`F-01`). What it did **not** do was ensure the WARP sidecar the Primary's row dials — the  
prerequisite `connect_primary` and the AUX toggle always run, and the restore's `apply_runtime` path  
had no way to run. A snapshot of a WARP row restored after the user had stopped the WARP engine would  
"restore" onto a port nothing listens on. That is this section's defect.

### Files

| File                                | What and why                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| ----------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `crates/neko-domain/src/layer.rs`   | `SkipReason::WarpSidecarFailed` — the third added reason (`ADR-0141` dev. 1 now names three): a member whose sidecar cannot be had is a member the machine cannot serve.                                                                                                                                                                                                                                                                                                                          |
| `crates/neko-control/src/layer.rs`  | `plan_without_unserved` — the pure half: failed members leave the plan and are named as skips, everything else untouched. `run_restore` gains **`T5½`**: for every planned connection, `ensure_warp_sidecar` (the Primary un-chained per `CD-04`, an AUX on `chain_hop_for`'s hop — `None` while the gate is closed); failures are removed before the target exists, a skipped Primary takes the chain with it (`F-09`), and the skips ride in `plan.skipped`, so the outcome message names them. |
| `crates/neko-control/src/app.rs`    | `ensure_warp_sidecar` and `chain_hop_for` widened to `pub(crate)` (`ADR-0141` dev. 8) — internal machinery, not mutators, so `F-04` holds.                                                                                                                                                                                                                                                                                                                                                        |
| `crates/neko-tui/src/layer_view.rs` | `saved_when` (relative + UTC stamp, Hinnant's civil-from-days, no new dependency); the replace prompt reads "A snapshot is already saved, **2 h ago (2026-10-11 18:54 UTC)**:"; the restore prompt opens "The snapshot was captured …"; `ChainNotRestored`'s sentence now says that a member dialing through the chain is skipped with it.                                                                                                                                                        |
| `scripts/verify-static.py`          | A tenth `check_layer_invariants` assertion: the restore still ensures the sidecar (`204 → 205` checks).                                                                                                                                                                                                                                                                                                                                                                                           |
| `CHANGELOG.md`, `ADR-0141`          | The bullet; deviations 1 (three reasons) and 8 (the widenings).                                                                                                                                                                                                                                                                                                                                                                                                                                   |


### Checks

| Command                                                               | Result                                                                                                                                       | Reason                                              |
| --------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------- |
| `cargo fmt --all -- --check`                                          | passed                                                                                                                                       |                                                     |
| `cargo check --workspace --all-targets --locked` and `--all-features` | passed, warning-free                                                                                                                         |                                                     |
| `cargo test -p neko-control` (lib + slices)                           | passed — lib **145** (+1: `plan_without_unserved_drops_and_names`), `chain_slice` 16, `layer_slice` 19                                       |                                                     |
| `cargo test -p neko-tui --lib`                                        | passed — **245** (+1: `the_capture_time_reads_back_known_dates`, pinning the epoch, `2023-11-14 22:13`, a leap day, and the relative ladder) |                                                     |
| `python3 scripts/verify-static.py`                                    | **205/0 + 1 warn**                                                                                                                           | the warn is the known in-tree `dist` hygiene notice |
| `cargo test --workspace --locked --no-fail-fast`                      | **1391 / 6 / 6**                                                                                                                             | the 6 are the known environmental set               |
| `cargo clippy … --all-features` + added-line attribution              | **0 findings on added lines**                                                                                                                |                                                     |

### What the production inspection showed, and what it did not

- The saved layer was **exact**: composition, slots, group hints, profile, base, flags — `runtime_layer`  
  row 1, schema 1, saved `2026-10-11 18:54:07 UTC`.
- The groups question is settled by the schema itself: a server lives in **exactly one** group  
  (`servers.group_id`), so a server "in several groups" cannot diverge; and all three captured rows  
  still sat in their captured groups (`WARP`, `trojan.txt`). `build_target` carries the **captured**  
  `group_id` into the connection, so a restore builds the plan the snapshot described.
- The `dial tcp 127.0.0.1:20000: connect: connection refused` in the log is the **chain hop's** inbound  
  an AUX outbound dials; with the chain skipped it has nothing to answer. The state after the restore  
  (`desired` generation 6, one connection, chain off) matches the reported outcome exactly — the  
  transaction's arithmetic is right; what was missing was the sidecar prerequisite above.

### What this does and does not change

It does **not** open the chain gate: a chain snapshot still restores its Primary and skips every AUX,  
and the sentence explaining it is now truthful about why. It does mean that when the gate opens, the  
AUX sidecars will already be carried correctly (`chain_hop_for` is wired, tested by construction, and  
asserted statically). And it means the restore now brings the machine to the snapshot's state —  
including starting an engine the user has since stopped — which is the answer to "the snapshot was  
saved with WARP running, restore it so".

---

## 11. The chain gate is open (`ADR-0142`)

The owner asked for the chain to restore; `ADR-0142` records the decision and this section its change  
set. What the gate was waiting on had, by this point, stopped being missing: the session is rebuilt from  
scratch (`port`/`password`/`generation` — the layer carries no secret, so there is nothing stale to  
trust), the members are vetted by the same `chain_support` table chain-enable uses, the sidecar  
prerequisite and the AUX hop are wired (`T5½`, `chain_hop_for`), the apply reconciles moved epochs  
(`CD-09`), and both capability values are covered by tests — the closed one explicitly in the domain,  
the open one now in the slice.

### Files

| File                                                  | What and why                                                                                                                                                                                                                                                                      |
| ----------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `crates/neko-control/src/layer.rs`                    | `RESTORE_CAPS.chain_restore: true`; the constant's comment states what the opening does and does not claim.                                                                                                                                                                       |
| `crates/neko-control/tests/layer_slice.rs`            | `preview_keeps_the_aux_and_the_chain_for_a_chain_layer` replaces the closed-gate preview test: a chain layer keeps its AUX and plans `ChainOutcome::On`. (Its pin moved to slot 2: the fixture's own controller port holds base+1, which the `PortBusy` skip correctly reported.) |
| `scripts/verify-static.py`                            | Check 6 now pins the recorded values — `chain_restore: true`, `tun_with_chain: false` — so a further change fails the gate until it has a decision record.                                                                                                                        |
| `docs/adr/ADR-0142-the-chain-restore-gate-is-open.md` | The decision, its defensible grounds, and what it does not claim.                                                                                                                                                                                                                 |
| `CHANGELOG.md`                                        | The bullet.                                                                                                                                                                                                                                                                       |

### What a chain snapshot now restores to

- The Primary enters the chain; the session is new (port, password, generation), so the restored chain  
  is exactly as trustworthy as a freshly enabled one.
- AUX the table admits ride the chain (the config compiler attaches the hop per `CD-04`); a `Mu`/  
  Xray-backend member is **skipped with the protocol named**, a QUIC-over-QUIC member is kept **with a  
  warning**, and an AUX set that empties turns the chain **off with a warning** (`F-10`).
- Switching chain → non-chain and back recreates the members correctly on both sides: the apply  
  regenerates the config wholesale, and a WARP AUX's sidecar is restarted on the plan's hop — or  
  deliberately without one — by `T5½`.
- TUN with a chain stays closed (`S-TUN`): a chain layer with `tun: true` skips TUN with  
  `ChainTunDisabled`.

### Checks

| Command                                                                            | Result                                                   | Reason                                |
| ---------------------------------------------------------------------------------- | -------------------------------------------------------- | ------------------------------------- |
| `cargo test -p neko-control` (lib + both slices)                                   | passed — lib 145, `chain_slice` 16, `layer_slice` **19** | the rewritten test pins the open gate |
| `python3 scripts/verify-static.py`                                                 | **205/0 + 1 warn**                                       | check 6 pins `ADR-0142`'s values      |
| `cargo fmt --all -- --check`; both workspace checks (`--locked`, `--all-features`) | passed, warning-free                                     |                                       |
| `cargo test --workspace --locked --no-fail-fast`                                   | **1391 / 6 / 6**                                         | the 6 are the known environmental set |
| `cargo clippy … --all-features` + added-line attribution                           | **0 findings on added lines** (387 total, unchanged)     |                                       |

### What is still owed

**`S-R12`** — the live spike: a chain of real nodes restored end to end. What opened is the capability;  
the verification is the same "live-unverified" status the rest of the feature carries, and a failing  
live chain restore now exercises the transaction's rollback rather than being unreachable.

---

## 12. The group manager acted on the wrong group, and the two protected rows now refuse by name

Found by the owner, running the packaged build: *"G группа неверно индекс вычисляется — мы учитываем
warp и zapret группы виртуальные и переходы вроде работают; но когда жмем D — то запускается удаление
не той группы."* Both halves are recorded here — the index defect and the safeguard the same report
asked for.

### 12.1 The defect: a position is not a `groups` index

The `G` modal's cursor is a **position in the walk order** — the same order `modal::group_manager_rows`
draws: the virtual `Zapret` entry first while the raw tier is on, then the stored groups in
`group_order()`'s order. Three of the modal's per-group keys read that position correctly, through the
walk; **`D` and `e` did not** — they read `state.groups.get(index - offset)`, the row the *database*
happens to hold at that slot.

The two numbers are equal only in the default view, and there are two ways to leave it:

| Condition | What `groups[index - offset]` gives |
|---|---|
| A sort is applied (`s`) | `group_order()` is a **permutation** of `groups`, so the slot names some other group. With four groups sorted by name the walk reads `WARP, Default, alpha, Zeta` while `groups` reads `Zeta, alpha, Default, WARP` — every position disagrees. |
| The `WARP` group is hidden (`w`) | `group_order()` **drops** the row, so the walk is one shorter than `groups` and every position after it shifts by one. |

So `D` confirmed the deletion of a group the cursor was not on — a destructive key reading a stale
order. The same report suspected the *measurements* were leaving directly; that turned out to be a
display bug (§11.2). This one was real.

A second, quieter half of the same defect: the cursor's wrap count was `groups.len() + offset` rather
than `group_count()`. With `WARP` hidden that is one more than the list has rows, so `↑` from the top
could land the cursor on a row nothing is drawn for — where `D` and `e` then did nothing at all and
showed no error.

### 12.2 The fix

One conversion, used by every per-group key:

* `manager_group_ref(state, index) -> Option<GroupRef>` — the entry at a walk position, via
  `UiState::group_ref_at`. The virtual entry and a position past the end answer `None`.
* `manager_group(state, index) -> Option<GroupSummary>` — the stored group that reference names.
* `positions` is now `state.group_count()`, the walk's length.

`Shift+↑↓`/`KJ` (reorder) and `s` (sort) already went through `group_order()`; they now go through the
same helper, so there is one answer to "which row is the cursor on" in the whole arm.

### 12.3 The safeguard: the two rows a user must not delete

`D` on either of them now opens **`ModalState::GroupDeleteRefused`** instead of a delete confirmation:

* **The virtual `Zapret` entry** — a view over the raw tier's strategies with no row behind it. The
  refusal says press **`z`**, which turns the tier off and takes the entry out of the list.
* **The `WARP` group** — a real, deletable-looking row that is where acquired nodes live. Deleting it
  would not switch WARP off; it would drop the tunnels and leave the next acquire with nowhere to put a
  node. The refusal says press **`w`**, which hides the group.
* A raw-tier **storage partition** (`!GroupKind::is_user_group()`) that ever reaches the list is
  treated as `Zapret` and gets the same answer.

A modal rather than the inline `error` line the other refusals in this modal use, because the sentence
the user needs is three clauses and a key, and the error line is one line of a list they are scrolling
past. `Enter` and `Esc` both dismiss it and return the cursor to the row it was raised on.

### 12.4 Files

| File | Change |
|---|---|
| `crates/neko-tui/src/app.rs` | `manager_group_ref` / `manager_group` / `group_delete_refusal` + `ProtectedRow`; the `D`, `e`/`v`/`E`, reorder and sort-follow paths read the walk; `positions` is `group_count()`; the `GroupDeleteRefused` arm and its `Esc` return |
| `crates/neko-tui/src/state.rs` | `ModalState::GroupDeleteRefused { title, body, manager_index }` |
| `crates/neko-tui/src/modal/mod.rs` | its render arm |

### 12.5 Checks

| Check | Result |
|---|---|
| `cargo test --workspace --locked --no-fail-fast` | **1396 passed / 6 failed / 6 ignored** — the 6 are the known environmental `ps` failures |
| `cargo test -p neko-tui --lib group_manager_tests` | **5 passed / 0 failed** (all five new) |
| `cargo fmt --all -- --check` | clean |
| `cargo check --workspace --all-targets --all-features --locked` | warning-free |
| `cargo clippy -p neko-tui --all-targets --all-features --locked --no-deps` | **exit 0**, no findings on added lines (attribution against `git diff -U0`) |
| `python3 scripts/verify-static.py` | **205 passed / 0 failed / 1 warn** (the in-tree `dist`/`target` hygiene notice) |

The five tests: the cursor reads the walk order and not the database slot (under a name sort); a hidden
`WARP` group shortens the walk below the database count; the virtual `Zapret` entry is refused and the
refusal names `z`; the `WARP` group is refused and the refusal names `w` (and *not* `z`); and an
ordinary group is **not** refused — the safeguard must not fire on everything.
