# nekotui-rs — iteration 15 report

**Status: COMPLETE (pending commit)**  
**Date:** 2026-09-29  
**Project id:** `nekotui-rs`  
**Base commit:** `b932b5a` — `feat(zapret, tui): route the probe through the exit, and publish exits from the shared AUX pool`  
**Scope:** the stage iteration 14's §8 named as "next" — removing the direct host-engine track the
container superseded: the `just` recipe families and the scripts only they used, the macOS `zapretd`
path, and the winws scaffolding on the way to a binary — while keeping the container subsystem and
the Linux `nfqws` work intact. Plus one report from the same session: the `G` groups modal did not
list the virtual Zapret group while the tier was enabled.

## 1. Inputs and roles

- `docs/iteration_reports/nekotui-rs-iteration-14-report.md` §8 — the task list this iteration executes
  verbatim: "`just`'s `zapret-dev*`/`zapret-pkg*` recipes and the scripts only they use, the macOS
  `zapretd` path, the `winws` scaffolding, and the deprecated host-engine paths — deleted where
  provably unused, marked deprecated and staged off where not, keeping the container subsystem and
  the Linux `nfqws` work intact."
- `docs/adr/ADR-0044` — the constitution: the container is the main path, the per-platform engines are
  the deprecated fallback, `enable` falls back only when the container tier cannot serve.
- `docs/adr/ADR-0038` (the recipe environment axis), `ADR-0031` (engine delivery: never redistributed,
  fetched at install time), `ADR-0041` (the engine is a Linux container exit).
- `docs/architecture/zapret-container-router-work-plan.md` — the working note of the previous stage;
  §10 was added to it as this stage's record.
- The user's three scope decisions, taken **before** anything was cut (§5).

## 2. What was done

### 2.1 The recipe axis collapses to one environment

All 13 `zapret-dev-*` and all 10 `zapret-pkg-*` recipes are gone from the `justfile`, together with
`zapret_env`, `proxy_env` and `zapret_cli_env` — they prepared a host engine and a sandboxed home the
container replaced. What is left is one surface: `zapret-ctr-*` (the ecosystem plus the product's
`exit up|down|status` wrappers), the repository-level `test-zapret`, `test-zapret-golden`,
`zapret-check`, `zapret-ref-check`, and `run-package`. `just setup`'s hint now names
`just zapret-ctr-setup` instead of a recipe that no longer exists.

The two things the container tier still needs were kept by **not** routing them through a removed
recipe: `cargo run -p xtask -- zapret-engine --target <linux-triple>` is exactly what
`scripts/zapret-ctr.sh build` calls (with `NEKOTUI_TOOLS_DIR` pointing at `target/nekotui-ctr`), and
the Flowseal corpus conversion is `zapret-ctr-import`. `just zapret-ref-check` and `zapret-check`
stay repository-level, as ADR-0038 already specified.

### 2.2 The scripts only the removed recipes used

- `scripts/stage-zapret-engine.sh` — **deleted**. It staged a host engine into `dist/<platform>/bin/`
  and existed only for `zapret-pkg-*`; its per-platform member table (zapretd / nfqws / winws +
  WinDivert) was the last shell code that decided "which engine does this platform take".
- `scripts/run-package.sh` / `run-package.ps1` — the "the raw tier is not staged, run
  `just zapret-pkg-setup`" signposts are replaced with the container's story: a bundle is complete as
  staged and the raw tier reaches it through an exit. The check itself (dead code pointing at a
  deleted recipe) is gone.
- `scripts/archive-release.py` — keeps its refuse-to-archive guard over the forbidden engine members
  (ADR-0031 still forbids shipping those bytes) but no longer names `just zapret-pkg-*` in its
  docstring or its remedy text; `just package` is the remedy.
- `scripts/zapret-ctr.sh`, `tools/xtask/src/main.rs`, `scripts/install-zapret.sh`/`.ps1` — prose that
  cited `just zapret-dev-*` repointed at the container tier; the installers gained a
  `DEPRECATED (ADR-0044)` header (see §2.4).

### 2.3 The macOS `zapretd` path is deleted

Three modules are gone: `neko-runtime/src/zapret/engines/zapretd.rs` (the supervisor over the
control socket), `neko-runtime/src/zapret/ctl.rs` (the control client itself), and
`neko-platform/src/zapret_daemon.rs` (system paths, plist rendering, install/uninstall steps,
`foreign_install_detected`). Around them, everything that named them:

