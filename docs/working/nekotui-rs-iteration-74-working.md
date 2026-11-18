# Working document: iteration 74 — the daemon survives its terminal, MASQUE rides Xray, and the acquire form names its path

> Document status: complete for the implementation; verification and the report are recorded below
> Started: 2026-11-18 · Last updated: 2026-11-19 02:38
> This is the iteration's memory. After context compaction, re-read it in full and compare it with
> `git status`. It must describe the real state of the working tree, not intentions.

## 1. Task

The maintainer's message, in order:

1. Closing the terminal while the TUI was attached to the daemon backend can lose access to that
   backend or drop its connections; relaunching, `zapret` cannot be started — a red line advises
   `colima start` although Colima works — and the ports are reported as taken by other processes.
   Therefore shutting the TUI down must never touch the backend daemon's network work.
2. Move the WARP MASQUE tunnel from `usque` to Xray, following
   `warp-masque-xray-migration-2026-11-18.md`.
3. In the WARP acquire modal (`a` in the WARP group) add a row that selects the tunnel the
   Cloudflare registration request goes through: a left/right selector listing every live loopback
   SOCKS5 endpoint of the running plan (Primary and AUX, WARP and zapret alike, shown by address,
   e.g. `:2080`, `:2085`), default `—`. When the user presses Create, the config is obtained through
   the chosen path. Also draw Create as an inverted chip (text colour as the border, background
   colour as the text), the way `CHAIN ACTIVE` is drawn in the footer.
4. Follow-up, asked while the iteration was in progress: ship the build's configured MASQUE SNI as
   the value a **fresh installation** starts with, and seed it **once** into an installation that
   already has a `config-v1.json`/catalog — a seed written into the configuration, not a compiled
   constant and not a fifth priority level. An explicit value must never be replaced, deleting the
   seeded value later must not bring it back, and nothing else in the file may be lost. The file's
   comments must explain that the name is jurisdiction-specific and show where to change it.

| # | Task item | Acceptance criterion (verifiable) | State | Evidence |
|---|---|---|---|---|
| 1 | Closing the terminal must not break the daemon backend | A termination signal is handled at a safe point instead of killing the process mid-handoff; a TUI exit in daemon mode calls nothing on the service; a failed embedded handoff restores the service. Evidence: ADR-0204, unit tests, launchd/unified-log forensics in §4 | done | `app.rs::spawn_termination_flag`/`termination_exit`, `termination_tests`, `main.rs` rollback, §4 |
| 2 | MASQUE on Xray per the migration guide | `Mx` badge for new nodes, legacy `Mu` runs through Xray, `masqueSettings.warp`, configurable SNI with profile→env→config→default priority, chain supported (hop via `dialerProxy`), migration `0023`, usque optional. Evidence: `xray_masque` golden tests, DB round-trip tests, chain test | done | `warp/xray_masque.rs`, `warp/sni.rs`, `warp/spec.rs`, migration `0023`, `xray_masque`/`sni`/`migration_23` tests, ADR-0203 |
| 3 | Path selector in the acquire modal + inverted Create chip | The modal lists every live SOCKS endpoint, defaults to `—`, passes `socks5h://127.0.0.1:<port>` to the registration, and Create is painted as the footer's active chip. Evidence: list-building unit test, render test, manual steps | done | `state.rs::warp_via_ports`, `app.rs::cycle_warp_via`, `modal/mod.rs` chip render, `warp_via_tests`, `warp_add_render_tests` |
| 4 | First-run SNI seed | `just package-macos` stages `nekotui-defaults.toml` beside the binaries; a missing `config-v1.json` is created with the build's configured `warp_masque_sni`, and an existing file is seeded **once** (marker `applied_defaults_format`) with only unset values merged in, a backup, and unknown keys preserved; an explicit name wins and a deleted one stays deleted; a broken/unreadable seed only warns and falls back. Evidence: `first_run` parser tests, `load_or_create_with` creation/upgrade tests, `verify-static.py` | done | `packaging/defaults/nekotui-defaults.toml`, `neko-platform/src/first_run.rs`, `config.rs::with_packaged_defaults`, `xtask` staging, `install.sh`/`install.ps1`, `run-dev.sh` |

