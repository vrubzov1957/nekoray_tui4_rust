# neko-zapret — Bootstrap Z4 record (macOS raw-tier: system `zapretd`, control socket, host engine, foreign-install detection)

**Status:** implemented; the engine is **reachable on every platform** (§3), the exit criterion is **not
executed** (§1).
**Date:** 2026-09-26 (daemon slice, commit `9df0b65`), 2026-09-27 (wiring slice, §3–§5).
**Scope:** `docs/architecture/zaprs-implementation-foundation-handbook-v1.md` §4 «Bootstrap Z4 — macOS raw-tier
(`zapretd`)», items 1–4, plus `ADR-0029-zapret-macos-daemon.md`, which §4 requires before Z4 starts. Item 5
(the `macos-15` arm64 integration test) is not implemented and cannot be run from this host; §1 and §6 say so
rather than implying otherwise.

This document is the audit trail for Z4. It records what the daemon slice built, what the wiring slice had to
change for the engine to be reachable at all, and the one place where the existing crash-recovery contract does
not survive contact with a system daemon (§5) — a hole the wiring slice *opens*, because before it the macOS
engine could never start and therefore could never leave a journal record behind.

The code is the source of truth; this file records *why* it is shaped the way it is.

---

## 1. Exit criterion — what is met, and what is not

> **Выходной критерий Z4:** то же, что Z3, но на Apple Silicon macOS через `zapretd`/`divert`-транспорт.

Restated as the three clauses `project.json` carries, because "то же, что Z3" is not checkable on its own:

| Clause | State |
|---|---|
| «активация стратегии ведёт `zapretd` через его сокет» | **Complete end to end, never executed.** `ZapretdEngine::start` stages the document into the run directory with absolute asset references, installs the document and both plists through one authorization, bootstraps the jobs, waits for the socket, and sends `use nekotui-active`. Every step is unit-tested; none has run against a real daemon, because that needs root (§6). |
| «health отражает состояние, о котором сообщает демон, а не живость процесса» | **Implemented and unit-tested.** `health_inner` asks the daemon for `status` and derives `Running` / `Degraded { reason }` from its own report — the datapath flag, the unsupported-op list, the document path the daemon actually loaded, and whether the answering binary is the one this installation resolved. There is no `try_wait` anywhere on this path. |
| «существующая чужая установка сообщается как foreign install, а не присваивается и не блокируется» | **Implemented** (§4). `neko_platform::zapret_daemon::foreign_install_detected()` reads the two upstream paths; the resolver now carries the answer on the host engine's record; nothing adopts, disturbs or refuses because of it. |

The honest summary: **the macOS engine is now reachable, and nothing has driven it.** That is the same
distinction Z3's record draws — "implemented and unit-tested" and "demonstrated on a host" are different claims.

---

## 2. What Z4 added

### 2.1 The daemon slice (commit `9df0b65`)