| Seam | What happened |
|---|---|
| `host.rs` macOS arm | compiled out with `#[cfg(any())]` (then the block deleted); the platform now falls through to `pending`, whose refusal says "the macOS `zapretd` engine is retired (ADR-0044); the raw tier runs in a container exit" — a user-facing line, not a bootstrap-step name |
| `coordinator.rs` | `daemon_datapath_running`, `stop_orphan_daemon`, `remove_daemon_jobs`, `install_zapret_jobs`, `run_privileged` — macOS arms compiled out, the everywhere-arms are now the only arms; `install_zapret_jobs` answers `Ok(())` on every platform, so "Install service" is inert rather than broken |
| `recovery.rs` | `stop_raw_tier`'s macOS arm (stop the daemon over its socket) compiled out; the pid path is the only one left |
| `capabilities.rs` | `foreign_install()` is a constant `false` with the reason written above it — a foreign `zapret-for-mac` install is no longer a fact about a placement this product can drive |
| `elevation.rs` | `zapret_daemon_commands`, `wrap_daemon_step`, `zapretd_foreground_args/command`, `zapretd_guard_args/command` and the whole `macos_tests` module block-commented out (the file contained no `*/`, so the blocks are safe); `zapret_engine_run_command` / `zapret_capture_command` — the Linux host engine's path — are untouched |
| `nekotui zapret status` | the placement report (embedded socket poll, daemon status, installed-program comparison) collapsed to one line: `placement container exit (…the host engine is a deprecated fallback)`; `placement_label`/`same_program` and their two tests went with it |
| `ZapretService::macos_socket_path` | returns the retirement sentence instead of resolving a path nothing talks to |
| `host.rs`/`supervisor.rs` tests | the macOS arm assertions and the two cross-platform "the engine builds here" tests are Linux-only now — on macOS `HostEngine` is uninhabited, so building one would panic rather than exercise anything |

`ZapretPlacement` (`Embed`/`Service`) is **kept** and marked inert: the type is threaded through
`RuntimeManager::spawn` → `HostEngine::new` signatures and now decides nothing on any platform.
Removing it would touch the spawn path for no behaviour change; it is named in §2.4's deprecated set.

### 2.4 The winws scaffolding, and what is marked rather than deleted

Removed: the Windows branch of the deleted staging script, the `run-package` signpost naming
`winws.exe`, and every `just zapret-dev-*` reference in xtask prose, installer comments and script
headers. The Windows **runtime** scaffolding was already a refusal (`host.rs::pending` refuses on
every non-Linux platform) — that refusal is what a Windows host gets today, unchanged.

Marked `DEPRECATED (ADR-0044)` in comments and docs rather than deleted, because each is either
pure code with tests or a published release surface:

- `upstream/zapret-for-mac.toml` — header states no recipe fetches it any more and nothing a strategy
  runs changes when it is bumped.
- `upstream/zapret.toml` — header separates the **live** target (Linux `nfqws`, fetched by
  `zapret-ctr.sh build` for the carrier's architecture) from the deprecated Windows members.
- `scripts/install-zapret.sh` / `.ps1` — headers say the same; they stay published as the ADR-0031
  release asset and `cargo test -p xtask the_install_scripts_pin_exactly_what_the_manifests_pin`
  still asserts their digests against the manifests (that test passes).
- `docs/upstream-pinning.md` — a DEPRECATED callout above the inventory, both update procedures
  renumbered (the zapret-for-mac section is explicitly "changes nothing a strategy runs"), the
  verification sequence re-fetches through `zapret-ctr.sh build`.
- `docs/zapret-dev-runbook.md` — a DEPRECATED banner naming the living documents instead.
- The compiler's `ZapretdToml` / `WinwsArgv` targets and `zapret_toml_golden` — untouched, per §5
  decision 2; `just test-zapret-golden` carries a deprecation comment.
- The **Linux host `nfqws` engine** — untouched: ADR-0044's fallback, reachable exactly when no
  container runtime can serve, and still reported as `HostEngine { engine, reason }`.

### 2.5 The `G` groups modal shows the virtual Zapret group

The user's report: with `z` on, pressing `G` did not list the group they had just armed. The modal
rendered `state.groups` — the **stored** rows — while the virtual entry lives only in the navigation
order (`GroupRef`), so the one group a user in this state is looking for was the one group missing.

- The row list is now `group_manager_rows(state, index)` in `modal/mod.rs`, used by the render and
  mirrored by the input handler, because the offset it introduces is a contract both halves must
  agree on: `index` is a **position** in that order — the same position `[`/`]` walks — position 0
  being the virtual entry while the tier is enabled and the first stored group otherwise.
- The virtual row is typed `Zapret` where a stored row prints `Manual`/`Subscription`, carries
  `<n> strategies` instead of `srv`/`rev`, and marks `*` from `zapret_view` while a stored row marks
  it from `status.current_group_id` — "where the cursor is" and "what the table shows" stay two
  independent markers.
- The handler's `Enter` now goes through `switch_group_position` (it enters the view — no API call,
  a view is not a selection — or selects the stored group the position maps to), and every action
  that acts on a stored row subtracts the offset first. Without that, `state.groups.get(*index)` on
  the virtual position would have opened the **shifted** group's editor/deleter: a wrong-target bug
  rather than a missing feature. On position 0 `N`/`e`/`D`/reorder answer "the Zapret entry is
  virtual" instead of acting on the wrong row.