## 2. Initial repository state

- Branch `main` @ `4268726` (`fix(daemon): iteration 73 — the control files leave the swept temp
  tree`), version `0.1.73`, working tree clean at the start.
- One stash entry exists and was not touched.
- Iteration 73's report and working document were read; its claims were checked against the tree
  (control files in `data_dir`, legacy adoption, client classification) and hold.
- `repo_recon.py`: Rust edition 2024, 13 workspace members; ADRs up to `ADR-0202`; `docs/working/`
  and `docs/iteration_reports/` carry one file per iteration; `project.json` is stale since
  iteration 30 and is not a source.

### The machine this was diagnosed on

- `~/Library/Application Support/NekoTUI`: `catalog-v1.sqlite3`, `daemon.json` (pid 59205,
  `127.0.0.1:47310`), `daemon.token`, `config-v1.json`.
- A launchd agent `app.nekotui.nekotuid` points at `dist/darwin-arm64/nekotuid run`, `KeepAlive`
  on non-zero exit: `runs = 2`, `last terminating signal = Terminated: 15`.
- Logs: `~/Library/Logs/NekoTUI/`. Rotation keeps `nekotuid.log` … `.log.4`; the oldest retained
  line is **2026-11-18T14:03:44Z (17:03 local)**, so the maintainer's 00:00–07:00 local window is
  **no longer in the file logs**. The unified log (`/usr/bin/log show`) and the launchd counters
  still answer what happened, and they are quoted in §4.

## 3. Code map

| File / module | Responsibility | What to change | What to verify |
|---|---|---|---|
| `bins/nekotui/src/main.rs` | backend selection; the loop that performs a backend transition | a failed `embedded_after_daemon` after the daemon was stopped must restore the service, not leave the installation ownerless | unit test on the decision helper; manual switch |
| `crates/neko-tui/src/app.rs` | the blocking render/input loop | SIGHUP/SIGTERM become a *request* handled at a safe point; embedded runtime is stopped before exit | unit tests on the pure decision |
| `crates/neko-runtime/src/warp/xray_masque.rs` | new: render a MASQUE account into an Xray `masque` outbound | whole file | golden tests |
| `crates/neko-runtime/src/warp/spec.rs` | renderer dispatch | MASQUE branch calls `xray_masque::render` with SNI and hop | render tests |
| `crates/neko-runtime/src/warp/profile.rs` | engine per transport; attempts | `Masque → Xray`; hop forces `h2` | unit tests |
| `crates/neko-runtime/src/warp/resolver.rs` | `usque` lookup | missing `usque` is not fatal for MASQUE any more | resolver tests |
| `crates/neko-domain/src/server.rs` | `ProtocolKind`, `ServerSpec` | add `Mx`, keep `Mu` as legacy; include it in every exhaustive match | round-trip tests |
| `crates/neko-domain/src/warp_node.rs` | `MasqueWarpSpec` | add `masque_sni: Option<String>` | fold/round-trip |
| `crates/neko-domain/src/chain.rs` | chain support table | `Mu`/`Mx` are supported; `ChainBlock::Mu` is never produced | table test |
| `crates/neko-store/src/actor.rs`, `warp.rs` | protocol spelling; node write | `"mx"` in both directions; new nodes written as `Mx` | round-trip, fold |
| `crates/neko-store/migrations/0023_*` | `servers`/`warp_profiles` CHECK | allow `masque + xray` | migration on a copy of the live DB |
| `crates/neko-runtime/src/singbox/compiler.rs` | AUX bridge | `Wgx | Mu | Mx` | compiler tests |
| `crates/neko-control/src/warp.rs` | `binary()`, start loop, SNI resolution | xray for MASQUE; SNI priority; `via` for acquire | unit tests |
| `crates/neko-platform/src/config.rs` | `AppConfig` | `warp_masque_engine`, `warp_masque_sni`, `warp_masque_sni_candidates`; first-run seeding | config tests |
| `packaging/defaults/nekotui-defaults.toml` | new: the build's first-run seed | `[warp.masque] sni = "<the build's name>"` with the jurisdiction note | parser test + static check |
| `crates/neko-platform/src/first_run.rs` | new: read the seed | discovery (`NEKOTUI_DEFAULTS_FILE` → exe dir → `Resources`), parse, warn-and-ignore | unit tests |
| `tools/xtask/src/main.rs`, `scripts/install.sh`, `scripts/install.ps1` | packaging | stage/require the seed beside the binaries | static check |
| `crates/neko-tui/src/state.rs`, `app.rs`, `modal/mod.rs` | acquire modal | new Via row; inverted Create chip | render test + manual |
| `docs/adr/ADR-0203-*`, `ADR-0204-*` | decisions | new ADRs | — |
| `CHANGELOG.md` | user-visible change | iteration 74 section | — |

