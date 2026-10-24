# Iteration 63 — working document

**Assignment (maintainer, 2026-10-24):** restore-after-restart for the daemon (tunnels incl. WARP,
the zapret container subsystem, the AdGuard resolver container), an *auto* snapshot that never
overwrites the `f` snapshot, an ordered restore with timeouts/backoff, a three-valued environment
variable that says whether to restore at all, and a DNS half: prove the iteration-62 resolver did not
throw the cache away, and stop showing the per-connection `dns: lookup succeed` chatter in the normal
interface.

**Stated constraint (maintainer, same message):** the ordinary launch path works today — tunnels and
zapret, on macOS and Windows (Linux never measured). Autostart was never tested. *Do not break the
working core.*

**Base:** `5d00f73` (`socks: resolve the name on the right side of the tunnel, and start the native
Windows carrier`), tree clean except the untracked `logs-dns.png` the maintainer attached.

---

## 1. The assignment, split into numbered items with a completion criterion

| # | Item | Criterion of done |
| --- | --- | --- |
| 1.1 | Establish what actually happens today after a daemon restart / OS reboot: tunnels, WARP, chain, zapret exits, the DNS container, the virtual groups | Each written down with the file:line that decides it, and each marked *works* / *absent* / *broken* |
| 1.2 | An **auto snapshot** taken while the daemon runs, stored apart from the `f` snapshot | A second row (or table) that `f`/`F` never read or write; a test that `F` does not touch it and that the auto capture does not touch `F`'s row |
| 1.3 | Restore on start, **ordered**, with timeouts and backoff, no panic when a piece is unavailable, no event storm | One ordered path (containers → Primary → chain → AUX → exits → proxy), a bounded wait for the container runtime, at most one summary event per start |
| 1.4 | `NEKOTUI_RESTORE` = `off` \| `containers` \| `full` | Parsed in one pure function with tests; `off` restores nothing; `containers` starts containers only; `full` restores everything |
| 1.5 | The container runtime (docker, colima on macOS) and the engines come up after a reboot | The start path itself brings the carrier up (no `just`, no manual `colima start`), bounded, and says so once if it cannot |
| 1.6 | Virtual groups (WARP, zapret) and chain mode after a restart | WARP group: derived, nothing to lose — recorded; zapret group: follows `armed`/exits, so the restore must re-arm; chain: restored by the layer transaction |
| 1.7 | All three platforms | One code path; state explicitly which platform was measured and which was not |
| 2.1 | Is the iteration-62 resolver cache-destroying, or did it raise the query count? | Measured against the bundled sing-box 1.14.3: N connections to one name, count `exchanged` vs `cached` |
| 2.2 | Per-connection DNS lines go to `debug` so the normal interface does not show them | Classified once, at capture; the panel shows `info` and above; a test on both halves |

## 2. What the code says today (item 1.1)

| Half | Today | Where |
| --- | --- | --- |
| Primary / AUX / chain after a daemon restart | **works, tunnels only** — the daemon re-applies the persisted `desired` plan when `mode == Daemon` and the plan has a Primary | `crates/neko-control/src/app.rs:437-468` |
| The same after an **OS reboot** | the same path runs when the service starts, *if* the service is installed with autostart | `crates/neko-platform/src/service.rs`, `bins/nekotuid/src/lib.rs:72` |
| Embedded TUI after a crash | deliberately **not** restored: the embedded start clears the stale `desired` | `app.rs:399-414` |
| zapret exits (containers) after a restart | **absent** — no code path raises an exit at startup. The old `desired` plan carries no exits at all | `app.rs:437-468`, `neko-domain/src/layer.rs` |
| Container runtime after a reboot | **works on the exit-start path only**: `exit_up_with` calls `Carrier::ensure_daemon`, which starts colima / the native `dockerd` | `neko-control/src/zapret.rs:2765` |
| AdGuard resolver container after a reboot | **absent**: the boot pass of the guard can only *roll back* (the container is not up yet), and the "later `nekotuid` tick" the comment promises **does not exist** | `neko-control/src/dns.rs:453-587` (`guard`), `app.rs:478`, comment at `dns.rs:570` |
| WARP sidecar | started per member by the restore (`T5½`); the startup path does not do it because it does not use the layer | `neko-control/src/layer.rs:967-1033` |
| WARP group visibility | TUI-local (`UiState::warp_hidden`, not persisted) → visible again after a restart; nothing to restore | `neko-tui/src/state.rs:957`, `app.rs:3696` |
| zapret group visibility | derived from `armed` + running exits (`ADR-0062`) → returns when the restore re-arms/raises | `neko-domain/src/zapret.rs` |
| `f` / `F` snapshot | one singleton row, manual only | `crates/neko-store/migrations/0020_runtime_layer.sql` |
| DNS chatter | `log.level = "info"` in the generated primary config; sing-box logs `lookup succeed` at info on **every** lookup; our classifier maps it to `info`; the panel shows every level | `singbox/compiler.rs:310`, `sing-box/dns/router.go:1345`, `neko-control/src/app.rs:7377`, `neko-tui/src/app.rs:5851` |

## 3. Hypotheses and how each was checked

