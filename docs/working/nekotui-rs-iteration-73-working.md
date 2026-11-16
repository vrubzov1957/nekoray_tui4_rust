# Working document: iteration 73 — the TUI can attach to a daemon that outlived its temp directory

> Document status: done
> Started: 2026-11-16 · Last updated: 2026-11-16 16:05
> This is the iteration's memory. After context compaction, re-read it in full and compare it with
> `git status`. It must describe the real state of the working tree, not intentions.

## 1. Task

The maintainer's report, in his words and in order (translated: the TUI must attach to a running
daemon backend and only start an embedded runtime when none is running; that already worked, and
stopped working after the TUI had been closed for a few hours while only the daemon ran).

| # | Task item | Acceptance criterion (verifiable) | State | Evidence |
|---|---|---|---|---|
| 1 | Explain why `just run-package` now died with `Error: read daemon token` even though a `nekotuid` is still running | The cause is named with evidence from the machine, not a theory only | done | §4, H2–H5 |
| 2 | Make the TUI attach to a daemon that has been up for hours/days after the TUI was closed | A daemon started before the TUI, with the TUI closed for longer than the OS temp sweep, is still discovered and authenticated on the next `nekotui` launch | done | control files in `data_dir`; manual run against a live daemon attached (§8) |
| 3 | Keep embedded fallback exactly as it is: no daemon ⇒ a temporary backend | `--auto` with no daemon still acquires the owner lock and runs embedded; `--remote` still refuses; no second runtime owner is ever created | done | `auto_backend` untouched; new classification only fires when a live daemon cannot be authenticated |
| 4 | Work correctly on all three platforms (macOS observed, Windows not reported, Linux untested) | The layout rule is one rule for all platforms; Windows keeps a persistent location; Linux gains one | done | `data_dir`-rooted on every platform; `install_file` handles the Windows rename rule |
| 5 | Prefer a shell-script fix if one is sufficient | Either the fix is in `scripts/`, with the reason recorded, or the reason a script cannot fix it is recorded | done (not sufficient) | §4 H4 |
| 6 | Follow the iteration process: working doc, ADR where the decision is architectural, report | `docs/adr/ADR-0202-…`, this document, `docs/iteration_reports/nekotui-rs-iteration-73-report.md`, CHANGELOG | done | files written; report checked with `check_report.py` |

## 2. Initial repository state

- Branch and commit at start: `main` @ `af7c153` (`chore(zapret): clean zapret strategies and
  rescan live DB`), version `0.1.72`, iteration 72 finished and reported.
- Uncommitted changes at start (`git status`): clean working tree; one stash entry (not touched).
- The maintainer's own installation on this machine is the evidence: the failing run was
  `j run-package` → `dist/darwin-arm64/nekotui`, and a daemon from a previous `just package` run is
  still alive (`pid 18765`, started `Fri Nov 13 10:32:01 2026`, `nekotuid run`).
- `repo_recon.py`: Rust/edition 2024, 13 workspace members, ADRs up to `ADR-0201`,
  `CHANGELOG.md` has an unreleased section per iteration, `docs/working/` and
  `docs/iteration_reports/` carry one file per iteration. `project.json` is stale since iteration 30
  and is not treated as a source.

## 3. Code map

| File / module | Responsibility | What to change | What to verify |
|---|---|---|---|
| `crates/neko-platform/src/paths.rs` | one place that resolves every app path, for all platforms | `daemon_file()`/`token_file()` move from `runtime_dir` to `data_dir`; legacy paths added for migration | unit test on the layout rule |
| `bins/nekotuid/src/lib.rs` | the daemon body: token, discovery, listener | adopt a legacy token instead of minting a new one; atomic 0600 write; replace an empty token file; drop a stale legacy discovery record | unit tests: adoption, stability, empty file, permissions |
| `bins/nekotui/src/main.rs` | the client: discovery, probe, auto/remote/embedded selection | discovery = new path then legacy path, token tied to the record's location; a live daemon with an unusable token is an actionable error, a dead one is "no daemon" | unit tests on discovery preference and on the missing-token classification |
| `docs/architecture/implementation-foundation-handbook-v1.md` | §7.1 file locations, §13.1 discovery/auth | record the new location | text matches code |
| `docs/adr/ADR-0202-…` | the decision | new ADR | — |
| `CHANGELOG.md` | user-visible change | new iteration 73 section | — |

## 4. Hypotheses and checks