## 4. Hypotheses and checks

| # | Hypothesis about the cause | How to check | Result | Conclusion |
|---|---|---|---|---|
| H1 | The user's incident really is the 06:55 local event | `/usr/bin/log show` for launchd/nektuid in 2026-11-17 20:00 – 2026-11-18 07:00 | At **06:55:03.868** launchd logs `booting out service: caller = launchctl <- nekotui[57162] <- just[57140] <- zsh <- nexus-terminal`; daemon pid 18765 (up since Nov 13) is removed. At 06:55:14 the plist is re-registered, at 06:55:27 launchd spawns pid 59205 | confirmed: the TUI itself booted the long-lived daemon out |
| H2 | A TUI close aborts a handoff halfway | read `nekotui`/`nekotuid` signal handling | `nekotuid` handles SIGTERM/SIGINT only; `nekotui` installs **no** handler, so SIGHUP (closing the terminal) kills it at an arbitrary instruction. A backend switch calls `service::stop()`/`uninstall()` in `main`'s loop, after the daemon's runtime has already been stopped for handoff | confirmed |
| H3 | An embedded runtime outlives the TUI that owned it | look for the child processes after a TUI death | `nekotui-lite.log` at 03:54:17Z records `recovered stale managed runtime before embedded startup stopped=2` — two journaled engines left by an earlier TUI; `AppService` spawns two infinite supervisors that clone it, so dropping the client does not drop the service | confirmed |
| H4 | The zapret advice is the carrier's own text | find the red line in the sources | `ZapretExitStatus::advice()`: `the {runtime} daemon is not answering — start it (macOS: \`colima start\`)`; that is printed when `daemon: false` | confirmed: it is a *read*, and a read cannot repair a stale carrier socket |
| H5 | "Ports are taken" is `PortBusy` from the shared AUX pool | read the allocator | `allocate_reserved`/`allocate_reserved_down` probe each port by binding; every occupied port is skipped and the error is `PortBusy`; a leaked runtime or an exit container holds exactly those ports | confirmed by code |
| H6 | The logs of 00:00–07:00 are still available | list `~/Library/Logs/NekoTUI` | file logs start at 14:03Z (17:03 local) and end at `.log.4`; the earlier window is rotated away | rejected: only the unified log remains, and it is quoted above |

Consequence: the backend is not lost because of the daemon's own bug. The TUI is allowed to (a) stop
the daemon it is attached to as part of a "switch engine"/"remove service" gesture and (b) be killed
at any instruction by a terminal close, and the embedded owner it may have created leaks its engines
and their ports. The fix is to make the TUI's death a *request handled at a safe point*, to keep the
daemon out of every path that is not an explicit switch, and to restore the service when a switch
cannot complete.

## 5. Work plan

- [x] Step 1 — item 1: signal → safe-point exit; no service action on an ordinary quit; rollback of a
      failed embedded handoff; ADR-0204; tests
- [x] Step 2 — item 2: `xray_masque` renderer and its golden tests
- [x] Step 3 — item 2: engine mapping, SNI resolution/validation, config and env
- [x] Step 4 — item 2: `Mx` badge across domain, store, compiler, chain, layer, TUI
- [x] Step 5 — item 2: migration `0023`, `Mu` legacy and hop support
- [x] Step 6 — item 2: doctor/status text; ADR-0203; deprecate every remaining `usque` dependency
- [x] Step 7 — item 3: `via` selector, inverted Create chip, tests
- [x] Step 8 — docs, CHANGELOG, version, verification, report
- [x] Step 9 — item 4 (follow-up): packaged seed, `first_run` parser, creation seeding **and** the
      one-shot marker-guarded merge into an existing file, packaging/installers/dev wiring, tests,
      ADR/CHANGELOG, static check
