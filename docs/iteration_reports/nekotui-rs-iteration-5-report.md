# nekotui-rs — iteration 5 report

**Date:** 2026-09-05  
**Status:** PARTIAL

`PARTIAL` is intentional: the requested implementation is present and the repository-level static/invariant checks pass, but this artifact environment has no `cargo`, `rustc`, `rustfmt`, `just`, Clippy, or `sing-box`. Native Rust compilation/tests and real macOS SOCKS/TUN/system-proxy validation therefore remain **not-run**, not passed.

## 1. Baseline / references

- **Factual baseline:** `nekotui-rs-iteration-4-result.zip`, including the iteration-4 `Size -> Rect` hotfix.
- **Architecture constitution:** `docs/architecture/implementation-foundation-handbook-v1.md`, especially §6.7 Desired/Applied/Observed runtime, §15.6 connection markers, §15.7 header state, §15.9 logs, and §16.2 log destinations.
- **Behavioral reference:** supplied `nekotui_go_158` tree. It was used to verify header priority/colors, separation of selected vs connected state, log follow/pause behavior, one-row log rendering and runtime-log sanitization. It was not merged wholesale.
- **Field evidence:** supplied `rstui-4(1).png`. The visible log corruption and stale-looking startup connection state were treated as product bugs, not cosmetic differences.

## 2. What was done

### 2.1 Fixed the event-log corruption root cause

The screenshot was not only a Ratatui wrapping/layout issue. Interactive `nekotui` initialized the default `tracing_subscriber::fmt()` writer, which writes to stderr. Ratatui owns the alternate-screen terminal on stdout; asynchronous tracing from sing-box supervision therefore painted raw timestamp/ANSI/log records directly over the TUI.

Iteration 5 separates log destinations:

- interactive TUI tracing is written to `<platform log dir>/nekotui.log`, never to terminal stderr;
- CLI/self-check mode keeps stderr tracing;
- sing-box stdout/stderr is drained concurrently by the runtime supervisor and forwarded through a bounded runtime-log broadcast to the public EventHub;
- the public TUI log receives sanitized/redacted runtime lines rather than tracing-subscriber wrapper records;
- a lagged public-log consumer emits a bounded dropped-line diagnostic while the file log remains the diagnostic source.

A start-time 10 MiB / 5-file rotation policy is present. The final handbook target of continuous non-blocking rotation is deliberately listed as a remaining limitation rather than being claimed complete.

### 2.2 Rebuilt event-log presentation around the Go behavior

- One logical event occupies exactly one viewport row. `Paragraph::wrap` is no longer used for the event body; long messages are clipped horizontally instead of consuming extra vertical rows.
- Public/TUI log ring is bounded to the handbook value of **5000**.
- `follow` is the default. Scrolling pauses follow, new events increase an unseen counter, and `End` resumes live tail.
- A paused viewport keeps the same logical history position as new lines arrive and as the bounded ring trims old rows.
- Log title now exposes `PAUSED +N · End: follow` when applicable.
- Severity markers follow the reference vocabulary: `·`, `!`, `▶`, `✗`, `✓`, `↻` with corresponding styles.
- Runtime ANSI/OSC/C1 sequences, literal escaped SGR (`\\x1b[...]` / `\\u001b[...]`), legacy manager prefixes, source prefixes and sing-box timestamps are stripped before public display.
- `[TUN]` / `[AUX]` remain deliberate plane badges instead of duplicated raw logger prefixes.
- EventHub sequence allocation for public log entries now occurs inside the single event owner, removing the previous `stats -> emit` sequence race.

This directly addresses the malformed multi-row overlay visible in `rstui-4(1).png`.

### 2.3 Selection is no longer presented as a live connection

The application had two separate stale-state paths:

1. persisted profile selection is valid UI state and should survive restart (`+`);
2. persisted Desired runtime was being replayed by embedded startup after stale-process cleanup, silently creating a fresh connection and making remembered intent appear equivalent to a live observed connection.

Iteration 5 introduces the policy recorded in **ADR-0012**:

- embedded interactive startup is stopped-by-default after stale-process recovery;
- old persisted Desired runtime is cleared while the selected server remains selected;
- daemon mode retains continuity semantics and may recover valid Desired runtime;
- `*` Primary, `-` AUX, active-connection modal state, quit guards, automatic traffic graph and TUN state require **Applied Running + matching Observed `ready=true`**;
- `+` remains a persisted selection marker and is not proof of connectivity.

This is a narrow correction to the existing Desired/Applied/Observed architecture, not a second state model.

### 2.4 Header color is driven by effective/observed state

The entire top header surface now follows the Go/reference priority required by handbook §15.7:

1. **TUN active → red** (`#4A2D38` surface);
2. else **system proxy active → blue** (`#293B52`);
3. else **Primary SOCKS active → green** (`#294039`);
4. else **idle/selected only → gray** (`#2B2D3E`).

Header state is computed only from already-held runtime/status data; rendering does not query the DB.

When a server is merely remembered/selected, the header remains gray and reports `◆ SERVER SELECTED  runtime off`. A real SOCKS endpoint/count is shown only when Primary is effectively active.

