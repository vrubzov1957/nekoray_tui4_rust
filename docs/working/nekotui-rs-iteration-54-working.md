# nekotui-rs — iteration 54 working document (the raw tier's state across a restart)

Base: `HEAD` = `3eb4904` (iteration 53's three follow-ups committed, tree clean).
Branch: `main`. Environment: macOS arm64, Rust 1.99.0, `export PATH="/opt/homebrew/bin:$PATH"`.
Disk: **12 GiB free, 98 % full** — every build must be watched (`df -h .` before a long run).

---

## 0. The task, split into numbered items with a checkable done-criterion

The request, verbatim (translated): *zapret is enabled — also in background-service mode — and after
closing and reopening the app, although the zapret container is still working, the zapret group is not
enabled in the interface. Pressing `z` at that moment lights the zapret button blue for a second and
then white — i.e. it shuts down a working zapret container. Make it save the state of the zapret group
correctly.*

| # | Item | Done-criterion |
| --- | --- | --- |
| 1 | Find out **which** half loses the state (storage or the interface) | the store's row and the daemon's `GET /v1/zapret/engine` are read on the live machine and the answer is recorded in §3 |
| 2 | Fix the loss at its cause, not at the symptom | the interface reports the tier **on** after a reopen while a container exit is steering; the change is one rule, applied at every site that can lose it |
| 3 | `z` must mean what the interface says | with the tier shown on, `z` stops it (unchanged); with it shown off, `z` must not stop a live tier |
| 4 | A test that fails before the fix and passes after | §5.2 — a unit test that drives the real rebuild path and asserts the tier survives it |
| 5 | A static guard so the rule cannot be forgotten again | `scripts/verify-static.py` reports 0 failed with the new assertion |
| 6 | ADR, CHANGELOG, report, and this document's final state | `ADR-0148` at the next free number; one `Unreleased — iteration 54` block; report written |
| 7 | **Follow-up (the maintainer, mid-iteration): `f` darkens a tier it says it raised** | the restore's zapret half is container-placement writes that emit no event, while its preparation's stop *is* reported — the `OperationFinished` arm reads the tier back for a `LayerRestore`, and a test proves it |

---

## 1. Code map — what owns what

| File | Owns | Role here |
| --- | --- | --- |
| `crates/neko-tui/src/app.rs` | the event loop, `apply_backend_event`, `run_blocking`, every pending slot | **the defect lives here**; `Event::ResyncRequired`'s arm rebuilds the state and forgets the raw tier |
| `crates/neko-tui/src/state.rs` | `UiState`, `from_bootstrap`, `zapret_enabled`/`zapret_active`/`zapret_control`, `zapret_entry_present` | read only — the predicates are already correct; the *input* they are given is not |
| `crates/neko-tui/src/render.rs` | `ZapretControl` → colour | read only: `Off` is `HEADER_MUTED` (white), `Armed` `BLUE`, `Active` `PURPLE`, `Lost` `RED` |
| `crates/neko-control/src/zapret.rs` | `ZapretService::{engine_snapshot, arm, enable, disable, exit_up, exit_down}` | read only: `engine_snapshot` is a plain `db.zapret_engine_state()` |
| `crates/neko-control/src/app.rs` | `AppService::{zapret_engine, zapret_catalog, bootstrap, service_status}` | read only: the routes the TUI calls |
| `crates/neko-control/src/event_hub.rs` | the replay ring | read only: `Replay::Gap` is what a fresh subscriber gets |
| `crates/neko-api/src/server.rs` | `GET /v1/events` | read only: `cursor = 0` + a ring whose front is far ahead ⇒ `ResyncRequired{event replay gap}` |
| `crates/neko-api/src/client.rs` | `Client::{Embedded, Remote}` | read only: the first connect sends no `Last-Event-ID` |
| `crates/neko-store/src/actor.rs` | `zapret_engine_state` read/write | read only: the row is correct and survives — see §3 |
| `scripts/verify-static.py` | 218 textual invariants | +1 assertion (§5.3) |

**Not touched:** `crates/neko-runtime/**` (the container exit, the coordinator, the journal),
`crates/neko-store/**` (no migration — the row is not the problem), `crates/neko-api/**` (no route
change), `bins/**`. Nothing about *saving* is broken; only the read-back into a fresh interface is.

---

## 2. What the code does today, in the order that matters

1. `bins/nekotuid` runs as the background service and owns `~/Library/Application Support/NekoTUI/catalog-v1.sqlite3`.
2. The TUI's `app::run` reads `bootstrap()` + `service_status()`, then subscribes to `events()`.
3. `run_blocking` builds `UiState::from_bootstrap(bootstrap)`, then calls
   `refresh_zapret_state(...)` **once**, before the first frame, with the comment that says exactly
   why: *"the bootstrap carries the runtime the coordinator knows about, which on a fresh process is
   nothing, while the raw tier can be live from a previous session … reading it here is what makes the
   first frame honest"*.
4. `Client::Remote::events` opens `GET /v1/events` with **no** `Last-Event-ID`.
5. The server sets `cursor = 0`; the ring's front is `1319052`, so `after + 1 < first` ⇒
   `Replay::Gap` ⇒ it yields `ResyncRequired { reason: "event replay gap" }` **to every fresh client**.
6. The event pump task started in step 2 has already queued that envelope; `run_blocking`'s loop
   drains it **after** step 3, so the order is deterministic, not a race.
7. `apply_backend_event`'s `Event::ResyncRequired` arm re-reads `bootstrap()` and
   `service_status()`, preserves `traffic`, `graph`, `service`, `flash*`, `backend_transition` by
   hand — and does `*state = UiState::from_bootstrap(b)`.
8. `from_bootstrap` sets `zapret: ZapretEngineSnapshot::default()` — and that default is
   `status: ZapretEngineStatus::Idle`, which is **a claim**, not an absence.
9. `zapret_enabled()` is now false ⇒ `zapret_entry_present()` false (the virtual group is gone) and
   `zapret_control()` = `ZapretOff` (white).
10. `z` calls `refresh_zapret_engine` **first**, which reads `running`, so `zapret_toggle_stops()` is
    true ⇒ `PlaneIntent::ZapretOff` ⇒ `ZapretService::disable()` ⇒ `exit_down(All)` removes the
    container. The header paints `Armed`/`Active` for the frame(s) the teardown takes, then white.

---

## 3. The live evidence (read-only; nothing was stopped, nothing was written)

A working copy is present and it is the reported configuration: **background-service mode**.

| Fact | Command | Result |
| --- | --- | --- |
| the container exit is up | `docker ps -a` | `nekotui-zapret-exit-2082  Up 44 minutes  nekotui-zapret-exit:latest` |
| the daemon owns the store | `lsof … catalog-v1.sqlite3` | `nekotuid 82872` |
| the daemon has been up across the reopens | `$TMPDIR/NekoTUI-501/daemon.json` | `pid 82872`, started `Wed Oct 14 18:43:20 2026` |
| **the row is correct** | `sqlite3 … "SELECT status, active_strategy_id FROM zapret_engine_state"` | `running \| 01a11769-…-2a564d792e53` |
| the catalog agrees | `sqlite3 … "SELECT name, active FROM zapret_strategies WHERE active=1"` | `general EXP [flowseal] \| 1` |
| the row was written when the exit started | `date -r 1792181522` | `2026-10-16 23:12:02 +0300` (the exit was 44 min old at 23:56) |
| **the daemon answers `running`** | `curl -H "Authorization: Bearer $(cat …/daemon.token)" /v1/zapret/engine` | `{"status":"running","active_strategy_id":"01a11769-…","generation":2}` |
| the daemon lists the exit | `… /v1/zapret/exit` | `host_port 2082, strategy "general EXP [flowseal]", engine nfqws1, running true, probe false` |
| **a fresh subscriber gets a resync, not the ring** | `curl -N … /v1/events \| head -c 1200` | `seq 0 … {"type":"resync_required","data":{"reason":"event replay gap"}}` |

**So: the store is right, the daemon is right, and the interface is wrong.** The saving half of the
request is already correct and must not be touched; the *restoring* half is the defect.

### Hypotheses, and how each was checked

| # | Hypothesis | Check | Result |
| --- | --- | --- | --- |
| H-1 | the state is never persisted | read `zapret_engine_state` on the live machine | **rejected** — `running`, with the strategy id and `updated_at` matching the exit's start |
| H-2 | `nekotuid`'s startup wipes it | `recover_before_runtime_start` only reaps the **journal**; the exit is not in it (it is not a coordinator slot) | **rejected** |
| H-3 | the TUI reads a different store | `AppPaths::db_file()` on macOS is `data_dir/catalog-v1.sqlite3` = the file `nekotuid` holds; the `data/` subdirectory is a leftover from a `NEKOTUI_HOME` run | **rejected** |
| H-4 | the runtime's zapret watch pushes a stale `Idle` on subscribe | `coordinator.rs` never sends on `zapret_wtx` outside the command loop, and `watch::Receiver::changed()` only fires after the receiver exists | **rejected** |
| H-5 | a replayed historical `ZapretEngineChanged` overwrites the fresh read | fetched the replay: `cursor 0` against a ring front of `1319052` is a **gap**, so no historical event is sent at all | **rejected — and it is what led to H-6** |
| H-6 | the fresh connection's `ResyncRequired` rebuilds the state from a source that cannot describe the raw tier | read the arm; `from_bootstrap` sets `ZapretEngineSnapshot::default()` = `Idle`; the arm re-reads `bootstrap` + `service_status` only | **CONFIRMED — this is the cause** |
| H-7 | the container placement never emits `ZapretEngineChanged`, so no event can correct it afterwards | the exit path is `enable_exit` → `record_placement_running` (a store write); the bridge watches the coordinator's slot | **confirmed, and it is why the wrong state sticks** |
| H-8 | embedded mode has the same defect | `Client::Embedded` subscribes to the hub's broadcast with no replay, so no `ResyncRequired` is produced | **no** — the defect is daemon-mode only, which is what the report said |

---

## 4. Plan, with the state of each item

| # | Step | State |
| --- | --- | --- |
| P1 | extract the post-bootstrap seeding into one named function (`seed_after_bootstrap`) | done |
| P2 | call it at **every** site that rebuilds `UiState` from a bootstrap (startup, `ResyncRequired`, config import) | done |
| P3 | unit test: the rebuild path keeps the tier the backend reports | done — `mod resync_tests`, two tests, proven non-vacuous (`Idle` vs `Running`) |
| P4 | `verify-static.py`: the arm must call the seeding function | done — `check_resync_invariants`, 4 assertions, two mutation probes |
| P5 | ADR-0148, CHANGELOG, report, this document | done |

**Decided against, with the reason:**

* **Preserving `state.zapret` across the rebuild instead of re-reading it.** Cheaper and pure, and it
  is what the arm already does for `traffic`/`graph`/`flash` — but it is wrong for two of the three
  resync reasons. `backend instance changed` means the state belongs to a *different* daemon, and
  `client event lag` means events were missed, and a missed `ZapretEngineChanged` is exactly a change
  to this field. Re-reading is right in all three cases.
* **Making the fresh connection stop producing a `ResyncRequired`** (a server-side `cursor = None`
  case). It would remove today's trigger, but not the defect: the same arm runs on a lagged client and
  on an instance change, and it would still wipe the raw tier. The client's handling is what must be
  correct.
* **Putting the raw tier into `BootstrapSnapshot`.** The project moved *away* from subsystem snapshots
  in the bootstrap (`ADR-0117`), and the engine has its own route for the reason `zapret-open-work.md`
  §4.2 gives.
* **Making `exit_down` rewrite the engine row.** It is a real gap — the row can say `Running` while
  nothing steers, and `zapret_strategy_steering`'s own doc records it — but it is the **opposite**
  direction from the report and it has a deliberate mitigation (the colour reads the exit list). Left
  open, named in the report.

**Risks, and what must not break:**

* `seed_after_bootstrap` runs `resolve_runtime_servers`, which the resync arm did not call before. It
  is a no-op when nothing is unresolved and is what `Event::RuntimeChanged` already does, so the
  addition is a correction rather than a change of intent.
* Both added reads are blocking, on a path that already blocks twice (`bootstrap`, `service_status`).
  The rule "the draw path and the keystroke path await nothing" is not violated: this arm is neither.
* `zapret_exits` and `zapret_router_strikes` are still reset by a resync. That is *honest* rather than
  wrong (`None` is "not looked", not "none"), and the periodic router check refills it within
  `ROUTER_CHECK_INTERVAL` (5 s). Named in the report rather than fixed.

---

## 4b. The follow-up, added mid-iteration: `f` darkens a tier it says it raised

The maintainer reported it after the first fix was in and working: with zapret already steering (the
control purple after the reopen fix), `f` restoring a snapshot that contains it left the control
**dark** while the footer said *"snapshot restored in part: 3 connections and 1 zapret raised;
skipped: none"*.

**The trace that makes it certain** (no reproduction on the live machine was needed, and none was run
— a restore would have moved the user's connections):

| Step | Code | Reports itself? |
| --- | --- | --- |
| the restore's preparation stops exits | `zapret_prepare` → `ZapretService::disable` (chain `Off→On`) → `runtime.zapret_stop()` → `Command::ZapretStop` → `zapret_wtx.send(plane_after(slot, Stopped))` | **yes** — `Idle` |
| the restore raises the snapshot's exits | T8 → `enable_at` → `enable_exit` → `exit_up` + `record_placement_running` → the store row `running` | **no** |
| the restore arms an empty tier | T10 → `arm()` → the store row `Armed` | **no** |

The event the interface is pushed is fed by the **coordinator's watch**, and a container exit is not a
slot of that coordinator (`ADR-0041`). So the one `ZapretEngineChanged` the restore produces says
`Idle` over a tier it has already raised again: the footer right, the row right, the control wrong.

**The fix** is decision 5 of `ADR-0148`: `apply_backend_event`'s `OperationFinished` arm reads the raw
tier back for `OperationKind::LayerRestore`, through the same `refresh_zapret_state` the sweep arm
already used for its catalogue — which also re-reads the catalogue, because
`record_placement_running` moves the `active` flag.

**The deeper cause is named, not fixed:** the container placement is the raw tier's *main* path and it
does not publish to the event stream, so every client is only as fresh as its last read. Reading back
at the named points fixes the interface; a CLI `zapret enable` against a running daemon is still
invisible to a connected TUI until something re-reads. Making the placement report itself is an
architecture decision (who owns the truth — the coordinator's plane or the store row) and is the next
iteration's candidate.

---

## 5. Checks

### 5.1 Commands

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` (after the last edit) | see §5.4 |
| `cargo check --workspace --all-targets --locked` | see §5.4 |
| `cargo check --workspace --all-targets --all-features --locked` | see §5.4 |
| `cargo test --workspace --locked --no-fail-fast` | see §5.4 |
| `scripts/verify-static.py` | see §5.4 |
| clippy, by **attribution** against `git diff -U0`'s added lines | see §5.4 |

### 5.2 The failing-before test

`crates/neko-tui/src/app.rs`, `mod raw_tier_tests` — **done**, as planned, with two additions the
plan did not name:

* The fixture needed `neko-store` and `neko-runtime` as **dev-dependencies** of `neko-tui`, which
  the crate did not have. Both are dev-only: the production graph still reaches the machine
  through `neko-control`/`neko-api`, and neither adds a compilation unit the workspace does not
  already build.
* A second, cheap test (`a_bootstrap_alone_reports_the_raw_tier_off`) pins the premise — that
  `from_bootstrap` leaves `zapret_enabled()` false — because without it the regression test could
  pass for the wrong reason.
* **§4b's restore case** is a third test in the same module (`a_finished_restore_reads_the_raw_tier_back`),
  sharing the fixture, and proven non-vacuous the same way (`left: Idle, right: Running`).

It builds a real `AppService` over a private temporary root (`neko-control/tests/layer_slice.rs`'s
harness shape, re-created rather than invented), writes `zapret_engine_state` the way the product
itself writes it (the container placement writes the store row and nothing else), and then drives
**`apply_backend_event` with a real `Event::ResyncRequired`** through a `Client::Embedded`. It
asserts the tier is still reported on.

* Before the fix: the arm resets the snapshot to `Idle`, `zapret_enabled()` is false — **the
  assertion fails**, `left: Idle, right: Running`.
* After the fix: the arm re-reads the row, `zapret_enabled()` is true.

### 5.3 The static guard

`scripts/verify-static.py`: `check_resync_invariants()` — **done**, **five** assertions. Textual, and
a **fuse, not a proof**, in the words `check_lan_share_invariants` already uses. It asserts that
every `UiState::from_bootstrap` call site in `neko-tui` is accompanied by the seeding function in
the same arm, so a fourth rebuild site cannot be added without the read-back — and that a finished
restore reads the tier back for a `LayerRestore`.

Two things the plan did not name:

* `_top_level_functions()` was added — `_function_body` finds an `impl` method by its four-space
  indent, and the rule's functions are free functions at column 0.
* The pairing check excludes `seed_after_bootstrap` itself, or it fails on its own subject (0
  rebuilds, 1 read-back) — the check catching its own author, as the LAN-share guard did in
  iteration 53.

### 5.4 Results

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` (after the last edit) | **clean** |
| `cargo check --workspace --all-targets --locked` | **clean** |
| `cargo check --workspace --all-targets --all-features --locked` | **clean** |
| `cargo test --workspace --locked --no-fail-fast` | see the report's §4 |
| `scripts/verify-static.py` | **223 / 0 / 1** |
| clippy, by **attribution** against `git diff -U0`'s added lines | **0 findings on added lines** (scoped to `-p neko-tui`, the only Rust this iteration changed) |

Disk: 12 GiB free at the start; `cargo clean --profile dev` reclaimed 7.7 GiB mid-iteration; the
final suite ran on 22 GiB free.

Two machine-level findings during the final run, both recorded in the report's §7 and neither
caused by this iteration's change: `layer_slice`'s
`capture_without_container_runtime_saves_without_exits` is not hermetic (it reads the **host's**
Docker), and the host's exit container disappeared while the engine row still said `running` —
the `exit_down` gap this iteration deliberately leaves open, observed live.

---

## 6. Late follow-up — a restore is one transaction (`ADR-0149`)

### 6.1 What the maintainer reported, after §5's fix was live

1. The restore works — three connections come up, the zapret exit is raised — and the interface still
   finishes **red**: *"snapshot restored in part: 3 connections and 1 zapret raised; skipped: none"*.
2. During the restore the `zapret` control goes **white** and the virtual group leaves the walk, then
   comes back — "не знаем так задумывал ты или нет, но так есть".

The instruction that goes with it: restore is meant to be **one transaction**, staged in the right
order; an auxiliary non-critical part may be skipped *only* when it really cannot be raised — and on
the reporting machine nothing could not be (colima/Docker present, strategies downloaded and matching,
ports free, the container up before the restore). No error where there is no error, neither at startup
nor on `f`.

### 6.2 The two causes

| Symptom | Cause |
| --- | --- |
| "in part … skipped: none", red | `T11` decided with `skipped.is_empty() && warnings.is_empty()`. A **warning** is a fact about something the restore *did* raise (handbook §8.5); a **skip** is something it could not give. The reporting machine's plan carries a chain and a zapret exit, which is `CD-13`/`M-6` — `LayerWarning::ZapretDirectWhileChain`, a true and expected statement, turned into `ErrorCode::LayerPartial` (red log, red flash, HTTP 409). |
| the control white mid-restore | `zapret_prepare` stops every exit as the transaction's opening move and that stop **is** reported (`disable` → `zapret_stop` → coordinator → `Idle`), while the raise that follows is a container-placement write that emits **nothing** (`ADR-0041`). The one event the window receives during a restore is the transaction's own intermediate. §1.5 fixed the *end*; the *middle* was still answered from an intermediate. |

### 6.3 The fix, as a rule rather than a patch

- **`skipped` decides the outcome; `warnings` only ever add a clause.** Three shapes: whole → success;
  whole-but-warned → success that names the warning in its own clause and logs it at `warn`; skipped →
  `LayerPartial` naming both. The rule is a pure function, `restore_outcome`, so a test can hold it —
  a 350-line transaction is unreachable from a test.
- **One wording for a warning**: `LayerWarning::text` in `neko-domain`; the copy in `layer_view` is
  deleted. The confirmation prints what the restore *will* do and the outcome prints what it *did*.
- **A transaction's intermediates are not answers**: `UiState::restore_tier_hold`, taken from the
  tier's answer when the transaction is first seen (the answer it has not touched yet) and dropped when
  it ends. While held, the group stays in the walk and the control reads `Armed` — **blue**, *on and
  waiting* — never `Active` (purple, *carrying traffic*), because nothing is steering while the exits
  are down.
- **The confirmation asks `Continue?` when nothing is skipped.** "Restore the rest?" is the question a
  *loss* asks, and a warning is not a loss.

Deliberately **not** changed: which elements can be skipped. §8.5's warning list and the skip reasons
are untouched — the defect was the *severity*, not the policy.

### 6.4 Checks and results

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | **clean** |
| `cargo check --workspace --all-targets --locked` | **clean** |
| `cargo check --workspace --all-targets --all-features --locked` | **clean** |
| `cargo test --workspace --locked --no-fail-fast` | **1491 / 6 / 6** — the 6 are the known environmental `ps` ones; §7.1's flake passed this run |
| clippy, by **attribution** over `git diff -U0`'s added lines | **0 findings on added lines** (`-p neko-tui -p neko-control -p neko-domain`) — two findings in this section's own code were found and fixed by it: `format_push_string` and a redundant `clone` |
| `scripts/verify-static.py` | **228 / 0 / 1** (+5: `check_layer_transaction_invariants`) |

Non-vacuity: four tests, each probed — putting `warnings` back into `T11`'s condition reproduces the
reported line verbatim; removing the hold's disjunct fails on *"the control is white and the group is
gone mid-restore"*. The guard's probe: mentioning `ErrorCode::LayerPartial` before
`if outcome.complete {` fails its assertion.

Two tool-level notes worth keeping: `_function_body` needed the `pub(crate)` prefixes — `run_restore`
is `pub(crate) async fn`, and an empty body would have made the assertion pass vacuously; and the
attribution scope widened to three crates because this section touches `neko-control` and
`neko-domain`, not only `neko-tui`.

### 6.5 Named, not fixed

- **A resync landing mid-restore re-introduces the flicker**: a rebuild resets the hold while
  `layer_restore_running()` comes back true from the bootstrap. The end-of-transaction read-back still
  settles it. Keeping the hold across a rebuild is a different question.
- **The container placement still publishes nothing** (`ADR-0148`'s named cause, §8.2 item 1).
- **`layer_slice` is still not hermetic** (§7.1, §8.2 item 3). It failed once during this section's
  work, passed on the clean tree, and then passed three times in a row with these changes — the host's
  container runtime being read by a fixture that assumes it is empty, not a regression.