| # | Hypothesis | Check | Result |
| --- | --- | --- | --- |
| H1 | The daemon already restores tunnels, so item 1.1's tunnel half is done | read `AppService::new` | **confirmed** — and it is the *only* thing restored |
| H2 | zapret exits come back because the strategy row survives | read the startup path + `layer.rs` T8 | **refuted** — a row is a preference, not a running container |
| H3 | The DNS container comes back because the guard runs on a tick | grep for the tick | **refuted** — no tick exists; the comment is wrong |
| H4 | The iteration-62 `resolve` action bypasses sing-box's DNS cache | read `route/route.go::actionResolve` and `dns/client.go` | **refuted** — `DisableCache` is false and the client keeps a ≥1024-entry cache; the `lookup succeed` line is emitted on a cache hit too |
| H5 | The query count went up versus "the name is resolved by the far end" | measured (§6) | **true and inherent** — one DoH query per (name, TTL); the cache is what keeps it at one |

## 4. Plan and status

| Step | Status |
| --- | --- |
| Working document | **done** |
| `neko-domain::RestoreOnStart` + tests | **done** |
| `neko-store`: `runtime_layer_auto` (migration 0021) + read/write + tests | **done** |
| `neko-control`: auto capture (debounced, suspended during teardown) | **done** |
| `neko-control`: ordered startup restore (policy-driven, patient) | **done** |
| `neko-control`: DNS re-arm after the carrier is up (the missing tick) | **done** — and it had to gain `dns_enable_quiet`: the guard can restart an existing container but never creates an absent one |
| `bins/nekotuid`, `bins/nekotui`: read the variable, warn once on a bad value | **done** — resolved in `AppConfig::load_or_create`; a rejected value leaves a note the binary logs after `init_logging` |
| `neko-platform`: the policy is **stored** at `d` (`persist_restore_on_start`) | **done** |
| `neko-control`: the chatter is classified `debug` (`runtime_log_level`) | **done** — **not** a `RuntimeLogLine::level` field, see §5 |
| `neko-tui`: the panel hides `debug` (`visible_in_log_panel`); the service flash names the policy | **done** |
| Measurement: DNS cache (bundled sing-box 1.14.3) | **done** — §6, with a `disable_cache` control |
| ADRs, CHANGELOG, report | **done** (`ADR-0166`, `ADR-0167`) |

## 5. Decisions taken, and what must not break

* **One restore mechanism, not two.** The layer transaction (`run_restore`) is the ordered restore;
  the startup path uses it instead of a second `apply_runtime(desired)` copy. The old
  `desired` re-apply survives only as the **fallback for a machine with no auto snapshot yet** (an
  upgrade), and it logs that it is the fallback.
* **The auto snapshot is not the `f` snapshot.** A second table (`runtime_layer_auto`), never read by
  `capture_layer`/`restore_layer`/`preview_layer`. Migration 0021 is additive: no `ALTER`, no rebuild
  of `runtime_layer`, which holds the user's only deliberate snapshot.
