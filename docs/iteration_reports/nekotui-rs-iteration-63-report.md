# Iteration 63 — a restart comes back, and the DNS chatter leaves the panel

**Status:** `SUCCESS` (both halves of the assignment delivered; the restore path is new code with no
live reboot measurement behind it — §5 says exactly what was and was not measured).
**Late correction:** **§9** — the restore must not run in an embedded (packaged) start, and it did;
the fix, the default-off pin and the launch docs/recipe are recorded there rather than in the tables
above.
**Base:** `5d00f73` (iteration 62's commit; the tree was clean except the untracked `logs-dns.png` the
maintainer attached).
**Branch:** none — the changes are in the working tree, uncommitted.
**Working document:** `docs/working/nekotui-rs-iteration-63-working.md`
**Records:** `ADR-0166` (a start restores what the daemon last saw, from its own snapshot, through the
`f` transaction), `ADR-0167` (the DNS flood is a log level, not a routing defect).
**Artifact:** none rebuilt. The DNS measurement ran against the bundled `sing-box` 1.14.3
(`target/nekotui-tools/bin/sing-box`), not against a packaged bundle.

---

## 1. The assignment, and where it ended

Two questions from the maintainer, with one constraint that shaped every decision: *the ordinary launch
already works — do not break it.*

| # | Task | State |
| --- | --- | --- |
| 1.1 | Establish what a restart actually restores today (tunnels, WARP, chain, zapret exits, the resolver container, the virtual groups) | **done** — §2: tunnels only, and only in daemon mode |
| 1.2 | An **auto** snapshot that never touches the manual `f` snapshot | **done** — `runtime_layer_auto`, schema 21, a separate table; a test that neither writer reaches the other |
| 1.3 | An ordered restore with timeouts, backoff, no panic and no event storm | **done** — the `T0`…`T11` transaction, carrier wait before it, one summary line per stage |
| 1.4 | `NEKOTUI_RESTORE` = `off` \| `containers` \| `full` | **done** — `neko_domain::RestoreOnStart`, resolved once, **stored** at `d`/`b` |
| 1.5 | The container runtime and the engines come up by themselves after a reboot | **done** — the start waits for the carrier (`ensure_carrier`) before the transaction opens |
| 1.6 | Virtual groups and chain mode after a restart | **done** — the WARP group is derived (nothing to lose); the zapret group follows the exits, so the restore re-raises and re-arms; the chain is restored by the transaction |
| 1.7 | All three platforms | **one code path**, and §5 states which platform was measured |
| 2.1 | Did the iteration-62 resolver destroy the cache? | **done, refuted by measurement** — §3: 2 exchanges for 10 resolutions with the cache, 19 without |
| 2.2 | The per-connection DNS lines go to `debug` | **done** — demoted at capture, hidden in the panel, kept in the file log |
| — | The footer flash says the service, the autostart **and** what will be restored | **done** — `d`, `A`; `b` records the same policy through the same install path |

---

## 2. Diagnosis — what a restart did before this iteration

| Half | Before | Where |
| --- | --- | --- |
| Primary / AUX / chain | re-applied from `runtime_state.desired`, daemon mode only | `app.rs:437-468` |
| zapret exits | **nothing** — no startup path raised an exit, and the persisted plan carries none | same |
| the AdGuard resolver | **nothing** — the guard's boot pass can only roll back, and the "later `nekotuid` tick" its comment promised **did not exist** | `dns.rs:453-587`, comment at `dns.rs:570` |
| the container runtime | started only by `exit_up_with`, i.e. by a user pressing a key | `zapret.rs:2765` |
| WARP / zapret group visibility | derived in the interface from the exits, so it followed them | `state.rs:957`, `neko-domain/src/zapret.rs` |
| the DNS chatter | `log.level = info`, `lookup succeed` at info per resolution, panel shows every level | `compiler.rs:310`, `router.go:1345`, `app.rs` |

So the honest answer to the maintainer's question was: **a tunnel came back, nothing else did**, and a
zapret or AdGuard user got an empty screen that looked like a broken exit rather than an absent restore.

---

## 3. The DNS half — measured, not argued (`ADR-0167`)