- [x] Step 10 — fix `0023` on an already-folded catalogue (`no such table: warp_profiles` behind the
      packaged launch failure), regression test, real-data rehearsal on a copy

### 5.1 The SNI path, checked end to end

The maintainer asked whether the name in force is taken from the configuration
file, the environment or the default, and whether it actually reaches the tunnel. The answer, in
order of the code:

1. `AppConfig::load_or_create` reads `config-v1.json` into `warp_masque_sni` and then applies
   `with_environment_overrides`, which records `NEKOTUI_WARP_MASQUE_SNI` **separately** in
   `warp_masque_sni_env` (never written back). Both paths exist in release and development builds.
2. The process that performs the acquire or start owns that `AppConfig`: an embedded TUI, the
   foreground daemon, or a service daemon. `WarpEngineActor::snis_for` calls
   `warp::sni::resolve` with profile → environment → config → default, and `auto` walks
   `warp_masque_sni_candidates`.
3. `up_inner` passes each chosen name to `render_for`; the Xray renderer writes it verbatim as
   `outbounds[0].streamSettings.tlsSettings.serverName`, and the name is part of `spec_digest`, so a
   changed name restarts the sidecar instead of reusing one that presents the old name.
4. `WarpAcquire::status`/`warp status` prints the name **and the level** (`profile`, `env`, `config`
   or `default`), and warns when it is a Cloudflare name.
5. At acquire time, `sni_for_new_node` resolves the same priority once and writes a non-default,
   non-`auto` name onto the new `MasqueWarpSpec.masque_sni`. This is what makes a name chosen under a
   daemon survive that daemon's restart; the default and `auto` are left unwritten on purpose.

