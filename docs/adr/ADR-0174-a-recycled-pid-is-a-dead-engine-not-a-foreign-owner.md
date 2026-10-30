# ADR-0174 — a recycled pid is a dead engine, not a foreign owner

**Status:** Accepted (reported on a real Windows machine, after a power cut).
**Date:** 2026-10-30
**Related:** `ADR-0162` (the same defect shape, fixed once already on the Windows kill arm),
`ADR-0009` (the TUN plane is stopped by asking, never by holding a handle), `ADR-0014` (a TUN session
is authorized before it is started).

---

## Context

The report, verbatim from the launch script `dist/windows-amd64/start_nekotui.cmd`:

```
Error: runtime journal PID 5008 for Primary was reused by a foreign process
```

The machine had lost power while NekoTUI was running. The power came back, and from then on the
application could not start at all — no interface, no daemon, the same sentence every time.

**1. What the journal says.** When a slot starts, the supervisor writes a durable row: the slot, the
generation, the plan hash, the **pid**, the process-start identity (`start:<seconds>` on Windows), the
generated config path under `runtime_dir`, and whether the engine is elevated. The row is the only
durable statement that a datapath was live when the backend died.

**2. What the power cut did.** The process died without running any shutdown, so the row survived with
`socks-primary` recorded at pid 5008. After the reboot Windows handed the number 5008 to an unrelated
process — recycling a pid is the first thing an operating system does with a freed number.

**3. Why that stopped the application.** `neko-runtime::recovery::recover_runtime_journal` asked
`ProcessIdentity::inspect(5008)`, got a live process with a *different* creation time, and returned
`RuntimeForeign`:

```rust
Some(process) if process.start_id != expected_start => {
    return Err(PublicError::new(ErrorCode::RuntimeForeign, format!(
        "runtime journal PID {pid} for {:?} was reused by a foreign process", record.slot)));
}
```

`nekotui`'s `embedded()` propagates it, so the failure happens **before** `AppService`, the TUI and
every surface a person could use to repair the machine. And `recover_before_runtime_start` clears the
journal only **after** a successful recovery:

```rust
let report = recover_runtime_journal(paths, &records).await?;
db.clear_runtime_journal().await?;
```

so the row was still there on the next start, and the next, and the next. One recycled number bricked
the installation until somebody edited SQLite by hand.

**4. The defect is not the comparison.** Refusing to signal a process whose identity does not match is
the safest line in this file and it stays exactly as it is. The defect is that **two different
questions shared one answer**:

| Question | Who may answer yes | Answer before |
| --- | --- | --- |
| May this process be signalled? | only the process whose identity matches the recorded one | correct, and unchanged |
| May the next start proceed? | always — a person must be able to open the interface | **bound to the first** |

A recycled pid is not evidence of a foreign owner; it is the *strongest possible evidence that our
engine exited*, and simultaneously the case where a kill is most forbidden. Written as a dead end, the
cautious answer became the failure mode it was meant to prevent. `ADR-0162` removed the same shape
once, from the Windows `stop_exact_process` arm, which had no termination path at all; this is the
other half of the same dead end and it lives in the caller.

## Decision

**1. A journalled pid has three answers, and only one of them authorizes a signal.**

```rust
enum JournalledProcess { Owned, Reused, Unverifiable }
```

`journalled_process()` is the one place that reads them: equal `start_id` → `Owned`; different and the
observed identity is a **real creation time** → `Reused`; different because the platform returned its
`pid:<n>` placeholder → `Unverifiable`. `ProcessInstance::identity_is_verifiable()` owns the third
distinction (`UNVERIFIABLE_START_PREFIX`), because the placeholder's meaning is a platform fact and
comparing identities is the whole safety rule of the kill path.