The suspicion was that the iteration-62 `resolve` rule made every connection ask the server. Read from
the pinned mirror: `actionResolve` passes `DisableCache: false`, `dns/client.go` keeps a `freelru` of
`max(cache_capacity, 1024)`, and `dns/router.go::Lookup` logs `lookup succeed` at **info on a cache hit
too**. Then measured, with a control:

| `dns` block | `lookup succeed` | `dns: exchanged example.com` |
| --- | --- | --- |
| `cache_capacity: 4096` (what the compiler emits) | 10 | **2** (one AAAA, one A) |
| `disable_cache: true` (control) | 10 | **19** |

Ten resolutions cost two upstream exchanges with the cache and ten without, and the `lookup succeed`
count is identical in both runs — the flood is one line per *resolution*, which is why the fix is a
level and not a routing change. **The iteration-62 architecture is kept.**

What changed:

* `runtime_log_level` recognises `lookup succeed for ` and `found process path` and returns `debug`,
  **after** the error and warn checks, so a failing lookup stays visible;
* the panel drops `LogLevel::Debug` (`visible_in_log_panel`); the file log keeps every line;
* `compile_dns` and the AUX document write `cache_capacity: 4096` and never `disable_cache`, pinned for
  all four connection shapes by `no_emitted_resolver_document_disables_its_cache`.

A note for whoever measures this next: in 1.14.3 the cache-hit branch produced **no** `dns: cached`
lines at all, so `cached` is not a usable counter — the countable pair is `lookup succeed` against
`exchanged`, which is what the control run is for.

---

## 4. The restore half (`ADR-0166`)

### 4.1 Two snapshots

`F`/`f` hold a *decision*; the daemon writes an *observation*. They live in different tables
(`runtime_layer`, schema 20; `runtime_layer_auto`, schema 21) and neither writer can reach the other's
row. A second row in the existing table was rejected because the singleton is enforced by
`CHECK (id = 1)` and widening it means rebuilding the table — and a rebuild restates the schema in
full, which is how a column is silently dropped from the one snapshot the user asked for by hand.

### 4.2 One restore mechanism

`restore_auto_layer()` loads the observation and runs the same `begin_restore`/`run_restore`
(`T0`…`T11`) as `f`, so the order — chain session, sidecar, apply, exits, proxy, arming — is the order
the manual restore already proved, with its rollback and its `LayerPartial`. `capture_layer` and the
observation share one builder (`build_layer`): two writers that disagree about what a state *is* would
produce a snapshot that cannot be restored.

The old `apply_runtime(desired)` survives only as the fallback for a machine with no observation yet
(an upgrade), and it logs that it is the fallback.

### 4.3 The start is patient and quiet

The restore is spawned, so the interface opens while it happens. The carrier is polled on
`[0, 5, 15, 30, 45] s` **before** the transaction opens; the resolver re-arm on
`[0, 15, 30, 45, 60, 90] s`. Each stage reports at most one line, and "could not" is a sentence the user
can act on. The carrier wake happens before the transaction, never inside it — the rule `ADR-0150`
exists for, and now a verifier assertion (`layer.rs` must not name a carrier wake).

**The resolver needed a second entry point.** Found while wiring it: `guard` can restart a container
that exists and is stopped, and re-point a machine whose container is already serving, but it never
**creates** one — and "absent" is exactly the state a reboot leaves. Polling `guard_once` alone would
have restored nothing on a machine whose runtime did not bring the container back, while the comment in
`dns.rs` promised a "later `nekotuid` tick" that did not exist. The start therefore does both, per
attempt and in that order: `dns_guard_once` (cheap, and enough for the two states a reboot really
leaves), then `dns_enable_quiet` — the `e` transaction with `Prompt::Never`, the only path that creates
the container.

### 4.4 Two stops, one meaning each

| Path | Effect on the observation |
| --- | --- |
| `stop_runtime()` — `Reset runtime`, `QuitRuntime` | **cleared**: "nothing is connected" is the truth |
| `stop_runtime_for_handoff()` — `b`, the daemon's shutdown | **kept**, capture suspended: the other owner re-applies it |

The API bit is `POST /v1/runtime/stop?handoff=true`, and an **absent** parameter is the user's stop —
a default of `true` would make every existing client preserve a runtime the user just stopped.

### 4.5 The policy is stored, not registered