Architectural conclusion: the **configuration file** is the persistent level for every owner (a
service daemon does not inherit the TUI's environment); the environment is a per-run override for the
owner that sees it (`just run`, an embedded TUI, a foreground daemon); the node field makes one
acquire's choice durable.

The build's configured name is neither compiled into the binary nor a fifth level. It reaches a
fresh installation through the bundle's `packaging/defaults/nekotui-defaults.toml`, and an existing
one through the same file applied **once**: on the first start of this build a file without
`applied_defaults_format` is merged with the seed (only absent values), backed up first, and every
other key — including one this version does not know — is preserved; the marker then prevents any
later re-seed. `warp status` reports the result as `config`, and deleting it keeps it deleted. On
this machine the live `config-v1.json` has `usque_path: null` and no `warp_masque_sni` (it predates
the seed); the migration was rehearsed on a **copy** of that file and the live one was not touched.
The packaged file's comments explain that the name must be trusted in the jurisdiction the tunnel is
used from, and give an editable example. The packaged file is never used to synthesize environment
variables: env stays an explicit per-run override.

## 6. Decisions, risks, must-not-break

- Decision: a terminal close is a **request**, not a signal to die on. The process finishes the
  gesture it is in (a backend switch, a stop) and then exits. (ADR-0204)
- Decision: `Mu` stays readable forever; `Mx` is only ever written for new rows. The engine is not
  derived from the badge. (ADR-0203)
- Decision: the `via` selector is **derived** from the applied plan on every draw; the modal stores
  only a **port**, and a port that is no longer listening reads as `—` rather than being passed to
  `reqwest`. (iteration decision, recorded here and in the report)
- Decision: the acquire **writes** a non-default, non-`auto` SNI onto the new node, because a service
  daemon reads the configuration at its own start and cannot see the TUI's environment. The default
  and `auto` remain start-time levels.
- Decision: the packaged SNI is a seed applied **once per installation**, not a live level. A new
  file gets it at creation; an existing file gets the absent values merged on the first start of the
  build, guarded by `applied_defaults_format`. The merge preserves every other key, backs the file
  up, never replaces a user's name, and never re-adds a name the user deleted. No environment
  variables are synthesized from the packaged file — env stays an explicit per-run override. The
  shipped name is jurisdiction-specific and the file's comments say so.
- Decision: every remaining `usque` surface is `#[deprecated]` with a removal checklist in
  `upstream/usque.toml`; the transitional flag is the only path that reaches it.
- Risk: the DB migration must not rewrite existing rows; it only rebuilds the retired catalogue with
  a widened CHECK, copying every column and recreating all four indexes.
- Risk: forcing `h2` when a hop is present changes which variant a chain user sees. It is the only
  variant that can work over a TCP hop (§5 of the guide).
- Must not break: `Wgx` (byte-identical config), `Mu` rows reading and tunnelling, the chain's
  `dialerProxy` rule for `Wgx`, `--remote`, the owner lock, the acquire's terms gate.

## 7. Open questions

- Question: does the guide's per-profile SNI column apply? → the profile table is retired in this
  codebase (`ADR-0117`); the per-node equivalent is `MasqueWarpSpec.masque_sni`, which is where the
  priority's first level is read from. Acting on that.
- Question: the guide's TLS pin pre-flight needs the peer certificate. → no TLS client exposing it
  is a workspace dependency; the end-to-end probe the runtime already runs (`warp=on` through the
  sidecar) is a stronger check and is used instead. Recorded as a deviation in ADR-0203.
- Question: `warp_masque_engine = "usque"` transitional flag — keep? → keep for one release, as the
  guide says; `usque` is no longer resolved or required otherwise.

## 8. Verification log

| Date and time | Command | Result | Notes |
|---|---|---|---|
| 2026-11-18 22:00 | `/usr/bin/log show --start "2026-11-18 06:50:00" --end "2026-11-18 07:02:00" --predicate 'eventMessage CONTAINS "app.nekotui"'` | passed | bootout caller chain at 06:55:03, re-registration 06:55:14, spawn 06:55:27 |
| 2026-11-18 22:00 | `launchctl print gui/501/app.nekotui.nekotuid` | passed | `runs = 2`, `last terminating signal = Terminated: 15` |
| 2026-11-18 21:55 | `ls -la ~/Library/Logs/NekoTUI` | passed | oldest retained line 14:03Z; 00:00–07:00 lost |
| 2026-11-19 00:40 | `cargo check --workspace --all-targets` | passed | no errors, no warnings from the changed files |
| 2026-11-19 00:45 | `cargo test -p neko-tui` | passed | 372 tests, incl. `warp_via_tests`, `warp_add_render_tests`, `termination_tests`, `warp_add_row_tests` |
| 2026-11-19 00:50 | `cargo test -p neko-store` | passed | 52 tests, incl. `migration_23_rebuilds_the_profile_catalogue_and_widens_the_engine_set` |
| 2026-11-19 00:52 | `cargo test -p neko-domain -p neko-control` | passed | 145 + 178 tests; fold now asserts the `Mx` row |
| 2026-11-19 00:55 | `cargo test --workspace --no-fail-fast` | failed (environment) | only the 4 `zapret::lan_relay` tests that bind `127.0.0.2`; reproduced as a bare-socket failure on this machine (pre-existing, named in iteration 73's report) |
| 2026-11-19 01:00 | `python3 scripts/verify-static.py` | passed | 238 passed, 0 failed, 1 warning (generated caches); repointed ADR-0112/0113 markers and schema 23 |
| 2026-11-19 01:05 | read-only `config-v1.json` inspection | passed | live file has `usque_path: null` and **no** `warp_masque_sni`; no env var set; default would apply until the file is edited or the owner started with the env |
| 2026-11-19 01:10 | `cargo clippy` on the touched crates | failed (pre-existing) | remaining findings are in untouched files (`dns.rs`, `neko-import`'s `map().unwrap_or_default`, `lan_relay`), plus old pedantic findings in `coordinator.rs`; none introduced by this iteration after the fixes below |
| 2026-11-19 01:35 | `cargo fmt --all -- --check` | passed | after the last `cycle_warp_via` rewrite |
| 2026-11-19 01:36 | `cargo test -p neko-tui -p neko-platform -p neko-control` | passed | 372 + 126 + 178, plus 16/6/19/2/9/7 slice tests |
| 2026-11-19 01:38 | `cargo check --workspace --all-targets` | passed | finished in 45 s; the only warnings are two manifest warnings in `nekotui-win-helper`, pre-existing |
| 2026-11-19 01:40 | `cargo clippy -p neko-control -p neko-tui -p neko-platform --all-targets` | passed for new code | the five findings in `warp.rs` introduced by this iteration's edits (two `doc_markdown`, one `implicit_clone`, two `useless_conversion`) were fixed; the remainder are pre-existing style findings across these crates |
| 2026-11-19 02:20 | `cargo test -p neko-platform` | passed | 138 tests: the seed parses/trims, unknown keys are tolerated, a newer `format` and malformed TOML are ignored, the shipped file parses through the seeding code, a missing config is created seeded, an existing one is seeded once with a marker/backup and keeps its other keys, an explicit name wins, and a deleted one stays deleted |
| 2026-11-19 02:25 | `cargo test -p xtask` | passed | 22 tests |
| 2026-11-19 02:30 | `cargo test -p neko-store` | passed | 53 tests, including `migration_23_is_a_no_op_when_the_catalogue_was_already_folded_away` |
| 2026-11-19 02:35 | packaged launch rehearsal on a **copy** of the live catalog + config | passed | `--self-check` reads schema 22 → 23, 54 groups; the copy's config gained `warp_masque_sni = "yandex.ru"`, `applied_defaults_format = 1`, an injected unknown key survived, ports unchanged, one `.pre-defaults-*` backup, mode 0600; a second run left the file byte-identical |
| 2026-11-19 02:38 | `python3 scripts/verify-static.py` | passed | 246 passed, 0 failed, 1 warning; 8 new checks pin the shipped seed, the packager copy, both installers, the dev export and the seeding call site |

## 9. Step log

- 2026-11-18 22:10 — recon, code map, hypotheses. Next: item 1 implementation.
- 2026-11-18 23:20 — item 1: `TerminationExit`/safe point and the handoff rollback; tests.
- 2026-11-18 23:50 — item 2: `xray_masque` renderer, `sni` resolver, engine mapping, `Mx` across
  domain/store/import/compiler/TUI; migration `0023` and the rebuild test.
- 2026-11-19 00:15 — item 2: every remaining `usque` surface marked `#[deprecated]` with a removal
  checklist; the transitional flag is the only reachable path.
- 2026-11-19 00:35 — item 3: `via` row from the live plan, `socks5h` registration, inverted Create
  chip; unit and render tests.
- 2026-11-19 01:00 — SNI path audited end to end (see §5.1), including the daemon/config reality; the
  acquire now writes a named level onto the node; config/dev forwarding tests.
- 2026-11-19 01:20 — docs: ADR-0203/0204, CHANGELOG, version `0.1.74`, working document, report.
- 2026-11-19 01:40 — final sweep: fmt/check/targeted tests green; the clippy findings this iteration
  introduced in `warp.rs` (docs, `implicit_clone`, two `useless_conversion`) fixed. Changes remain
  uncommitted.
- 2026-11-19 02:10 — item 4: `packaging/defaults/nekotui-defaults.toml`, `neko-platform::first_run`
  parser/discovery, seeding in `load_or_create` (creation paths only), xtask staging, installer
  requirements, dev export, 10 platform tests, static check; ADR-0203 §3a and the jurisdiction note
  in the file's comments.
- 2026-11-19 02:30 — the packaged launch failed with "SQLite operation failed": `0023` ran against a
  catalogue the fold had already dropped. The step is now guarded by `table_exists` and records
  version 23 either way; regression test added. Rehearsed on a copy of the live catalog (schema
  22 → 23).
- 2026-11-19 02:38 — item 4 extended to existing installations: one-shot `applied_defaults_format`
  marker, merged write that preserves unknown keys, pre-seed backup, explicit names win, deletion
  stays deleted; no env synthesis. Rehearsed on a copy of the live config: seeded, marker, unknown
  key preserved, backup, second run byte-identical. Live files untouched.