### 2.5 System-proxy status is re-observed instead of trusting the journal

The system-proxy journal is ownership/recovery state, not sufficient proof that the OS still has the proxy enabled exactly as NekoTUI applied it.

Iteration 5 therefore:

- requires an Observed-ready Primary before enabling system proxy;
- re-reads the native OS proxy snapshot when status is requested while NekoTUI owns the journal;
- compares that snapshot to the exact journaled `applied_state_json`;
- drops ownership and reports `ExternallyModified` when the OS state differs;
- requires an Observed-ready Primary before system-proxy recovery can remain owned;
- keeps the existing rollback path when Primary ceases to be observed ready.

This prevents a stale journal alone from keeping the header blue or claiming active system proxy.

### 2.6 Next critical handbook batch implemented

The additional batch chosen from the handbook/reference is the **runtime truth + logging boundary**, because both reported defects exposed that boundary directly:

- §6.7: visible state now respects Desired / Applied / Observed separation;
- §15.6: selected and connected markers no longer conflate;
- §15.7: header palette and state priority are implemented from effective runtime state;
- §15.9: 5000-line bounded log, follow/pause/unseen/severity behavior;
- §16.2: interactive file log + bounded public log, with terminal stderr reserved for explicit CLI/dev paths.

No new third-party dependency was added.

## 3. Changed / new files

| Path | What / why |
|---|---|
| `CHANGELOG.md` | Iteration-5 behavior and architecture summary. |
| `bins/nekotui/src/main.rs` | Interactive tracing redirected away from alternate-screen terminal; bounded start-time file rotation; CLI remains stderr. |
| `crates/neko-runtime/src/runtime_log.rs` | New typed bounded runtime log payload/stream boundary. |
| `crates/neko-runtime/src/lib.rs` | Exposes runtime-log types to the control layer. |
| `crates/neko-runtime/src/coordinator.rs` | Owns runtime-log broadcast and passes it to all Primary/AUX/TUN supervisors. |
| `crates/neko-runtime/src/supervisor.rs` | Concurrent stdout/stderr drain; redacted lines bridged to public runtime logs while tracing goes to file. |
| `crates/neko-control/src/event_hub.rs` | 5000-entry log ring, actor-owned log sequence, stronger ANSI/runtime-prefix sanitization and regression tests. |
| `crates/neko-control/src/app.rs` | Embedded stopped-by-default recovery, runtime-log bridge, Observed-ready gates, OS-observed system-proxy status/recovery. |
| `crates/neko-tui/src/state.rs` | Effective connection helpers requiring Applied + Observed readiness; unseen-log state and regression test. |
| `crates/neko-tui/src/table.rs` | `*`/`-` markers now represent effective live connections rather than merely Applied entries. |
| `crates/neko-tui/src/app.rs` | Runtime/log event handling uses effective connection truth; paused logs preserve position and unseen count. |
| `crates/neko-tui/src/reducer.rs` | Follow/unseen handling integrated with cyclic log navigation and `End` semantics. |
| `crates/neko-tui/src/render.rs` | Full-state header palette; one-row clipped event log; Go-style title, severity markers and timestamps. |
| `crates/neko-tui/src/theme.rs` | Exact Go-reference header surface/text palette constants. |
| `crates/neko-tui/src/modal/mod.rs` | Active-connections modal filters by effective live connection state. |
| `docs/adr/ADR-0012-runtime-startup-truth.md` | Durable decision on interactive recovery and visible runtime truth. |
| `scripts/verify-static.py` | Added invariants for terminal-safe tracing, runtime log bridge, Observed state, OS-observed proxy, header palette and event-log behavior. |
| `docs/iteration_reports/nekotui-rs-iteration-5-report.md` | This report inside the repository. |

## 4. Important architecture decisions

### ADR-0012 — runtime startup truth and interactive recovery

Accepted in this iteration.

- Embedded TUI does **not** silently reconnect persisted Desired runtime after startup cleanup.
- Daemon can preserve continuity semantics.
- Visible active Primary/AUX/TUN requires Applied + Observed readiness.
- Native system-proxy state is an additional observed leg and must match the exact state NekoTUI applied.
- Persisted selection remains independent from live connection state.

### Public runtime logs are an explicit channel

sing-box stdout/stderr is no longer made visible by allowing tracing to share the terminal. Runtime owns process output, control maps it into bounded safe public events, and tracing/file logs remain the internal diagnostic path. This matches the repository’s existing layer boundaries and avoids coupling Ratatui to process pipes.

## 5. Checks

### Executed here

| Command | Status | Result / reason |
|---|---|---|
| `python3 scripts/verify-static.py` | **passed** | **33 passed, 0 failed**. Covers TOML/workflow parsing, queue/ring bounds, no placeholder/shell-string regressions, sing-box resolver invariants, cyclic navigation, runtime-log bridge, terminal-safe tracing, Applied+Observed UI truth, native system-proxy observation, header palette, one-row logs, EventHub sequence ownership, recovery separation, gross Rust delimiter scan and DB/100k summary invariants. |
| 100k compact SQLite summary inside verifier | **passed / informational** | ~0.22 s in this artifact container on final passes; not a release performance acceptance benchmark. |
| `python3 -m py_compile scripts/verify-static.py` | **passed** | Verifier Python syntax valid; generated `__pycache__` removed. |
| generated/cache/log hygiene scan | **passed** | No `target`, `build`, `dist`, `node_modules`, `__pycache__`, `*.pyc` or `*.log` payload present in work tree. |
| `unzip -t /mnt/data/nekotui-rs-iteration-5-result.zip` | **passed after packaging** | ZIP integrity verified. |