`NEKOTUI_RESTORE` = `off` | `containers` | `full`, resolved once in `AppConfig::load_or_create`, and
written back by the **install** path (`persist_restore_on_start`), which is what makes the answer given
at `d` survive the reboot and the launches that do not carry the variable. It is a configuration field
rather than a service-registration environment because the three platforms express that environment in
three incompatible ways and a Windows Task Scheduler action carries none at all.

The footer now says it: `service installed · autostart enabled · connections will be restored after a
restart` (or `· containers will be restored…`), and nothing when the policy is `off`. `b` records the
same policy through the same install branch; `A` repeats the sentence when it enables autostart.

A mistyped variable keeps the stored policy and leaves **one** `warn` in the log. It is emitted by the
binary after `init_logging`, not at the point of refusal, because the configuration is read before a
subscriber exists — a `warn!` there would go nowhere, which is the one outcome a typo must not have.

### 4.6 An empty reading removes the observation

"Nothing is running" is said by the row's absence, not by an empty row — an empty row would make the
next start open a restore transaction to bring back nothing. So an empty capture **deletes** the row,
but only once the run has observed something: before that an empty runtime is ambiguous (a cold
`colima start`, or a restore that has not run yet), and deleting on the first reading would erase the
state the start is about to read — and a restore that failed would lose the user's intent for every
boot after it. A deliberate stop does not depend on the rule: `stop_runtime` deletes the row itself,
because the process may exit before any capture runs.

---

## 5. What was measured, and what was not

| Platform | Status |
| --- | --- |
| macOS | **measured**: the DNS probe (§3) and every check in §6 ran here |
| Windows | one code path, compiled, **not live-tested in this iteration**. The policy is stored through `persist_restore_on_start`, which is exactly why it is a configuration field and not a Task Scheduler environment |
| Linux | **never measured**, in this iteration or any earlier one |

**No reboot was performed.** The restore path was not exercised against a real OS restart, a real
`launchd`/`systemd`/Task Scheduler start, or a real `colima` cold boot. What is verified is: the
migration, the store round trip, the two-rows-never-meet property, the policy resolution and
persistence, the demotion and the panel filter, and the DNS cache measurement. The ordered restore is
covered by the tests the transaction already had — the new code chooses *when* to call it, not what it
does. The capture loop's *decisions* are unit-tested at the predicate level (`same_state`,
`is_empty_observation`); the loop itself — a `select!` over two watches plus a heartbeat — has no test,
because it needs a daemon-mode service and a live runtime. A live acceptance list is in §7.

---

## 6. Checks

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | clean (run after the last edit) |
| `cargo check --workspace --all-targets --locked` | clean |
| `cargo check --workspace --all-targets --all-features --locked` | clean |
| `cargo test --workspace --locked --no-fail-fast` | **1591 passed / 10 failed / 6 ignored** |
| `cargo clippy --workspace --all-targets --all-features` + attribution | **0 findings on an added line** (437 locations, all pre-existing; the one hit this iteration produced — `map_err` over `inspect_err` in `layer.rs` — was fixed) |
| `python scripts/verify-static.py` | **236 passed / 0 failed / 1 warn** |

The ten failures are the sandbox's refusals, not logic, and they are unrelated to this iteration's
diff:

| Group | Count | Message |
| --- | --- | --- |
| `identity`, `owner_lock`, `warp::engine` | 6 | `ps failed: Operation not permitted (os error 1)` |
| `zapret::lan_relay` | 4 | `Can't assign requested address (os error 49)` binding a LAN address |

Two verifier invariants moved, both **repointed rather than removed**: `CURRENT_SCHEMA_VERSION is 21`
(was 20) and the carrier-wake allow-list, which gained `auto_layer.rs` together with a **new**
assertion that `layer.rs` never names a carrier wake — the property the original check existed for.

### 6.1 Files

