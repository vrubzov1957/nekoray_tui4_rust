# nekotui-rs — iteration 54 report (the raw tier's state across a reopen)

**Status: COMPLETE for everything that can be done without a stand.** The defect is fixed at its
cause, the fix is one rule applied at every site that can lose the state, and the rule is enforced
twice — by regression tests that fail when the fix is reverted, and by a static guard whose five
assertions were probed with three mutations. Nothing was left half-applied. **§7.5 is a third
defect found after this was written** — a restore reported as a failure while succeeding, and a tier
reported as off while a transaction was raising it (`ADR-0149`). It has its own section, its own
tests, its own guard and its own check figures; §4's tables were left as they stood.

**Three defects, one rule.** The report was the reopen ("the group is off while the container is
still up, and `z` then stops a working container"); the maintainer's mid-iteration follow-up was
the restore ("`f` darkens a tier the footer says it raised"); the second follow-up was the restore's
*outcome* — a restore that raised everything finishing **red** with "in part … skipped: none", and
the tier looking **off** for the whole time it ran. All three are the same hole — the interface's
raw-tier view is only as fresh as its last read, and the container placement never publishes to the
event stream — reached through three doors. §1.2 fixes the first, §1.5 the second, **§7.5 the
third** (`ADR-0149`), and §8.2 names the design decision that would close the hole rather than its
entrances. §7.5's check figures supersede §4's.

**The saving half of the request was never broken, and was deliberately not touched.** The report
said "make it save the state of the zapret group correctly"; §2 shows the store's row and the
daemon's answer were both already right, on the live machine, while the interface was wrong. The
*restoring* half — reading what was saved back into a freshly built interface — is the defect, and
that is where the iteration spent its effort.

**The fix is three lines of calls and one named function** — and then one more read-back when the
maintainer's follow-up showed the same hole through a second door (§1.5). That smallness is the
point: the cause was not missing code but a *missing read-back at two of three sites that needed
one*, and the trap that made it invisible was a constructor that looks complete.

Base: `HEAD` = `3eb4904` (iteration 53's three follow-ups committed, tree clean).
Working doc: `docs/working/nekotui-rs-iteration-54-working.md` — the task split into items with
done-criteria, the code map, the live evidence read off the machine, hypotheses `H-1`…`H-8` with
the result of checking each, and the plan.
Decision: `ADR-0148`.

Environment: macOS arm64, Rust 1.99.0, `export PATH="/opt/homebrew/bin:$PATH"`.
Disk at the start: **12 GiB free, 98 % full** — §4 records what was done about it.

---

## 1. What was done

### 1.1 The defect, in the order the machine produces it

1. zapret is enabled and steering through its container exit. The store's single row
   (`zapret_engine_state`) says `running` with the active strategy, and `updated_at` matches the
   exit's start.
2. The app is closed and reopened. `nekotuid` keeps running, keeps the store, keeps the exit.
3. The TUI builds itself: `UiState::from_bootstrap(bootstrap)`. `BootstrapSnapshot` is the
   **coordinator's** account of itself — the plan, the catalogue, the groups, the slots it owns.
   A container exit is **not a coordinator slot** (`ADR-0041`), so the bootstrap cannot describe
   the raw tier, and `from_bootstrap` fills the hole with `ZapretEngineSnapshot::default()`,
   whose status is `Idle`.
4. `Idle` is not an absence — it is the **claim** "the tier is off". Every predicate downstream
   reads it as one: `zapret_active()` false → `zapret_enabled()` false → `zapret_entry_present()`
   false (the virtual group vanishes) and `zapret_control()` = `ZapretOff` (white).
5. The startup preamble *knew* this. Its own comment said "the raw tier can be live from a
   previous session … reading it here is what makes the first frame honest", and it called
   `refresh_zapret_state` once before the first frame.
6. **And then it was thrown away.** A remote client opens `GET /v1/events` with no
   `Last-Event-ID`; the server sets `cursor = 0`; against a ring whose front is far ahead that is
   `Replay::Gap`; the server answers with `ResyncRequired { reason: "event replay gap" }` — to
   **every** fresh daemon client, every time. The envelope is already queued when the preamble
   runs, so the pump drains it immediately after step 3, and the arm does
   `*state = UiState::from_bootstrap(b)` again — re-reading only the bootstrap and the service
   status. The fresh, correct read is overwritten by the rebuild a moment later. Deterministic,
   not a race.
7. Nothing repairs it afterwards, because the container placement writes the store row and emits
   no `ZapretEngineChanged` (`ADR-0041`) — there is no event to correct a wrong reading with.
8. The next `z` calls `refresh_zapret_engine` **first**, reads `running`, decides the tier is on,
   and sends `PlaneIntent::ZapretOff`. The header paints `Armed`/`Active` for the frames the
   teardown takes, then white. **The container is gone.** That is the report, word for word:
   "the button lights blue for a second and then white, and my container is gone".

### 1.2 The fix: one named read-back, called at every rebuild

```rust
fn seed_after_bootstrap(client: &Client, rt: &tokio::runtime::Handle, state: &mut UiState) {
    resolve_runtime_servers(state, client, rt);
    refresh_zapret_state(client, rt, state);
}
```

Called at all three sites that build a `UiState` from a bootstrap:

| Site | When | Before this iteration |
| --- | --- | --- |
| `run_blocking`'s preamble | once, before the first frame | seeded (the comment knew why) |
| `apply_backend_event`'s `ResyncRequired` arm | **every fresh daemon connection** | **not seeded — the report** |
| `handle_modal_key`'s `ConfigImportConfirm` arm | after a config import | **not seeded — same hole, no report yet** |

The third is not hypothetical: a config import replaces the groups, the servers, the profiles and
the rules and says nothing about the raw tier, so the interface would come out of it claiming the
tier is off.

**Why naming the read-back is the fix and not just tidiness.** The omission was invisible *in the
code that made it*. `from_bootstrap` is a complete-looking constructor, and `Idle` is a plausible
answer rather than a visible hole — a caller that forgot one field looks exactly like a caller
that forgot none. `seed_after_bootstrap` turns "rebuild and also read back what a bootstrap
cannot say" into a thing with a name, and a thing with a name is checkable (§3).

Two secondary corrections rode along with the same call, both corrections rather than changes of
intent:

- **`resolve_runtime_servers` now runs on the resync path**, which it did not before. It is what
  `Event::RuntimeChanged` already does, it is a no-op when nothing is unresolved, and it closes
  the same hole for the `m` window after a resync — iteration 52 fixed that on the
  `RuntimeChanged` path only.
- **A failed read leaves the snapshot as it found it.** `refresh_zapret_engine` and
  `refresh_zapret_catalog` write only on `Ok`. A read that did not happen is not an answer, and
  turning one into "the tier is off" would be the same lie the fix exists to stop telling.

### 1.3 What was deliberately not done, and why

| Rejected | Reason |
| --- | --- |
| Preserve `state.zapret` across the rebuild instead of re-reading | It is what the arm already does for `traffic`/`graph`/`flash`, and it is **wrong** for two of the three resync reasons: `backend instance changed` means the state belongs to a *different* daemon, and `client event lag` means a `ZapretEngineChanged` was missed — which is exactly a change to this field. Re-reading is right in all three. |
| Stop a fresh connection from producing a `ResyncRequired` (server-side `cursor = None`) | Removes today's trigger but not the defect: the same arm runs on a lagged client and on an instance change and would still wipe the raw tier. The client's handling is what must be correct. |
| Put the raw tier into `BootstrapSnapshot` | The project moved *away* from subsystem snapshots in the bootstrap (`ADR-0117`), and the engine has its own route for the reason `zapret-open-work.md` §4.2 gives. It would also make the bootstrap a machine snapshot, which is the thing it deliberately is not. |
| Make the omission a compile error by hiding `from_bootstrap` | The constructor is legitimately used by `state.rs` and by tests; a TUI-local wrapper would still be skippable by calling the public one. The static guard (§3) is the enforceable half. |

**Left open, named rather than fixed** (both are real, and both are the *opposite* direction from
the report):

- `exit_down` does not rewrite the engine row, so the row can say `Running` while nothing steers.
  It has a deliberate mitigation — the `z` colour reads the exit list, not only the row. §7
  records this being **observed live** during the iteration.
- A rebuild still resets `zapret_exits` and `zapret_router_strikes`. That is *honest* rather than
  wrong — `None` is "not looked", not "none" — and the periodic router check refills the strikes
  within `ROUTER_CHECK_INTERVAL` (5 s).

### 1.4 The regression test, and why the fixture is a real service

`crates/neko-tui/src/app.rs`, `mod resync_tests`. Two tests.

The thing under test is a **read that has to happen**, and its absence is invisible in a state
assembled field by field: a hand-built `UiState` would assert whatever the author wrote into it.
So the fixture is a real `AppService` over a private temporary root — a real database, a real
coordinator, **no engine installed** — and the tier is written exactly the way the container
placement writes it: the store row, and nothing else. That is also what makes the test honest
about *why the wrong reading sticks*: there is no event to correct it with, because the placement
does not emit one. `neko-control`'s `tests/layer_slice.rs` states the rule this follows — a
scenario written against a fake engine asserts the fake.

Two tests, and the split is deliberate:

- **`a_bootstrap_alone_reports_the_raw_tier_off`** — cheap, no fixture. Pins the *premise*:
  `from_bootstrap` leaves `zapret_enabled()` false. If that were ever `true`, the read-back would
  be decorative and the expensive test would be proving nothing.
- **`a_resync_keeps_the_tier_the_backend_reports`** — the regression. Builds the service, writes
  the row, builds the state from a real bootstrap, asserts the premise holds, drives
  **`apply_backend_event` with a real `Event::ResyncRequired`** through a `Client::Embedded`, and
  asserts three things: the arm repaints (`UiInvalidation::Full`), the snapshot is `Running`, and
  `zapret_enabled()` is true.

**The fixture needed two dev-dependencies**, `neko-store` and `neko-runtime`, which `neko-tui`
did not have. Both are **dev-only**: the production graph still reaches the machine through
`neko-control`/`neko-api`, and neither crate adds a compilation unit the workspace does not
already build. The reasoning is written on the `Cargo.toml` entry.

**Proven non-vacuous**: with `seed_after_bootstrap(client, rt, state)` deleted from the resync
arm, the regression test fails with

```
assertion `left == right` failed: the resync rebuilt the state from a source that cannot
describe the raw tier and did not read it back
  left: Idle
 right: Running
```

which is the report, reproduced as a diff between two enum variants.

---

## 1.5 The follow-up: `f` darkens a tier it says it raised

Reported by the maintainer **after** the first fix was in and working, which is the strongest kind of
follow-up: the reopen was fixed, and the next thing the user tried broke for a *second* reason.

> когда жмем `f` (восстановить снапшот) и там был zapret — то даже если после перезапуска он нашел что
> zapret работает (иконка сиреневая вверху), то `f` гасит zapret, а внизу пишет "snapshot restored in
> part: 3 connections and 1 zapret raised; skipped: none"

### The trace that makes it certain

No reproduction on the live machine was needed, and none was run — a restore would have moved the
user's connections. The code is explicit about who reports itself:

| Step | Code | Reports itself? |
| --- | --- | --- |
| the restore's preparation stops exits | `zapret_prepare` → `disable` (chain `Off→On`) → `runtime.zapret_stop()` → `Command::ZapretStop` → `zapret_wtx.send(plane_after(slot, Stopped))` | **yes** — `Idle` |
| the restore raises the snapshot's exits | T8 → `enable_at` → `enable_exit` → `exit_up` + `record_placement_running` → the store row `running` | **no** |
| the restore arms an empty tier | T10 → `arm()` → the store row `Armed` | **no** |

The event the interface is pushed is fed by the **coordinator's watch**, and a container exit is not a
slot of that coordinator (`ADR-0041`). So the one `ZapretEngineChanged` the restore produces says
`Idle` over a tier it has already raised again — the footer right, the row right, the control wrong.

It is the **same hole as §1.1, through a second entrance**: the interface's raw-tier view is only as
fresh as its last read, and the one event that should carry the truth is fed by a channel the main
path never writes.

### The fix, and the rule it extends

`ADR-0148`'s decision 5: `apply_backend_event`'s `OperationFinished` arm reads the raw tier back for
`OperationKind::LayerRestore`, through the same `refresh_zapret_state` the sweep arm already used for
its catalogue — which also re-reads the catalogue, because `record_placement_running` moves the
`active` flag the row marker falls back to. The arm already blocked for a `ZapretTest`, so this is the
same shape of read in the same place, not a new kind of blocking.

**The deeper cause is named, not fixed.** The container placement is the raw tier's *main* path and it
does not publish to the event stream, so every client is only as fresh as its last read. Reading back
at the points this iteration names fixes the interface; a CLI `zapret enable` against a running daemon
is still invisible to a connected TUI until something re-reads. Making the placement report itself is
an architecture decision — who owns the truth, the coordinator's plane or the store row — and it is
§8.2's first candidate.

### The test, and its probe

`app::raw_tier_tests::a_finished_restore_reads_the_raw_tier_back`, in the same module and on the same
fixture as §1.4's tests (the module was renamed from `resync_tests` because it now covers the broader
rule). It assembles the state to the **post-stop** reading the restore's preparation reported — the
only thing the interface was told — drives a real `Event::OperationFinished` for `LayerRestore`, and
asserts the tier comes back `Running` and the control lights.

Non-vacuous: with `refresh_zapret_state` deleted from the restore's arm, it fails
`left: Idle, right: Running`.

---

## 1.6 Changed and new files

### Modified

| File | Change |
| --- | --- |
| `crates/neko-tui/src/app.rs` | **the defect and both fixes.** `seed_after_bootstrap` extracted and called at all three `from_bootstrap` sites; the `OperationFinished` arm reads the raw tier back for a `LayerRestore`; `mod raw_tier_tests` (renamed from `resync_tests`) with three tests and the fixture they share. |
| `crates/neko-tui/Cargo.toml` | `[dev-dependencies]` gained `neko-store` and `neko-runtime` — the two crates the fixture builds a real service out of. Dev-only. |
| `scripts/verify-static.py` | `check_resync_invariants()` — five assertions; `_top_level_functions()` for column-0 functions; registered in `main()`. |
| `CHANGELOG.md` | one `Unreleased — iteration 54` block, newest at the top. |
| `Cargo.lock` | two entries for crates already in the graph (`neko-store`, `neko-runtime` as `neko-tui`'s dev-deps). |

### New

| File | Content |
| --- | --- |
| `docs/adr/ADR-0148-a-rebuild-from-a-bootstrap-reads-the-raw-tier-back.md` | the decision, five decisions long after the follow-up, with eight evidence rows. |
| `docs/iteration_reports/nekotui-rs-iteration-54-report.md` | this file. |
| `docs/working/nekotui-rs-iteration-54-working.md` | the reconnaissance, the code map, the live evidence, `H-1`…`H-8`, the plan, and §4b for the follow-up. |

**3 new test functions**, in one module, over one fixture.

---

## 2. The live evidence, and what it ruled out

Read off the machine before anything was changed. Read-only throughout: nothing was stopped,
nothing was written.

| Fact | Command | Result |
| --- | --- | --- |
| the container exit is up | `docker ps -a` | `nekotui-zapret-exit-2082  Up 44 minutes  nekotui-zapret-exit:latest` |
| the daemon owns the store | `lsof … catalog-v1.sqlite3` | `nekotuid 82872` |
| **the row is correct** | `sqlite3 … "SELECT status, active_strategy_id FROM zapret_engine_state"` | `running \| 01a11769-…-2a564d792e53` |
| the catalog agrees | `sqlite3 … "SELECT name, active FROM zapret_strategies WHERE active=1"` | `general EXP [flowseal] \| 1` |
| the row was written when the exit started | `date -r 1792181522` | `2026-10-16 23:12:02 +0300` |
| **the daemon answers `running`** | `curl … /v1/zapret/engine` | `{"status":"running","active_strategy_id":"01a11769-…","generation":2}` |
| the daemon lists the exit | `… /v1/zapret/exit` | `host_port 2082, strategy "general EXP [flowseal]", engine nfqws1, running true, probe false` |
| **a fresh subscriber gets a resync, not the ring** | `curl -N … /v1/events \| head -c 1200` | `seq 0 … {"type":"resync_required","data":{"reason":"event replay gap"}}` |

**So: the store is right, the daemon is right, and the interface is wrong.** The saving half of
the request is already correct and was not touched; the *restoring* half is the defect.

### The hypotheses, and how each fell

| # | Hypothesis | Result |
| --- | --- | --- |
| H-1 | the state is never persisted | **rejected** — the row says `running`, with the strategy id and an `updated_at` matching the exit's start |
| H-2 | `nekotuid`'s startup wipes it | **rejected** — `recover_before_runtime_start` reaps the **journal**, and the exit is not in it |
| H-3 | the TUI reads a different store | **rejected** — `AppPaths::db_file()` resolves to the file `nekotuid` holds |
| H-4 | the runtime's zapret watch pushes a stale `Idle` on subscribe | **rejected** — `coordinator.rs` never sends on `zapret_wtx` outside the command loop |
| H-5 | a replayed historical `ZapretEngineChanged` overwrites the fresh read | **rejected — and it led to H-6**: `cursor 0` against a ring front of `1319052` is a *gap*, so no historical event is sent at all |
| H-6 | the fresh connection's `ResyncRequired` rebuilds the state from a source that cannot describe the raw tier | **CONFIRMED — the cause** |
| H-7 | the container placement never emits `ZapretEngineChanged`, so no event can correct it | **confirmed** — and it is why the wrong state sticks |
| H-8 | embedded mode has the same defect | **no** — `Client::Embedded` subscribes with no replay, so no resync is produced. The defect is daemon-mode only, which is what the report said |

---

## 3. The static guard: five assertions, and three mutations that prove they fire

`scripts/verify-static.py`, `check_resync_invariants()`. Textual, and a **fuse, not a proof**, in
the words `check_lan_share_invariants` already uses — the evidence is the test set; this is what
keeps a later refactor from quietly deleting it.

1. **`seed_after_bootstrap` is the read-back, and it reads both halves a bootstrap omits.** Both,
   because they are two different facts about the machine that no bootstrap carries: which servers
   the applied connections point at, and what the raw tier is doing.
2. **Every `from_bootstrap` rebuild is paired with a `seed_after_bootstrap` read-back, counted per
   function.** Per function and not globally, because the global count is what a new arm inside an
   already-seeded function would preserve — `apply_backend_event` would still have three of each
   while one arm rebuilt alone. `seed_after_bootstrap` itself is excluded, and the exclusion is
   the point rather than a convenience: it *is* the read-back, so it holds one call to
   itself-worth of the rule and no rebuild at all. (The first run of this check failed on exactly
   that, which is the check catching its own author — the same thing the LAN-share guard did in
   iteration 53.)
3. **The rebuild sites are exactly the three `ADR-0148` names.** Named rather than counted, so a
   fourth site is a *deliberate* edit to the check — which is the moment the author is told it
   must go through `seed_after_bootstrap`.
4. **The resync arm reads the raw tier back *after* it rebuilds the state.** Seeding first would
   be overwritten one line later by `from_bootstrap`'s `Idle` default — a fix that reads as one
   and is not.
5. **A finished restore reads the raw tier back for a `LayerRestore`, after naming the kind** (§1.5).
   The pairing is `OperationKind::LayerRestore` → `refresh_zapret_state` **in that order**, so a
   mention without the read is still a failure.

A new helper, `_top_level_functions()`, was needed: `_function_body` finds an `impl` method by its
four-space indent, and the rule's functions are free functions at column 0, where those prefixes
never match.

**Non-vacuity, three probes, each restored afterwards:**

| Mutation | Result |
| --- | --- |
| delete the read-back from the resync arm | assertion **2** fails (`apply_backend_event: 1 rebuild(s), 0 read-back(s)`) **and** assertion **4** fails |
| **move** the read-back before `*state = UiState::from_bootstrap(..)` | assertion **4** fails **alone** — so it is doing independent work, not duplicating the count |
| delete the read-back from the restore's arm | assertion **5** fails, with the restore's own wording |

---

## 4. Checks

Run in the project's order, after the last edit.

| Check | Command | Result |
|---|---|---|
| formatting | `cargo fmt --all -- --check` | **clean** |
| check, default features | `cargo check --workspace --all-targets --locked` | **clean** |
| check, all features | `cargo check --workspace --all-targets --all-features --locked` | **clean** |
| tests | `cargo test --workspace --locked --no-fail-fast` | **1486 passed / 7 failed / 6 ignored** |
| clippy, by attribution | `cargo clippy -p neko-tui --all-targets` | **0 findings on added lines** |
| static verifier | `python3 scripts/verify-static.py` | **223 passed / 0 failed / 1 warned** |
| guard non-vacuity | three mutation probes | **all detected** (§3) |

**Baselines and what moved, exactly.**

| | iteration 53 (its §12, the final figure) | iteration 54 | delta |
|---|---|---|---|
| `cargo test` | 1480 / 6 / 6 | **1486 / 7 / 6** | **+3 tests, 1 environmental** |
| `verify-static.py` | 218 / 0 / 1 | **223 / 0 / 1** | **+5 checks** |

The **+3** is `raw_tier_tests`'s three `#[test]` functions — counted as attributes against
`git diff -U0` (3 added, 0 removed), which is the figure that cannot drift. The absolute figure moved
by six rather than three, which means iteration 53's recorded 1480 was already three short of its own
tree — the same staleness its §4 documented about iteration 52's figure, and the reason this report
counts attributes rather than trusting a previous report's total.

**The 7 failures are 6 known environmental ones plus one the fixture cannot isolate** — and none is
this iteration's code:

- the 6 are `ps failed: Operation not permitted (os error 1)` in `identity` (2), `owner_lock` (2) and
  `warp::engine` (2), identical to the baseline;
- the 7th is `layer_slice`'s `capture_without_container_runtime_saves_without_exits`, **§7.1**: it
  reads the host's Docker, and the host listed one exit at that moment. It passed alone, as a whole
  binary, in a workspace run excluding `neko-tui`, and alone on a clean tree.

**The clippy attribution, scoped on purpose.** The tree is red at `HEAD` (~388 pre-existing
warnings), so pass/fail says nothing and the check is attribution. Every `--> path:line` in
`cargo clippy -p neko-tui --all-targets` was mapped against `git diff -U0`'s added ranges, and the
added set is **empty** (40 warnings point at `neko-tui` lines; none at a line this iteration
added). The scope is `-p neko-tui` because that is the only Rust this iteration changed —
`neko-store`/`neko-runtime`/`neko-control`/`neko-api` are untouched, and the lockfile gained two
entries for crates already in the graph.

**Disk.** The volume sat at 98 % full with 12 GiB free at the start of the iteration, which is
enough to kill a long build with `No space left on device` partway through. It was watched before
every long run, and `cargo clean --profile dev` was run once mid-iteration (reclaiming 7.7 GiB and
keeping `target/release`), after which the final suite was run on 22 GiB free.

---

## 5. Exact commands to build, run and verify

```sh
export PATH="/opt/homebrew/bin:$PATH"

# The gate, in the project's order, after the last edit.
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo check --workspace --all-targets --all-features --locked
cargo test --workspace --locked --no-fail-fast
cargo clippy --workspace --all-targets --locked     # judge by attribution, not by exit code
python3 scripts/verify-static.py

# This iteration's own pieces.
cargo test -p neko-tui --lib raw_tier_tests          # the three regression tests
cargo test -p neko-tui --lib app::raw_tier_tests::a_resync_keeps_the_tier_the_backend_reports
cargo test -p neko-tui --lib app::raw_tier_tests::a_finished_restore_reads_the_raw_tier_back

# The guard's five assertions, and the proof they fire.
python3 scripts/verify-static.py | grep resync
```

The non-vacuity probes, as actually run (each restored immediately after):

```sh
# 1 — delete the read-back from the resync arm; assertions 2 and 4 fail.
# 2 — move the read-back above `*state = UiState::from_bootstrap(b)`; assertion 4 fails alone.
# 3 — delete the read-back from the restore's arm; assertion 5 fails.
```

---

## 6. Known limitations

* **The two live-mode scenarios a test cannot reach from here.** The regression test proves the
  resync arm reads the tier back; it cannot prove that *the daemon* is the thing a fresh client
  talks to on this user's machine, nor that the user's container survives the reopen. Both were
  verified **by hand on the live machine** (§2) rather than claimed.
* **`ResyncRequired` is not exercised over a real socket.** The test drives the real
  `apply_backend_event` with a real `Event::ResyncRequired` envelope through a real
  `Client::Embedded`; it does not open a socket, send no `Last-Event-ID` and watch the server
  answer a gap. The server side of that is `neko-api`'s, was read line by line, and H-5's check
  confirmed the shape on the live daemon — but the end-to-end wire path is not under test.
* **The `exit_down` gap is open.** §1.3. Observed live during this iteration — see §7.

---

## 7. Late section — the machine moved under the iteration, twice

Both of these were found while the final suite was being run, and both are recorded here rather
than absorbed silently.

### 7.1 `capture_without_container_runtime_saves_without_exits` is not hermetic

`cargo test --workspace` failed a test in `neko-control`'s `layer_slice` that this iteration did
not touch:

```
assertion `left == right` failed: crates/neko-control/tests/layer_slice.rs:298
  left: 1
 right: 0
```

`summary.zapret_count` is `1` instead of `0`. The test's name states its premise — *without
container runtime* — but nothing in the fixture establishes it: `ZapretService::exit_status()`
calls `Carrier::detect(&config.image)`, which looks at the **host's** container runtime, and if a
daemon answers, `list()` runs `docker ps -a --filter label=nekotui.zapret.exit=1` **on the host**.
The fixture's private root scopes the database and the coordinator; it cannot scope Docker.

So the test's outcome is a property of the machine, not of the code under test. It passed in four
configurations — alone, as a whole binary, in a workspace run excluding `neko-tui`, and alone on a
clean tree (`git stash`) — and failed exactly once, in the one full-suite run, when the host
listed one exit. This iteration changed no code in `neko-control`, `neko-store`, `neko-runtime` or
`neko-api`, and the attribution check covers every line it did change.

**Not fixed here.** It is a real test-isolation gap and it belongs to the snapshot layer's suite,
not to this defect. The cheap fix, for whoever takes it: assert the premise instead of assuming it
— skip (or scrub) when the host lists a `nekotui.zapret.exit=1` container, the same way the live
tests gate themselves.

### 7.2 The `exit_down` gap, seen live on the machine that reported the bug

While re-checking the live evidence at the end of the iteration, the host no longer listed the
exit container:

```
$ curl … /v1/zapret/engine   → {"status":"running", … ,"updated_at_ms":1792181521968}
$ curl … /v1/zapret/exit     → {"runtime":"docker","daemon":true, … ,"exits":[]}
```

The row still says `running` with the timestamp of the original start; the exit list is empty.
That is **exactly** the gap §1.3 leaves open: whatever removed the container did not go through
the path that rewrites the row, so the record and the machine disagree — and this time in the
direction where the interface says *on* over an exit that is not there.

**This iteration did not fix it, and could not have**: the report's direction was "the interface
says *off* over a tier that is on", this is "the interface says *on* over a tier that is off", and
they are different defects with different owners. It has a mitigation (the colour reads the exit
list) and it is now observed in the wild on the machine this defect came from, which is the
strongest argument yet for giving it an iteration.

One caution is recorded with it rather than buried: **a test suite that talks to the host's Docker
can remove the user's exits.** Whether 7.1's one-listed-exit moment and 7.2's empty list are the
same event cannot be proven after the fact, and the user may simply have closed the app. Either
way the mechanism exists, it is documented here, and the next iteration that touches the snapshot
or the raw tier should decide it deliberately.

---

## 7.5 Late section — a restore is one transaction (`ADR-0149`)

**Why this is a section of its own.** It arrived after §1…§8 were written, and the house rule for a
defect found late is a numbered section with its own tables — never an edit to the ones above. The
two reports in it are not the defect §1 fixes and are not fixed by §1.5 either:

1. a restore that raised **all three connections and the zapret exit** still finished **red**:
   *"snapshot restored in part: 3 connections and 1 zapret raised; skipped: none"*;
2. during the same restore the `zapret` control goes **white** and the virtual group leaves the walk,
   then comes back.

### 7.5.1 The first report: "in part" and "skipped: none" cannot both be true

`T11` decided the outcome with one condition:

```rust
if skipped.is_empty() && warnings.is_empty() { /* success */ } else { /* LayerPartial */ }
```

A **warning** is a fact about something the restore *did* raise — handbook §8.5, "something the user
should see even though the restore proceeds". A **skip** is something the snapshot asked for and the
machine could not give. Folding them together makes every caveat a failure, and the failure arm
formats `skipped` and nothing else — which is why the one field that would have explained the red
read `none`.

The reporting machine has a chain and a zapret exit in the snapshot. That is exactly `CD-13`/`M-6`:
the exit is raised and it goes directly, which is `LayerWarning::ZapretDirectWhileChain` — a true,
expected, non-actionable statement about a working restore, turned into `ErrorCode::LayerPartial`
(HTTP 409, a red log entry, a red flash). The user's own description of the machine — colima/Docker
present, strategies downloaded and matching, ports free, the container running before the restore —
says the same thing from the other end: there was nothing to be partial about.

An error the user cannot act on costs more than no error reporting at all: it costs the signal, and
the next real failure lands in a log they have learned to discount.

### 7.5.2 The second report: the transaction's intermediates are not answers

A restore is one transaction and the raw tier is one of the surfaces it rewrites:

| Step | What it does | Reported to the interface? |
| --- | --- | --- |
| `T4` `zapret_prepare` | `ZT-3`/`ZT-4` stop every exit the target does not keep; with the chain turning `On`, `disable` stops **all** of them | **yes** — `disable` → `zapret_stop` → coordinator → `Idle` |
| `T8` the raise | `enable_at` → `record_placement_running` — the store row and nothing else | **no** (`ADR-0041`) |
| `T10` arming | `arm()` — the store row and nothing else | **no** |

So the only event the window receives *during* a restore is the transaction's own opening stop, over
a tier the transaction is in the middle of raising. §1.5 fixed the **end** of the restore; the
**middle** was still answered from an intermediate. It was not a deliberate design — the question had
not been asked.

### 7.5.3 What was done

| File | Change |
| --- | --- |
| `crates/neko-control/src/layer.rs` | `T11` now calls the pure `restore_outcome`; three outcomes instead of two. `skipped` decides `complete`, `warnings` add a clause. `LayerPartial` is attached only when something was skipped. |
| `crates/neko-domain/src/layer.rs` | `LayerWarning::text()` — one wording for a warning, next to the type that defines it. |
| `crates/neko-tui/src/layer_view.rs` | the duplicated `warning_text` deleted; the confirmation asks `Continue?` when nothing is skipped. |
| `crates/neko-tui/src/state.rs` | `UiState::restore_tier_hold`, and `zapret_enabled()` consults it only together with `layer_restore_running()`. |
| `crates/neko-tui/src/app.rs` | `upsert_operation` takes the hold from the tier's answer when a restore is first seen and drops it when the transaction ends. |
| `scripts/verify-static.py` | `check_layer_transaction_invariants` — five assertions (§7.5.5). |

The three outcome shapes:

| `skipped` | `warnings` | Result |
| --- | --- | --- |
| empty | empty | `snapshot restored: 3 of 3 connections, zapret 1 of 1` — success |
| empty | some | `snapshot restored with a warning: …; zapret X runs directly, not through the chain` — success, logged `warn` |
| some | any | `snapshot restored in part: …; skipped: node; warned: …` — `LayerPartial` |

While a restore runs with the tier held, the control reads `Armed` — **blue**, *on and waiting* — and
never `Active` (purple, *carrying traffic*), because nothing is steering while the exits are down
(`ADR-0048`'s one-meaning-for-one-colour rule). The hold is **not** taken for a tier that was already
off: claiming "on and waiting" over a snapshot that leaves it off would be the same falsehood in the
other direction.

### 7.5.4 Evidence — four tests, each proven non-vacuous

| Test | Mutation it fails without |
| --- | --- |
| `layer::tests::a_whole_restore_is_a_success_even_when_it_carries_a_warning` | putting `warnings` back into `T11`'s condition: the assertion fails with `complete: false` and the reported line verbatim, `skipped: none` included |
| `layer::tests::only_a_skip_makes_a_restore_partial` | — pins the boundary from the other side: the failure arm is reached by a skip and only by a skip |
| `app::layer_key_tests::a_running_restore_holds_the_tier_it_is_rewriting` | removing the hold's disjunct: fails on *"the control is white and the group is gone mid-restore"* |
| `app::layer_key_tests::the_hold_is_not_taken_for_a_tier_that_was_off` | — pins the boundary: no hold, no claim, `Off` |

### 7.5.5 The second guard

`check_layer_transaction_invariants`, five assertions:

1. `restore_outcome` gates `complete` on `skipped` and never mentions `warnings.is_empty()` — that
   mention *is* the defect.
2. `ErrorCode::LayerPartial` appears only after the `else` of `if outcome.complete` in `run_restore`.
3. A warning's wording has one home (`LayerWarning::text` in `neko-domain`; no `fn warning_text`
   anywhere in `neko-tui`).
4. `zapret_enabled` reads `restore_tier_hold` only together with `layer_restore_running()`.
5. `upsert_operation` takes the hold from `state.zapret_enabled()` for a `LayerRestore` and clears it
   when one leaves `Pending`/`Running`.

Mutation probe: mentioning `ErrorCode::LayerPartial` before `if outcome.complete {` fails assertion 2.
`_function_body` learned the `pub(crate)` prefixes for this — `run_restore` is `pub(crate) async fn`,
which the four prefixes it had could not find, and an empty body would have made the assertion pass
vacuously.

### 7.5.6 Named and not fixed

- **A resync landing mid-restore re-introduces the flicker**: a rebuild resets `restore_tier_hold`
  while `layer_restore_running()` comes back true from the bootstrap. The end-of-transaction
  read-back still settles it. Keeping the hold across a rebuild is a different question.
- **§8.2's list is unchanged and still ordered the same way.** This section removes item 3's
  *symptom* from the user's experience, not its cause: `layer_slice` still talks to the host's Docker
  (§7.1), and the run that produced this section's numbers hit it once — see §7.5.7.

### 7.5.7 Checks for this section — these figures supersede §4's

§4's table was written before this section existed and is left as it stood; the numbers below are
the ones the tree actually produced after 7.5's edits.

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | **clean** |
| `cargo check --workspace --all-targets --locked` | **clean** |
| `cargo check --workspace --all-targets --all-features --locked` | **clean** |
| `cargo test --workspace --locked --no-fail-fast` | **1491 passed / 6 failed / 6 ignored** |
| `cargo clippy -p neko-tui -p neko-control -p neko-domain --all-targets`, by attribution | **0 findings on added lines** |
| `python3 scripts/verify-static.py` | **228 passed / 0 failed / 1 warned** |
| guard non-vacuity | one mutation probe (§7.5.5) plus two on the tests (§7.5.4) — **all detected** |

**The 6 failures are the known environmental six**, and no seventh this time: `ps failed: Operation
not permitted (os error 1)` in `identity` (2), `owner_lock` (2) and `warp::engine` (2) — identical to
the baseline. `layer_slice`'s `capture_without_container_runtime_saves_without_exits` (§7.1), which
was the 7th in §4's run, **passed** in this one.

**Test count.** `git diff -U0` carries **7 added `#[test]` attributes and 0 removed** for the whole
iteration — 3 from §1.4 and 4 from this section. Counting attributes rather than trusting a previous
report's total is §4's own rule, and it is what makes "+7" a figure that cannot drift.

**The clippy attribution is scoped to the three crates this iteration touched** — `neko-tui`,
`neko-control` and `neko-domain` — and is attribution rather than pass/fail, because the tree is red
at `HEAD`. Every `--> path:line` was mapped against `git diff -U0`'s added ranges; the added set is
empty.

---

## 8. Overall readiness

### 8.1 By the items of this iteration — **8 of 8 done**

| # | Item | State |
| --- | --- | --- |
| 1 | find out which half loses the state | done — §2, with the live evidence |
| 2 | fix the loss at its cause | done — §1.2, one rule at all three rebuild sites |
| 3 | `z` must mean what the interface says | done — with the tier shown on, `z` stops it; with it shown off, `z` can no longer stop a live tier, because the interface no longer says off |
| 4 | a test that fails before and passes after | done — §1.4, proven non-vacuous |
| 5 | a static guard so the rule cannot be forgotten | done — §3, five assertions, three probes |
| 6 | ADR, CHANGELOG, report, working doc | done — `ADR-0148`, one `Unreleased — iteration 54` block, this file, §5.4 of the working doc |
| 7 | the maintainer's follow-up: `f` darkens a tier it says it raised | done — §1.5, the `OperationFinished` arm reads the tier back for a restore; a test and a guard assertion, both probed |
| 8 | the maintainer's second follow-up: a whole restore finished red, and the tier looked off while it ran | done — §7.5, `ADR-0149`: `skipped` decides the outcome and `warnings` describe; the transaction's intermediates are not answers. Four tests, five guard assertions, all probed |

### 8.2 What the next iteration should take, in the order it should be taken

1. **Make the container placement report itself** (§1.5). It is the raw tier's main path and it does
   not publish to the event stream, so every client is only as fresh as its last read — the two
   defects this iteration fixed are both that gap reached through a different door, and a CLI
   `zapret enable` against a running daemon is a third. The design question to settle first is who
   owns the truth: the coordinator's plane or the store row.
2. **The `exit_down` gap** (`§1.3`, now observed live in §7.2). The row and the machine can
   disagree in both directions; one of them is this iteration's bug and the other is still open.
3. **`layer_slice`'s hermeticity** (§7.1). Assert the "no container runtime" premise instead of
   assuming it, before a suite run on a machine with live exits costs somebody their tunnel again.
4. **The chain's `Reality`-in-chain item** is still open from iteration 49's report and is
   untouched by this one.