| Module | What it owns |
|---|---|
| `neko-platform::zapret_daemon` | §12.3's fixed constants (`/Library/Application Support/NekoTUI-Zapret`, `/var/run/nekotui-zapretd.sock`, `dev.nekotui.zapretd.plist`, anchor `nekotui-zapret`), both plists rendered as deterministic XML and linted against `plutil`, the step lists (`install_steps` / `bootstrap_steps` / `uninstall_steps` / `strategy_install_step`), `status()` decided by the **socket** rather than by `launchctl print` (reading the system domain needs root), and `foreign_install_detected()`. 25 tests. |
| `neko-runtime::zapret::ctl` | The §11.5 client: one request per connection, one JSON object per line, a 1 MiB line cap, `version`/`status`/`use`/`stop`/`caps`, typed errors. No `zaprctl` dependency (ADR-0029's last paragraph). |
| `neko-runtime::zapret::engines::zapretd` | The §11.4 supervisor over that socket: stage → install → bootstrap → `use`, a byte comparison before spending an authorization, `await_socket` bounded at 10 s, `degraded_reasons`, and `stop` sent on **every** stop. |
| `neko-runtime::zapret::compiler` | `rebase_assets`: the compiled document's list and fake references rewritten to absolute paths under the run directory, so the load-parity contract of Z2 keeps comparing bare-name documents. |

### 2.2 The wiring slice (this continuation)

The daemon slice deliberately stopped at a minimal compiling boundary. Three things were still missing, and all
three are what this slice adds:

1. **`HostEngine` refused on macOS** (§3). `crates/neko-runtime/src/zapret/host.rs` exported an *uninhabited*
   type there, so the coordinator's `HostEngine::new` returned "the macOS raw-tier engine (`zapretd`) arrives in
   bootstrap step Z4" — after Z4 had arrived. The engine existed; nothing could name it.
2. **§9.5 was detected but never reported** (§4). `foreign_install_detected` was hard-coded `false` with a
   comment deferring it to this slice.
3. **Crash recovery would have signalled the daemon** (§5). Not a defect before this slice, because the macOS
   plane could never be live; a defect the moment it can be.

---

## 3. The host engine: one type, three arms

`host.rs` is the single place where "which engine does *this* build run" is written down (ADR-0027 decision 2),
and it now has three arms instead of two:

```text
linux   -> HostEngine { inner: NfqwsEngine }     supervised child process
macos   -> HostEngine { inner: ZapretdEngine }   system LaunchDaemon over a control socket
windows -> HostEngine {}                          uninhabited; the engine is Z5
```

The coordinator is untouched by the change: it hands over the same four things on every platform (the resolved
binary, the elevation runtime directory, the run directory, the content-addressed asset store) and gets the same
five methods back. The macOS arm resolves §12.3's constants itself, which is what keeps the coordinator's call
site byte-identical across platforms; those constants are compile-time values, so resolving them reads no file
and asks for no privilege.

Two constructor checks survive on every arm, and they mean different things:

* an **unusable** engine returns the resolver's own `ZapretEngineUnavailable` — rebuilding it here would lose the
  reason that names the concrete path or the platform mismatch;
* an **available engine of the wrong kind** is `InvalidArgument`, not `ZapretEngineUnavailable`. The resolver
  cannot produce that state for a foreign kind, so reaching it means the caller resolved one engine and compiled
  for another — a wiring bug, and the difference decides whether the user goes looking for a file that was never
  the problem.

The `display` helper that names an engine in those messages is declared once for the two arms that can build an
engine rather than repeated in each: a divergence there would surface only in a diagnostic on one platform, which
is exactly the drift review does not catch.

**Tests moved with the type.** `supervisor.rs`'s `the_host_engine_refuses_where_the_backend_is_a_later_step` was
`cfg(not(target_os = "linux"))`, so on macOS it passed for a reason that had just stopped being true. The refusal
test now lives in `host.rs` next to the `pending` arm it describes (where it is compiled only on the platforms
that have that arm), and `supervisor.rs` keeps a test of what it still owns: that the **real** host engine — not a
`ScriptedEngine` — answers `pid()` and `health()` the way an idle slot needs. On Linux and macOS neither test
touches the disk.

---

## 4. §9.5: where the warning belongs

`ZapretEngineInfo::foreign_install_detected` is a field of an *engine record*, but a `zapret-for-mac`
installation is a fact about the **machine**. Two consequences, both deliberate:

* The flag is attached to the record of the engine this host runs, and to no other. A naive implementation would
  set it on all three probes and a user would read "a foreign install affects `nfqws`, `winws` and `zapretd`".
  `carries_foreign_install(kind, host)` is the one predicate that decides it, and it is tested.
* The flag is set on the **unavailable** records too, not only on a usable one. The case the warning exists for is
  precisely "upstream is installed *and* our engine is missing" — a development checkout, or an install that
  failed — so suppressing it there would silence it exactly when a user needs it.

`false` off macOS is a fact about the platform, not a placeholder: the predicate reads two fixed Darwin paths, and
on a host where upstream's installer cannot exist the condition cannot hold.

The banner test that previously asserted `!info.foreign_install_detected` with the comment "§9.5 is a macOS
slice" now asserts the **wiring** — that the resolver reports what the predicate says — because a hard-coded
`false` would pass on a clean machine and fail on a developer's.

---

## 5. Crash recovery: the plane that is not a process we own

This is the one place where an existing contract does not survive contact with a system daemon, and it is worth
reading in full because the failure mode is silent.

`recovery::recover_runtime_journal` is the durable-journal path that runs before a new `RuntimeManager` is
created. Its contract, written for four planes that are all child processes this installation started, is: *the
recorded config path must be inside our runtime root, the PID's process-start identity must match exactly, then
signal it — `pkexec`/`sudo` when the record says privileged.* The raw-tier slot was added to that journal in Z3,
where the raw tier really is a child process (`nfqws`).

On macOS the raw tier is a root `LaunchDaemon`, and the sentence breaks in both directions at once:

* **Signalling the daemon is wrong even when it works.** launchd restarts a `KeepAlive` job, and the restarted
  daemon reloads the strategy its plist names — so a successful `kill` restores the very datapath recovery was
  trying to remove, while reporting `stopped: 1`. The user is told the plane was taken down and it is steering
  packets.
* **Signalling the daemon usually cannot work.** It runs as root, so the kill goes through
  `sudo -n /bin/kill`. Without a cached ticket that fails closed, which turns "you crashed with zapret enabled"
  into "the application will not start". And the process-identity check the contract depends on is read from an
  unprivileged process inspecting a root one, so a `None` identity would fail recovery with `RuntimeForeign` for
  a process that is entirely ours.

**Decision: the raw-tier slot's recovery goes over the engine's own control plane where one exists.**
`recovery::stop_raw_tier(record)` returns `Some(stopped)` for the raw-tier slot on macOS and `None` everywhere
else, and `None` is what routes the record to the identity-checked pid path. The daemon's `stop` command is the
platform's primitive for this: it tears the datapath down and leaves the job loaded, which is exactly the state
the next `Enable` wants to find.

Two supporting facts were **measured**, not assumed, in the pinned upstream (`naladwepo/zapret-for-mac`
`v0.2.0`) rather than reasoned about:

| Fact | Where |
|---|---|
| The socket is `0660` owned by group `admin` (fallback gid 80), so an administrator can send `stop` without a prompt. | `internal/ctl/proto.go:45` (`SocketMode = 0o660`), `internal/ctl/server.go:769` (chowns to the group) |
| `stop` is a top-level ctl command that takes the datapath down and does **not** unload the job. | `internal/ctl/proto.go:64`, dispatched at `internal/ctl/server.go:449` |

What was deliberately **not** chosen: `launchctl bootout system/dev.nekotui.zapretd`, which the engine's own doc
comment had named as the recovery path. It is a heavier primitive — it unloads the job, leaves the pf anchor to
the guard job's next 5-second pass, and makes the next `Enable` re-bootstrap — for no gain over asking the daemon
to stop doing the one thing that matters. The comment is corrected rather than left standing.

The positive branch is **not** unit-tested: reaching it opens the real socket, and on a machine that has the
daemon installed that would stop a datapath the person running the suite may be relying on. The tests assert the
*decision* (which slots route where, which needs no I/O), and the positive branch belongs to the §19-style
flag-gated integration test with every other live-engine path in this track.

---

## 6. What Z4 deliberately did not do

* **No live execution, and no integration test.** §4 item 5 wants a `macos-15` arm64 runner where the daemon
  starts under our label, answers `status`/`version`, `use` switches the strategy and `stop` stops it. It is not
  written. Nothing in Z4 has run against a real `zapretd`: installing the jobs, bootstrapping them and sending
  `use` all cross the privilege boundary, and this host has no privileged runner. The unit tests are written so
  that **no test can reach the password prompt** — every one either refuses during validation or fails while
  staging assets, both of which happen first.
* **No `ZapretApply` caller.** `neko-control` still does not call `RuntimeHandle::zapret_apply`, and nothing
  selects a `CompileTarget` per platform in production. So a strategy can be compiled to a `zapretd` document and
  started through the coordinator's own command, but no user action reaches either. That is Z5's vertical slice
  (§9.1, §9.3), and it is the reason this record does not claim the exit criterion.
* **No `zapret-golden-refresh`.** Carried out of Z3 and still not written; see §10.
* **`EngineCompat` is still empty** for converted strategies, unchanged from Z2 and for the same reason.
* **No TUI surface** for any of this (§15): no badge, no columns, no modals, no hotkeys.
* **No `tpws`/proxy tier** (§11.6) — the placeholder still returns `ZapretEngineUnavailable`.

---

## 7. Handbook gaps found by Z4

Recorded in `project.json` → `handbookGapsFound`.

| id | summary |
|---|---|
| `z4-install-timing` | §12.3 says the launchd job is installed **once, before the first `start`**, and §11.4 has `start` write the strategy into `ZapretSystemPaths::strategy_file()`. Measured, both halves fail: the data directory is root-owned `0755`, so an unprivileged process cannot write the document the handbook tells it to write, and the job cannot be *loaded* before a document exists, because the daemon loads its strategy before it binds the socket and its own default is not ours — a job loaded first exits and is restarted in a launchd throttle loop. ADR-0029 resolves it (our own plists; a staged document handed over by absolute path; installation lazy, on the first `start`); this row exists so the gap is not mistaken for an implementation choice. |
| `recovery-mechanism` | The handbook defines the durable runtime journal and the recovery contract in process terms only — a PID, a process-start identity and a config path — and never says what recovery means for a plane whose engine is a system service rather than a child. Z3 put the raw-tier slot into that journal; Z4 discovered that the process reading of it is not merely useless on macOS but actively wrong (§5). The implementation branches inside `recovery::stop_raw_tier`, and the handbook has no place to say so. |

---

## 8. Verification

All commands after the **last** edit of the slice; `export PATH="/opt/homebrew/bin:$PATH"` first.

| Gate | Result |
|---|---|
| `cargo fmt --all -- --check` | clean |
| `cargo check --workspace --all-targets --all-features` | clean apart from the 2 documented pre-existing `unused Result` warnings in `neko-runtime/src/singbox/compiler.rs` |
| `cargo clippy -p neko-runtime --all-targets --all-features --no-deps` | **no findings in any file this slice touched** (`zapret/host.rs`, `zapret/capabilities.rs`, `zapret/supervisor.rs`, `recovery.rs`). The six `recovery.rs` findings and the two `zapret/ctl.rs` findings are pre-existing and unchanged — verified by line, not by absence: the collapsible `if`s and the two missing `# Errors` sections are the same code as at `HEAD`, and `io_error`'s `needless_pass_by_value` is untouched. |
| `cargo test --workspace --locked --no-fail-fast` | 21 targets ok; exactly one failing target, `neko-tui --lib`, the 2 documented `traffic.rs` failures. |
| `neko-runtime` lib | **191** (164 matching `zapret::`); the continuation adds 8 net (4 in `host.rs`, 1 in `supervisor.rs`, 3 in `capabilities.rs`, 1 in `recovery.rs`, minus the refusal test moved into `host.rs`'s Windows-only arm). |
| `neko-platform` lib | 40, of which **25** are `zapret_daemon`. |
| `neko-runtime` golden | 7 (`zapret_toml_golden`) |
| `xtask` | 14 |
| `scripts/verify-static.py` | 79 passed, 1 failed — the inherent "no generated build caches" check |

**What these numbers do not prove.** No test in this slice has run against a real `zapretd`, a real launchd job,
a real socket or a real pf anchor. The macOS code path is *reachable* and *compiles on the host that will run
it* — which is more than Z3 could say for its Linux path — but reachable is not exercised. The only way to
discharge the exit criterion remains a privileged macOS host, and the only way to keep it discharged is the
`macos-15` job §4 item 5 asks for.

---

## 9. Commit state

| Commit | Contents |
|---|---|
| `debec79` | initial macOS `zapretd` backend scaffolding |
| `9df0b65` | the daemon slice: `zapret_daemon`, `ctl`, `engines::zapretd`, compiler rebasing, ADR-0029 |
| this slice | `host.rs`'s macOS arm, the §9.5 wiring, recovery over the control plane, this record |

`project.json` carries the slice ledger; `CHANGELOG.md` carries the user-facing bullets.

---

## 10. Where Z4 leaves the track

**Next is Z5** — «тестер, Windows, TUI/API» — and it is the first slice whose exit criterion a user can see:
import from the clipboard → the catalog shows the strategy in its own group with a badge → `Test` reports
connectivity → `Enable` brings the engine up → `Share` puts a `zapret://` string back in the clipboard.

The three things Z4 hands it:

1. **A reachable engine on two of the three platforms.** `HostEngine` is real on Linux and macOS; Windows is the
   remaining arm, and `pending`'s refusal already names it.
2. **A named gap at the front of the slice:** nothing selects a `CompileTarget` per platform outside tests. That
   decision is the hinge between the catalog and the engine — pick the wrong target and `Enable` fails with
   "engine unavailable", which reads as a missing file rather than a wrong choice.
3. **Two carried items, with reasons rather than apologies:**
   * `xtask ZapretRefreshFixtures` / `just zapret-golden-refresh` (§18), carried out of Z3. It is a pin-bump tool
     for a corpus that will not be re-pinned until upstream moves, and it needs the local Go checkouts to verify
     itself; a user who cannot yet press `Enable` is the more expensive absence, so Z5's vertical slice goes
     first.
   * The `macos-15` arm64 integration test (§4 item 5), which cannot be discharged from this host at all.

The risk Z4 hands forward is the one it inherited: **Z3's exit criterion is still unexecuted**, and Z4 adds a
second unexecuted criterion beside it. Neither may be read as proven because its code is complete.