| File | Change |
| --- | --- |
| `crates/neko-domain/src/restore_on_start.rs` | **new**, 161 lines — the three-valued policy, its parsing, its two halves |
| `crates/neko-control/src/auto_layer.rs` | **new**, 600 lines — the debounced capture, the ordered start, the resolver re-arm |
| `crates/neko-store/migrations/0021_runtime_layer_auto.sql` | **new** — the second table |
| `crates/neko-store/src/{layer,migrations,actor}.rs` | shared read/write helpers, the migration, three actor messages |
| `crates/neko-control/src/{app,layer,lib}.rs` | `build_layer`, `begin_restore`, `restore_auto_layer`, the two stops, the startup wiring |
| `crates/neko-platform/src/{config,service}.rs` | the stored policy, `persist_restore_on_start`, the note |
| `crates/neko-runtime/src/singbox/compiler.rs` | `DNS_CACHE_CAPACITY`, the cache test |
| `crates/neko-tui/src/app.rs` | `restore_note`, `visible_in_log_panel`, the `b` handoff call |
| `crates/neko-api/src/{server,client}.rs` | the `handoff` bit and its client method |
| `bins/nekotui`, `bins/nekotuid` | the note after `init_logging`, the graceful stop as a handoff |
| `scripts/verify-static.py` | two invariants repointed, one added |
| `docs/adr/ADR-0166`, `ADR-0167`, `CHANGELOG.md`, the working document | records |

---

## 7. Live acceptance, for the maintainer

The code path is one; these are the steps that would turn "compiled and unit-tested" into "measured".
None of them was run here.

1. `NEKOTUI_RESTORE=full nekotui`, connect a Primary **and** an AUX, start a zapret exit, `d`. The flash
   must end with `· connections will be restored after a restart`.
2. Quit the interface, kill `nekotuid` (`kill -9`), start the service. The exit must come back, then the
   tunnel, then the chain session — in that order — and the log must have one line per stage.
3. Reboot with the service installed and **no** `NEKOTUI_RESTORE` in the environment: the restore must
   still happen, which is the stored-policy half.
4. `NEKOTUI_RESTORE=containers nekotui`, `d`, reboot: the exits and the resolver come back, the tunnel
   does **not**, and the panel must say so rather than looking empty.
5. `Reset runtime`, then kill the daemon and start it: **nothing** must be restored (the row was
   cleared).
6. `b` to background, then kill the daemon: the tunnel must be restored on the next start (the handoff
   kept the row).
7. Open the log panel and watch for a minute: no `dns: lookup succeed` lines; the file log must still
   contain them.
8. Windows: repeat 1–3. The `d` flash is the only place the policy is visible, and it must name the same
   half the restore performs.

---

## 8. What matters for the next iteration

1. **A stop is two things.** Any new "stop" call site must decide whether it is the user's stop
   (clears the observation) or a handoff (keeps it). The API bit defaults to the user's stop on purpose.
2. **An empty reading is not an observation** on the first capture of a run. A future capture path that
   forgets this will erase the row on every cold boot, silently.
3. **The transaction never wakes the carrier.** The startup restore waits before it opens one; a wake
   inside `run_restore` would stall a transaction on a virtual machine. The verifier now asserts it.
4. **A log level is decided once**, in `runtime_log_level`. The panel's filter is a display decision;
   adding a second classifier at capture would be two answers to one question.
5. **Measure the cache with a control.** `cached` is not a usable counter in 1.14.3; `lookup succeed`
   against `exchanged`, with and without `disable_cache`, is.
6. Next free ADR number: **0168**.

---

## 9. Late — the restore is the daemon's, and the launch docs now say so

Three questions after the report was written: is the restore off by default, is it documented where
launches are documented, and — the one that found a defect — **must it work in the packaged
(embedded) flow?** It must not, and it did.

### 9.1 The defect: an embedded start restored a daemon's observation

`spawn_startup_restore` was called from `AppService::new` under `recover_runtime`, and an embedded
packaged launch passes that as `true` (`bins/nekotui/src/main.rs`: `auto_backend(…, !cli.safe)`, with
`embedded(…)` falling back to the same value). So a machine that had once run the daemon restored the
**daemon's** observation into an embedded runtime — a state an embedded start is not the continuation
of, from a process whose runtime dies with it.

The capture loop had the right rule from the start (`mode != Daemon` → return). The restore did not.
The fix is one gate in one place:

* `spawn_startup_restore` returns unless the mode is `Daemon`, with the reason written down — the same
  rule as `spawn_auto_capture`, seen from the other side.
* The second, now redundant mode check inside `restore_persisted_desired` is **removed**, with a note:
  "the daemon owns the restore" is one fact, and two checks of it are two answers waiting to disagree.