| # | Hypothesis about the cause | How to check | Result | Conclusion |
|---|---|---|---|---|
| H1 | Something in the repository deletes `daemon.token` | search every writer/remover of the path | only `nekotuid` creates it; nothing removes it | rejected |
| H2 | The token file is gone from the OS-managed temp directory while its sibling `daemon.json` survived | list `$TMPDIR/NekoTUI-501` and compare with `daemon.json` | `daemon.json`, `runtime-owner.json`, `aux/`, `warp/` present; `daemon.token` absent; daemon alive | confirmed |
| H3 | The two files age differently, so an age-based sweep takes one and not the other | compare when each is written | `daemon.json` is rewritten at **every** daemon start; `daemon.token` is written **once** and then only read | confirmed by code |
| H4 | A shell script could have prevented it | look for a launch path that covers every way `nekotui`/`nekotuid` starts | a wrapper can only `touch` the file for the run it wraps; the service/launchd daemon and `nekotui` started by any other means are outside it, and a touched file still lives in a directory the OS is entitled to empty | rejected as a fix; the layout is the defect |
| H5 | The macOS temp sweep is what removed it | forensic check of the directory | nothing in `$TMPDIR` at any depth is older than three days while the runtime directory itself dates from Nov 12–13; the daemon log shows a working client at 09:16–09:17 and the first missing-token failure at 11:30 | consistent; the exact sweep pass is not recoverable from the retained logs, and is not needed |
| H6 | Windows has the same defect | read `AppPaths::resolve()` for `target_os = "windows"` | `runtime_dir = %LOCALAPPDATA%\NekoTUI\runtime` — a persistent directory, not a temp one | different only by accident; the fix must keep it persistent and adopt the old file |

Consequence of H2+H3: a daemon that has been up longer than the OS temp sweep's horizon loses the
credential its own running process still holds, and no client can authenticate any more. The TUI
then aborts on the first read of the missing file (`Context::context("read daemon token")`), which
is also why the message names a file operation rather than a state a person can act on.

## 5. Work plan

- [x] Step 1 — reproduce from the machine's own state (H1–H6)
- [x] Step 2 — move both daemon control files to `data_dir` on every platform, with legacy
      fallbacks in both directions so a daemon started by the previous build stays reachable
- [x] Step 3 — make the client's classification explicit: no daemon / live daemon with an
      unusable token / incompatible API / daemon that died, each with its own outcome
- [x] Step 4 — tests: layout rule, token adoption/rotation, discovery preference, missing-token
      classification
- [x] Step 5 — docs: ADR-0202, handbook §7.1 and §13.1, CHANGELOG
- [x] Step 6 — verification: fmt, check, clippy on touched crates, workspace tests
- [x] Step 7 — report, and the one manual step the maintainer has to take (the running daemon holds
      a token nobody can read any more, so it has to be restarted once)

## 6. Decisions, risks, must-not-break

- Decision: the daemon's **control files** (`daemon.json`, `daemon.token`) live in the persistent
  application data directory, because the token is a credential generated once and not derived
  state, while `runtime_dir` is defined as derived state the OS may empty. ADR-0202.
- Decision: both directions of migration are read paths, not a one-shot converter — a running
  daemon started by the previous build keeps working across the upgrade, and the first daemon
  started by the new build adopts the old token so no client sees a second rotation.
- Risk: `data_dir` on macOS is `~/Library/Application Support/NekoTUI`, the same directory as the
  catalog; the token is `0600` and the directory is `0700` (`AppPaths::ensure`), and the diagnostic
  bundle stays metadata-only, so nothing new is exported.
- Risk: a stale `daemon.json` in a persistent directory outlives a `SIGKILL`ed daemon. That is
  already a normal condition (the record is removed only on graceful shutdown) and is handled by the
  existing process-identity check; this iteration must keep that check on every path that reads the
  record.
- Must not break: the single-runtime-owner rule (`--auto` never creates a second owner when a daemon
  is live, even when it cannot authenticate); `--remote` (no fallback); `--embedded` (no probe);
  `NEKOTUI_HOME` (everything under it); a service-installed daemon (launchd/systemd/Task Scheduler
  start the same `nekotuid`, which resolves the same paths); Windows (persistent already).

## 7. Open questions

- Question: should the daemon recreate a deleted token file from memory while it runs? → cautious
  option: no. A deleted credential is a state a person has to be told about, and a silent rewrite
  would make "the token is the daemon's" unverifiable. With the persistent location the condition
  no longer arises by itself; the message tells the maintainer what to restart.