**2. `Reused` is a recovery, not a refusal.** The row is retired, the recorded config (if it is inside
this installation's runtime root) is deleted, `already_gone` is counted, and the report carries one
sentence naming the pid, the recorded identity, the observed one and the fact that nothing was
signalled. No process is touched.

**3. `Unverifiable` is a quarantine, not a refusal either.** Windows reports `pid:<n>` for a process
whose creation time this user may not read — typically an engine the TUN helper started elevated. That
is *"I cannot tell"*: the process is **left running** and the row is retired. If it really is a live
engine it keeps its ports, and the next start reports the holder (`runtime_port_holder`) when it cannot
bind. A refusal to kill is a safe outcome; a refusal to start is a dead end.

**4. Everything recovery cannot decide is quarantined the same way, and startup proceeds.**

| Situation | Process | Row | Why |
| --- | --- | --- | --- |
| pid gone | — | retired | the ordinary result of a crash |
| pid recycled | untouched | retired | proof the recorded engine exited |
| creation time unreadable | untouched | retired | no proof either way; killing is the unsafe half |
| row has no `process_start_id` | untouched | retired | a pid alone is not a name |
| the platform's query itself failed | untouched | retired | an error is not proof of death |
| verified engine could not be stopped | untouched | retired | elevated engine, or it ignored the terminator |
| config path outside the runtime root | may still be stopped by identity | retired | the **path** authorizes a delete, not a kill |

**5. The config path and the process are two permissions.** `owned_runtime_path()` decides whether a
file may be removed; the identity decides whether a process may be signalled. A row written under an
older `NEKOTUI_HOME` names a live engine of ours and a file outside this root — it used to fail startup
for the same reason, and now it is stopped by identity and its file is left alone.

**6. Recovery's remaining error path is not about a row.** A filesystem refusal to remove a stale file
is a warning, and the only `Err` left is the raw tier's control-protocol arm (`cfg`-disabled on this
tree). `RuntimeRecoveryReport` gains `already_gone` and `quarantined`, and its `warnings` — written
since the beginning and read by nobody — are now logged one line each by `nekotui` and `nekotuid`,
because after this change the log is the only place a declined row is recorded.

## Consequences

* **A stale journal row can never block startup again**, on any platform, for any of the seven
  situations above. The report row for PID 5008 reads `now names a different process … nothing was
  signalled`, and the interface opens.
* **Nothing in the kill path got more permissive.** Every signal still requires an exact identity
  match, re-checked immediately before the kill on Windows.
* **The residue is honest.** A quarantined engine that really is alive keeps its ports; the start then
  fails at the port with the holder named, which is a state a person can act on — unlike a start that
  cannot happen.
* **Evidence moves from the database to the log.** The JSONL rows are retired on every path now, so a
  row recovery declined is recorded in `logs/*` with its pid. The TUI's event log is not used: recovery
  runs before `AppService` exists.
* **`start_nekotui.cmd` is unchanged.** It is three things and nothing else by its own contract
  (`ADR-0168`); the defect was in the binary it launches, and a `pause` on a non-zero exit would have
  made an invisible failure readable instead of making it not happen.
* **Measured**: `cargo test -p neko-runtime --lib --locked recovery` — 7 passed, including the reported
  case, whose "foreign process" is the test binary's own pid with a wrong recorded identity; the test
  passing is the proof the holder was not signalled. `cargo test -p neko-platform --lib identity` — 3
  passed. `cargo check --workspace --all-targets --locked` clean; `verify-static.py` 238 / 0 / 1 (the
  known hygiene warning). `crates/neko-control/tests/recovery_slice.rs` adds the same case at the
  control seam where the brick happened: 2 passed, and it also asserts the row is **gone** afterwards —
  the half that made the original failure permanent.

## Alternatives rejected

* **Kill whatever holds the pid.** Ends an unrelated process and violates the rule the whole file
  exists to keep; the one case where it would "work" is also the case where the engine is already gone.
* **Delete the journal row on any error.** Loses the evidence *and* answers the wrong question: it
  would also discard rows whose engine is live and verified, which must be stopped.
* **A `--force-clear-journal` flag or a `nekotui recovery` subcommand.** An escape hatch a person must
  know about and remember, instead of the code being right; the reported machine had no way to know
  the row was the obstacle.
* **Retry recovery in-process.** There is nothing to retry: the verdict is a fact about a process the
  platform already answered for.
* **`pause` in the launcher.** See above — it treats the symptom (a window that closes), not the cause.

## Files

| File | Change |
| --- | --- |
| `crates/neko-platform/src/identity.rs` | `UNVERIFIABLE_START_PREFIX`, `ProcessInstance::identity_is_verifiable()`, Windows placeholder built from the constant, one test |
| `crates/neko-runtime/src/recovery.rs` | `JournalledProcess` + `journalled_process()`, `already_gone`/`quarantined`/`warnings` on the report, `defer`/`quarantine`/`reap_config`, `owned_runtime_path()` replaces `ensure_owned_runtime_path()`, five tests |
| `bins/nekotui/src/main.rs` | every `recovery.warnings` line logged before the TUI starts |
| `bins/nekotuid/src/lib.rs` | the same on the daemon's start path |
| `crates/neko-control/tests/recovery_slice.rs` | **new** — the reported failure at the control seam: a recycled pid does not block the start, is never signalled, and the row does not survive it |