* Nothing that worked is lost. The pre-iteration-63 replay was `mode == Daemon` only (`git show
  HEAD:crates/neko-control/src/app.rs`, the `if this.inner.cfg.mode == BackendMode::Daemon &&` guard),
  embedded startup clears the persisted plan on purpose, and the two **cleanup** passes in `new`
  (system-proxy journal, the resolver guard's boot pass) still run for an embedded start.

### 9.2 The default is `off`, and it is now pinned

It already was (`RestoreOnStart::default()`, `AppConfig::default`). What was missing is a test that
says so where a user's question lives: `the_default_configuration_restores_nothing` checks the field,
the pure resolver with **no** variable, the spelling a fresh installation writes
(`"restore_on_start": "off"`), and — the case every existing installation actually has — **a file
written before this field existed**, which loads as `off` through `#[serde(default)]` rather than as
"unset means connect". The environment is deliberately not used: `set_var` is `unsafe` in edition 2024
and this workspace forbids `unsafe`, which is why `resolve_restore` is pure and the upgrade case is
asserted through `serde`.

### 9.3 The docs and the recipe

`NEKOTUI_RESTORE` now appears where launches are documented, not in the README:

* `docs/release.md` → a new "Restore after a restart (`NEKOTUI_RESTORE`)" subsection under *Local
  release preflight*: the three values as a table, the default, the fact that the restore is the
  daemon's and an embedded run restores nothing, and that the install is what records it.
* `justfile` → the `run-package` comment explains why a launch is not where the restore happens, and
  the new `run-package-dar [policy]` (`dar` = daemon auto restore, `policy` defaulting to `full`).
  Both recipes now end with a blank line and a one-line summary, because `just --list` shows the
  **last** line of a comment block — the long explanation is for the reader of the file, the summary
  is for the list. `run-package-port` got the same one-line summary while I was there.
* `CONTRIBUTING.md` → the three-line version, next to `run-package doctor`.
* `scripts/run-package.sh` → the variable passes through untouched, and why that is all the script
  does about it.
* `ADR-0166` → decision 3 records the daemon-only scope; the consequences record the recipe.

**A second thing found while writing this, and it changed the wording:** `d` does **not** start the
daemon — `neko_platform::service::perform(Install)` installs, enables autostart and deliberately
starts nothing ("starting it while an embedded owner is live would violate the single-runtime-owner
invariant"). So the first restore after a `d` in a `run-package-dar` session is the daemon's **next**
start (the login item, or the reboot); `b` records the same policy and starts the daemon at once, which
is the way to see it in the same session. The docs say exactly that rather than promising an immediate
restore.

### 9.4 Files

| File | Change |
| --- | --- |
| `crates/neko-control/src/auto_layer.rs` | `spawn_startup_restore` gated to `BackendMode::Daemon`; the redundant guard removed from `restore_persisted_desired`; the reason in the doc comment |
| `crates/neko-platform/src/config.rs` | `the_default_configuration_restores_nothing` |
| `justfile` | `run-package`'s comment, the new `run-package-dar`, one-line summaries for both `run-package-*` |
| `docs/release.md` | the "Restore after a restart (`NEKOTUI_RESTORE`)" subsection |
| `CONTRIBUTING.md` | the three-line recipe note |
| `scripts/run-package.sh` | the pass-through comment |
| `scripts/verify-static.py` | one invariant: the recipe goes through the ordinary launcher and the launcher does not strip the variable |
| `docs/adr/ADR-0166`, `CHANGELOG.md`, the working document (`§9`) | records |

### 9.5 Checks

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | clean (after `cargo fmt --all`, which rewrapped one assertion) |
| `cargo check --workspace --all-targets --locked` | clean |
| `cargo check --workspace --all-targets --all-features --locked` | clean |
| `cargo test --workspace --locked --no-fail-fast` | **1592 passed / 10 failed / 6 ignored** — the same ten sandbox refusals as §6 (six `ps failed: Operation not permitted`, four `Can't assign requested address`), and the one new pass is `the_default_configuration_restores_nothing` |
| `python3 scripts/verify-static.py` | **237 passed / 0 failed / 1 warn** — one more than §6, which is the new invariant; the warn is the same hygiene notice |
| clippy, by attribution | **449** findings tree-wide (the red baseline), **0** on a line this iteration added |
| the new invariant, probed for vacuity | 6 mutations of its inputs (recipe renamed, recipe drops the variable, script stops `exec`ing, script strips the variable, the doc heading renamed, the const renamed) — **6/6 caught**, live tree passes |