- Question: does the fix need a version bump? → the project counts finished iterations in the
  workspace version (`ADR-0184`); iteration 72 left it at `0.1.72`, so this iteration's close sets
  `0.1.73`.

## 8. Verification log

| Date and time | Command | Result | Notes |
|---|---|---|---|
| 2026-11-16 15:00 | `ls -la "$TMPDIR/NekoTUI-501"` | done | no `daemon.token`; `daemon.json` + `runtime-owner.json` (Nov 13) present |
| 2026-11-16 15:00 | `ps -p 18765` | done | `nekotuid run` alive since Nov 13 10:32 |
| 2026-11-16 15:02 | `find "$TMPDIR" -maxdepth 1 -mtime +3` | done | empty — nothing older than three days survives there |
| 2026-11-16 15:03 | `grep -rn "daemon.token"` over the tree | done | only `paths.rs`, `nekotuid/src/lib.rs`, `nekotui/src/main.rs` |
| 2026-11-16 15:20 | `cargo test -p neko-platform -p nekotuid` | passed | 125 + 5 tests, 0 failures |
| 2026-11-16 15:25 | `cargo test -p nekotui` | passed | 16 tests, 0 failures (5 new) |
| 2026-11-16 15:35 | `cargo clippy -p nekotuid -p nekotui --all-targets --all-features --no-deps -- -D warnings` | failed on pre-existing findings only | remaining findings in `zapret.rs`, `warp.rs`, `dns.rs`, `Cli` bools; none in the changed paths |
| 2026-11-16 15:45 | `cargo test --workspace --no-fail-fast` | 4 failures, all pre-existing and environmental | `neko-runtime` `zapret::lan_relay` cannot bind `127.0.0.2` on this machine (`[Errno 49]`, reproduced with a bare Python socket); no other failure |
| 2026-11-16 15:50 | `python3 scripts/verify-static.py` | passed | 238 passed, 0 failed, 1 warned (build caches present, pre-existing) |
| 2026-11-16 15:59 | scratch home `target/iter73-home`, `nekotuid run --addr 127.0.0.1:47399` | passed | writes `data/daemon.json` + `data/daemon.token` (0600) |
| 2026-11-16 15:59 | `NEKOTUI_HOME=… nekotui warp status` | passed | client log shows connections to `127.0.0.1:47399`: it attached to the daemon |
| 2026-11-16 15:59 | delete `data/daemon.token`, rerun the client | passed (expected refusal) | `Error: the daemon at 127.0.0.1:47399 (pid N) is running but its API token … is missing or empty; restart the daemon …` |
| 2026-11-16 16:00 | move both files to `runtime/` (old layout), rerun the client | passed | still attaches — the compatibility read pairs the old record with the old token |
| 2026-11-16 16:00 | `SIGTERM` the daemon | passed | `data/daemon.json` removed, `data/daemon.token` kept (same value) |
| 2026-11-16 16:00 | move only the token to `runtime/`, restart the daemon | passed | log: `adopted the daemon token from the pre-migration location`; value unchanged; old copy removed |

## 9. Step log

- 2026-11-16 15:10 — recon, hypothesis table, plan. Next: `AppPaths` layout change.
- 2026-11-16 15:20 — `AppPaths` moved both control files to `data_dir`, legacy accessors added,
  layout test; daemon adopts a legacy token, writes atomically through `install_file`, drops a stale
  legacy record; the client classifies discovery/token states and names the recovery. Tests green.
- 2026-11-16 15:59 — end-to-end against a scratch home running the real daemon on a real port: new
  layout, attach, refusal when the token is removed, legacy attach, adoption on restart. Scratch home
  removed afterwards.
- 2026-11-16 16:05 — ADR-0202, handbook §5.1/§7.1/§13.1, CHANGELOG, version `0.1.73`; report next.
- 2026-11-16 16:12 — on the maintainer's request the live daemon (`pid 18765`) was kept running and
  its lost token was recovered from memory: `lldb` `process save-core`, 104 candidate 64-hex strings,
  exactly one answered `200` on `GET /v1/info` (the other 103 `401`), written back to
  `<runtime_dir>/daemon.token` `0600`, core deleted. Verified with the previous build, this build and
  the staged `dist/darwin-arm64` bundle — all attach. No restart, no connection loss.
- 2026-11-16 16:16 — `just package-macos` staged `0.1.73` into `dist/darwin-arm64` while the daemon
  ran; launchd (`app.nekotui.nekotuid`) keeps its old inode, the new bundle is what the next start
  executes and it will adopt the restored token.