- Three tests: the row order with the tier on (present first, renumbered, cursor moves off without
  the row leaving), the fallback with it off, and the two independent markers.

### 2.6 Current-state documents

`docs/release.md` (the recipe surface, the "empty catalog" walkthrough), `project.json`'s
current-state command fields, `docs/architecture/zapret-ctr-checklist.md` §5.6 (it said "nothing was
deleted" — now it records what was), `docs/architecture/zapret-container-router-work-plan.md` §10
(this stage's record), and `## Unreleased — iteration 15` in `CHANGELOG.md`. ADRs and the older
records keep the names they were written with (accepted documents are fixed; historical bullets are
history).

## 3. Changed and deleted files

| Path | Change |
|---|---|
| `justfile` | −255/+12: both recipe families, the three env variables, the setup hint repointed at `zapret-ctr-setup` |
| `scripts/stage-zapret-engine.sh` | **deleted** (existed only for `zapret-pkg-*`) |
| `scripts/run-package.sh`, `scripts/run-package.ps1` | engine signposts replaced with the container story |
| `scripts/archive-release.py` | docstring/remedy text no longer name deleted recipes; the guard is unchanged |
| `scripts/zapret-ctr.sh`, `tools/xtask/src/main.rs` | prose citing `just zapret-dev-*` repointed |
| `scripts/install-zapret.sh`, `scripts/install-zapret.ps1` | `DEPRECATED (ADR-0044)` headers; pin-duplication comment repointed |
| `crates/neko-runtime/src/zapret/engines/zapretd.rs` | **deleted** |
| `crates/neko-runtime/src/zapret/ctl.rs` | **deleted** |
| `crates/neko-platform/src/zapret_daemon.rs` | **deleted** |
| `crates/neko-runtime/src/zapret/host.rs` | macOS arm compiled out → `pending` on macOS; refusals and tests reworded |
| `crates/neko-runtime/src/zapret/mod.rs`, `…/engines/mod.rs` | `ctl` / `zapretd` module declarations commented out with the reason |
| `crates/neko-runtime/src/coordinator.rs`, `recovery.rs` | macOS daemon arms compiled out; everywhere-arms are the only arms |
| `crates/neko-runtime/src/zapret/capabilities.rs` | `foreign_install()` → constant `false` |
| `crates/neko-runtime/src/zapret/supervisor.rs` | the real-engine idle-slot test is Linux-only |
| `crates/neko-platform/src/lib.rs`, `elevation.rs` | daemon module un-exported; daemon elevation builders + tests block-commented out |
| `crates/neko-control/src/zapret.rs` | `macos_socket_path` → retirement sentence; fallback docs/tests no longer cite deleted recipes |
| `bins/nekotui/src/zapret.rs` | placement report → one line; `placement_label`/`same_program` and their tests commented out |
| `upstream/zapret.toml`, `upstream/zapret-for-mac.toml` | DEPRECATED headers separating live from retired targets |
| `docs/release.md`, `docs/upstream-pinning.md`, `docs/zapret-dev-runbook.md` | recipe references replaced / DEPRECATED banners |
| `docs/architecture/zapret-ctr-checklist.md`, `…/zapret-container-router-work-plan.md` | §5.6 updated; §10 added |
| `crates/neko-tui/src/modal/mod.rs` | `group_manager_rows` (the row order, shared with the handler) + three tests |
| `crates/neko-tui/src/app.rs` | `GroupManager`: position-based `index` (offset-aware), `Enter` → `switch_group_position`, guards on `N`/`e`/`D`/reorder |
| `CHANGELOG.md`, `project.json`, this report | iteration-15 record |

## 4. Checks

| Command | Status | Result |
|---|---|---|
| `cargo fmt --all -- --check` | passed | clean (run again after the last comment edits) |
| `cargo check --workspace --all-targets --locked` | passed | finished, **zero warnings** |
| `cargo test --workspace --locked` | passed | **571 passed; 0 failed; 1 ignored** (568 after the deletions, +3 for the modal) |
| `python3 scripts/verify-static.py` | 79 passed, 1 failed | the failure is the pre-existing `check_archive_hygiene`, which bans `.git`/`target`/`dist` inside **any** checkout — it cannot pass where it runs; unrelated to this work |
| `sh -n` over `scripts/*.sh` and `packaging/zapret-ctr/*.sh` | passed | every kept script parses, `zapret-ctr.sh` included |
| `python3 -m py_compile` over the kept `.py` | passed | — |
| `just --list` | passed | one surface: `zapret-ctr-*` + the repository-level recipes |

Deletions were made **after** the gates, not before: each file was first renamed out of the build
(`*.deprecated`), the module declarations commented, the workspace taken to green, and only then the
files removed and the gates run again. 76 `#[test]`/`#[tokio::test]` attributes left the tree with the
code they exercised (the daemon supervisor's socket suite, the plist/step suite, the elevation daemon
builders, the placement report) — no remaining test asserts a deleted behaviour, and none of the
kept tests was weakened: the two that cited `just zapret-dev-setup`/`zapret-dev-stop` now cite the
container's commands or nothing at all.

## 5. Decisions

Three scope decisions were taken with the user before the first cut; they are the reason this stage
deleted what it deleted and left what it left:

1. **Depth** — only `zapretd` (macOS) and the winws scaffolding go. The Linux `nfqws` host engine
   stays as ADR-0044's deprecated fallback: `enable` still reaches it when no container runtime can
   serve, so a machine with no Docker does not lose the raw tier.
2. **The compiler is untouched.** `CompileTarget::ZapretdToml` / `WinwsArgv` and
   `zapret_toml_golden` are pure, tested functions with no path a strategy takes leading to them.
   Marked deprecated in `just test-zapret-golden`'s comment and §10 of the work plan.
3. **Pins and installers are marked, not deleted.** They are the published ADR-0031 release surface
   and an xtask test asserts their digests; `DEPRECATED (ADR-0044)` headers in the manifests, the
   installer scripts and the pins runbook say what they no longer mean.

The **method** was the user's: disable → verify → delete. A whole file was renamed out of the build
first (`mv … .deprecated`), a block was commented rather than rewritten where a rewrite would have
been a full-file edit, and the file was deleted only once `fmt`/`check`/`test` were green with it
gone from the build.

## 6. Manual verification (not run — needs a machine with a container runtime)

1. `just zapret-ctr-setup`, then `just zapret-ctr-exit-up general-alt9` and
   `just zapret-ctr-exit-status` — the ecosystem path the repointed recipes and docs now name.
2. `NEKOTUI_HOME=target/ctr-home nekotui zapret status` — the placement line must read
   `placement container exit …`, with no daemon/socks report and no `zapret-dev-*` hint anywhere.
3. `nekotui zapret enable <strategy>` with Docker stopped — the fallback error must say both halves
   (`the container exit could not run it either…` + the retirement sentence), and with Docker
   running it must place the strategy in the exit as before.
4. `just run-package` — no "raw tier is not staged" warning any more.
5. Press `G` with `z` armed — the list must open with `1. Zapret · Zapret · N strategies · virtual`
   above the stored groups, `*` on it while the `Zapret` view is showing, `Enter` entering the view,
   and `e`/`D`/reorder refusing it with the virtual-entry message rather than acting on `g0`.

## 7. Known limitations

- **A macOS host now has no host engine at all**: `HostEngine::new` refuses with the retirement
  sentence, so the ADR-0044 fallback is a **Linux**-only property after this stage. That is a
  consequence of decision 1, not an oversight: on a Mac the exit runs `nfqws` in the container, and
  the only host engine that ever worked there was the deleted `zapretd`.
- `ZapretPlacement` is inert but still threaded through the spawn signatures and printed nowhere;
  removing it is a mechanical follow-up.
- `capabilities::probe_all` still reports three engines (`nekotui zapret status` lists winws/zapretd
  as unavailable) — deliberately kept as machine diagnostics; it could be narrowed to `nfqws` later.
- `scripts/verify-static.py`'s `check_archive_hygiene` fails wherever the repository has a `.git`
  (pre-existing, measured: it bans `.git`, `target` and `dist` in any checkout). Not touched here.
- The reference probe's ranged POST (ADR-0046's open item) is unchanged, as in iteration 14.

## 8. Next

The natural follow-ups, in the order they suggest themselves:

1. **Execute §6's manual checks** on a machine with Colima/Docker — every repointed command is
   written from the code but none has been run as a set since the recipes changed.
2. **Decide `ZapretPlacement`'s removal** (mechanical: `RuntimeManager::spawn`, both bins, one
   `AppService` call) and whether `probe_all` narrows to `nfqws`.
3. The still-open items of ADR-0045 and checklist §5.5 — the exit registered as a stored server (the
   `C` column and `m` window reading a database row rather than container labels), `exit_up` reaching
   the coordinator for the TUN exclusion, and `stop_runtime` versus the containers.
4. When the container track is exercised end to end, the deprecated set of §2.4 (winws/`ZapretdToml`
   pins, the installers) can be judged the same way this stage judged the daemon path: measured, then
   deleted.