### Native Rust / sing-box / macOS checks

The artifact environment reports `cargo`, `rustc`, `rustfmt`, `just`, and `sing-box` as **NOT FOUND**.

| Command | Status | Reason |
|---|---|---|
| `cargo fmt --all -- --check` | **not-run** | Cargo/rustfmt unavailable. |
| `cargo check --workspace --all-targets --locked` | **not-run** | Cargo/rustc unavailable. |
| `cargo test --workspace --locked` | **not-run** | Cargo/rustc unavailable. |
| `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings` | **not-run** | Cargo/Clippy unavailable. |
| `RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked` | **not-run** | Cargo/rustc unavailable. |
| generated config `sing-box check` | **not-run** | sing-box executable unavailable. |
| interactive Ratatui visual smoke | **not-run** | Product cannot be built/run in this environment. |
| real SOCKS/TUN/system-proxy rollback smoke on macOS | **not-run** | Requires macOS native APIs, elevation and built product. |

## 6. Exact build / test / run commands

From repository root on the macOS developer machine:

```sh
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo test --workspace --locked
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked
python3 scripts/verify-static.py
```

Repository-native task wrapper, if installed:

```sh
just test
just verify-fast
just run-embedded
```

If `j` is your local alias for `just`, the field path remains:

```sh
j test
j run
```

Daemon/remote parity when needed:

```sh
just run-daemon
# second terminal
just run-remote
```

## 7. Manual verification for iteration 5

1. **Cold embedded start with remembered selection:** previously selected row may show `+`, but there must be no `*`/`-`, header must remain gray, and it should say `SERVER SELECTED  runtime off`. No SOCKS process should be spawned merely because Desired state existed in the previous session.
2. **Primary connect:** press `Enter` on the selected server. Only after the Primary slot is Observed `ready=true` should `*` appear and the header become green. The displayed endpoint must be the actual applied local SOCKS listener.
3. **System proxy:** press `o`. Header may become blue only after Primary is live and OS proxy application succeeds. Change the OS SOCKS setting externally and refresh/status-cycle the UI; status must become externally modified rather than remaining blue from the journal.
4. **TUN:** press `t`. Header may become red only when Primary is still effective and the TUN slot is Observed ready. Priority is red over blue/green.
5. **Crash truth:** with system proxy enabled, kill the managed Primary sing-box externally. Active markers/header must drop out of live state; dependent runtime cleanup/system-proxy rollback should occur instead of leaving a remembered active presentation.
6. **Event log:** focus it with `Tab`, generate noisy sing-box traffic and confirm no raw `tracing` wrapper records paint over the terminal. Each event must consume one row. Scroll upward: title becomes `PAUSED`, new lines increase `+N`, viewport stays on the same history, `End` resumes follow.
7. **ANSI regression:** runtime lines containing sing-box colors should display plain/severity-styled text without `\\x1b[36m`, `[0m`, duplicate timestamps or `[stderr]` fragments.

## 8. Known limitations

- Native build/test/fmt/Clippy remains required on the developer machine because no Rust toolchain exists in the artifact environment.
- File log rotation currently happens at application start and uses a synchronous `Mutex<File>` writer. Handbook §16.2 ultimately calls for continuous **non-blocking** rotation with dropped-debug diagnostics; this remains a follow-up and is not hidden behind a claim of completion.
- Event-log `HH:MM:SS` formatting currently derives from epoch-day milliseconds without a timezone dependency, so it is UTC-like rather than guaranteed local wall-clock time. The important corruption/prefix issue is fixed; local-time parity remains a small visual follow-up.
- Runtime process adoption across interactive restarts is not implemented. Embedded mode intentionally stops/clears stale desired state instead of claiming a connection it has not re-observed. A future identity-verified adoption flow must populate Observed truth before active presentation.
- Existing larger handbook follow-ups remain: coordinated internal bridge/controller collision shifting, batched high-volume test result publication, ADR-0011 rule-set lifecycle, remaining native platform/release hardening.

## 9. What matters for the next iteration

1. Run the native macOS chain above first; any compile/Clippy issue from this source must be fixed before widening scope.
2. Field-verify the four header states in order: gray idle/selected → green SOCKS → blue system proxy → red TUN, including external Primary kill and external proxy modification.
3. Stress the event pane with real sing-box traffic; if a malformed row remains, preserve one raw line from `nekotui.log` and the corresponding public line so the sanitizer boundary can be compared exactly.
4. Once native/runtime truth is green, the next high-value performance/runtime batch is coordinated internal port collision shifting plus batched mass-test result publication for huge catalogs.