* **A teardown stop does not rewrite the auto snapshot.** `stop_runtime` and
  `stop_runtime_for_handoff` are two methods for that reason: the user's stop (`Reset runtime`,
  `QuitRuntime`) **clears** the observation, because "nothing is connected" is then the truth, and the
  handoff (`b`, the daemon's shutdown) **suspends** the capture and keeps it. Without the split, the
  macOS/Linux shutdown path (SIGTERM → `stop_runtime`) would erase the state the next boot is supposed
  to restore while the Windows path (which skips the graceful stop, `ADR-0163`) kept it — the same
  product behaving differently per platform for a reason nobody chose.
* **The chatter is demoted at the one place a level is decided, and not in the type.**
  `RuntimeLogLine` gained no `level` field: `neko_control::runtime_log_level` is already the single
  place a runtime line is classified, and a second classifier at capture would be two answers to one
  question. The panel hides `debug`; the file log keeps everything.
* **An empty reading removes the row; it is never written.** "Nothing is running" is said by the
  row's absence, and an empty row would make the next start open a transaction to restore nothing.
  The removal waits until the run has observed something, because before that an empty runtime is
  ambiguous — a cold `colima start`, or a restore that has not run yet.
* **The restore waits; it does not give up.** The container runtime is polled with backoff (bounded,
  ~2 min) before exits are skipped, because a machine that just booted is *expected* to be slow.
* **`containers` never touches the runtime.** No apply, no `clear_runtime_desired`, no proxy — it
  starts the exit containers and re-arms the resolver, nothing else.
* **What must not break:** the manual `F`/`f` pair, the embedded start clearing stale intent, the
  ordinary connect path, the `ADR-0163` shutdown rule, the plan the compiler emits (byte-for-byte
  chain golden), and the resolver behaviour of iteration 62.

## 6. Measurement — the DNS cache

Run on macOS with the bundled `sing-box` 1.14.3 (`target/nekotui-tools/bin/sing-box`): a config of the
shape the compiler emits (`socks-in` + the `resolve` rule + a DNS server, `log.level = debug`), ten
sequential `curl --socks5-hostname` requests to **one** name (`example.com`), and a **control** run of
the same config with `"disable_cache": true`.

| `dns` block | `lookup succeed` | `dns: exchanged example.com` |
| --- | --- | --- |
| `cache_capacity: 4096` (what we emit) | 10 | **2** |
| `disable_cache: true` (control) | 10 | **19** |

Two exchanges (one AAAA, one A) for ten resolutions against ten without the cache, with the
`lookup succeed` count **identical** in both runs. The cache is intact; the volume is one
`lookup succeed` line per resolution, which `dns/router.go:1345` emits at `info` on a cache hit too.

A note for the next measurement: in this build the cache-hit branch (`dns/client.go:316`) did not
produce `dns: cached` lines at all, so `cached` is **not** a usable counter here — the countable pair
is `lookup succeed` (resolutions) against `exchanged` (upstream round trips), which is why the control
run exists.

## 7. Platform coverage, stated plainly

| Platform | Status |
| --- | --- |
| macOS | **measured** — the DNS probe (§6) and the full check suite ran here |
| Windows | one code path, compiled, **not live-tested in this iteration** — `b`/`d` record the policy through the same `persist_restore_on_start`, which is exactly why the policy is a configuration field and not a Task Scheduler environment (a task action has none) |
| Linux | **never measured**, in this or any earlier iteration |

## 8. Check log

| Command | Result |
| --- | --- |
| `cargo fmt --all -- --check` | clean |
| `cargo check --workspace --all-targets --locked` | clean |
| `cargo check --workspace --all-targets --all-features --locked` | clean |
| `cargo test --workspace --locked --no-fail-fast` | **1591 passed / 10 failed / 6 ignored** — all ten are the sandbox's refusals: six `ps failed: Operation not permitted` (`identity`, `owner_lock`, `warp::engine`) and four `Can't assign requested address` (`zapret::lan_relay` binding a LAN address) |
| `python scripts/verify-static.py` | **236 passed / 0 failed / 1 warn** (the warn is the `dist`/`target`/`.git` hygiene notice) |
| clippy attribution (see `MEMORY.md` §Gates) | no finding on an added line |

## 9. Late — the restore's scope, the default, and the launch docs

Three questions from the maintainer after the report was written, and one of them found a defect.

**9.1 The restore must not work in the packaged (embedded) flow.** It did. `spawn_startup_restore`
was called from `AppService::new` under `recover_runtime`, which an *embedded* packaged launch passes
as `true` (`bins/nekotui/src/main.rs`: `auto_backend(…, !cli.safe)`), so a machine that had once run
the daemon restored the **daemon's** observation into an embedded runtime — a state an embedded start
is not the continuation of. The capture loop had the right rule from the start (`mode != Daemon` →
return); the restore did not. Fixed in one place: the entry point now returns unless the mode is
`Daemon`, and the redundant second check inside `restore_persisted_desired` is gone with a note, since
"the daemon owns the restore" is one fact and two checks of it are two answers waiting to disagree.
Nothing that worked is lost: the pre-iteration-63 replay was `mode == Daemon` only, and the two
cleanup passes in `new` (system-proxy journal, the resolver guard's boot pass) still run for an
embedded start.

**9.2 `off` by default.** True already (`RestoreOnStart::default()`, `AppConfig::default`), and now
*pinned* rather than asserted in prose: `the_default_configuration_restores_nothing` checks the field,
the pure resolver with no variable, and the spelling a fresh installation writes
(`"restore_on_start": "off"`). The environment is deliberately not used — `set_var` is `unsafe` in
edition 2024 and this workspace forbids `unsafe`, which is why `resolve_restore` is pure.

**9.3 The launch docs and the recipe comments.** `docs/release.md` gains "Restore after a restart
(`NEKOTUI_RESTORE`)" under *Local release preflight* — the three values as a table, the default, the
fact that the restore is the daemon's, and that the install (`d`) is what records it. `CONTRIBUTING.md`
gets the three-line version. The `justfile`'s `run-package` comment now explains why a launch is not
where the restore happens, and `just run-package-dar [policy]` is the new recipe (`dar` = daemon auto
restore, `policy` defaulting to `full`), modelled on `run-package-port`: it moves this run only and
`d` is what writes it down. `scripts/run-package.sh` says the variable passes through untouched.
The verifier gains one invariant for the recipe — it must go through the ordinary packaged launcher,
and the launcher must not strip `NEKOTUI_RESTORE` (it does strip `NEKOTUI_HOME` and
`NEKOTUI_DAEMON_EXE`).

**And a correction to what the docs may promise:** `d` starts nothing. `service::perform(Install)`
installs, enables autostart and deliberately does not start the daemon ("starting it while an embedded
owner is live would violate the single-runtime-owner invariant"), so the first restore after `d` is
the daemon's **next** start. `b` records the same policy and starts the daemon at once. Both the
recipe comment and `docs/release.md` say that instead of promising an immediate restore.

**A presentation detail worth keeping:** `just --list` shows the **last** line of a recipe's comment
block, so each of these recipes now ends with a blank line and a one-line summary — the multi-line
explanation above it is for the reader of the file, the summary is for the list.

