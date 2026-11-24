# ADR-0166 — a start restores what the daemon last saw, from its own snapshot, through the `f` transaction

**Status:** Accepted (iteration 63).
**Date:** 2026-10-24
**Related:** `ADR-0140`/`ADR-0141`/`ADR-0142` (the snapshot layer), `ADR-0163` (the windowless daemon
and its session-end exit), `ADR-0150` (the carrier may be started, and only from paths that start an
exit), `ADR-0044` (arming starts nothing), `ADR-0068` (the resolver guard's boot pass),
`docs/working/nekotui-rs-iteration-63-working.md` §1–§5.

---

## Context

**The question.** Does the product come back after a restart? The maintainer's answer was "unknown,
and probably not": autostart was never tested, and the manual launch was known to work (macOS and
Windows) — so the risk of "fixing" it was breaking a thing that works.

**What the code actually did.** One recovery existed: `AppService::new`, in daemon mode only,
re-applied `runtime_state.desired` — the tunnel plan. Nothing else came back:

| What was live | Restored before iteration 63 |
| --- | --- |
| Primary/AUX tunnels | yes, daemon mode only, from the persisted plan |
| chain session | no |
| zapret exits (containers) | **no** |
| the AdGuard Home resolver | **no** — and the guard's own comment promised a "later tick" that did not exist |
| WARP/zapret virtual group visibility | derived in the interface from the exits, so it followed the exits |
| the container runtime itself | nothing asked it to start |

So a reboot brought back a tunnel, or nothing, depending on which half the user relied on, and a
zapret or AdGuard user got an empty screen that looked like a bug in the exit.

**The constraint that shaped every decision below.** A graceful stop ends with an empty runtime. On
macOS and Linux the shutdown is a SIGTERM into `stop_runtime`, so a naive "record what is live" would
write "nothing was connected" on every reboot; on Windows the windowless daemon skips that teardown
(`ADR-0163`), so it would not. One product, two behaviours, for a reason nobody chose.

## Decision

**1. Two snapshots, two tables, and they never meet.**

`F`/`f` hold a **decision** — "this is the state I want to come back to". The daemon now writes an
**observation** — "this is what was running a moment ago". They are stored in different rows
(`runtime_layer`, schema 20; `runtime_layer_auto`, schema 21), written by different code, and neither
writer can reach the other's table. `the_manual_snapshot_and_the_observation_never_overwrite_each_other`
is the test that keeps it true.

A second *row* in the existing table was rejected: the singleton is enforced by
`CHECK (id = 1)`, so widening it means rebuilding the table — and a rebuild restates the schema in
full, which is how a column is silently dropped from the one snapshot the user asked for by hand.

**2. The observation is taken by the daemon, on change, debounced.**

`neko-control/src/auto_layer.rs` spawns one task in daemon mode. It captures 1.5 s after a runtime or
zapret change settles (a connect emits several intermediate snapshots, and the row must describe a
state, not a transition), with a 60 s heartbeat only while the last observation had exits. Nothing is
captured while the layer gate is held, while a teardown is in progress
(`auto_capture_suspended`), or when the state is unchanged (`same_state`, which normalises the clock).

**An empty reading removes the row; it is never written as an observation.** "Nothing is running" is
said by the row's absence, and an empty row would make the next start open a restore transaction to
bring back nothing. The removal waits until the run has observed *something*, because before that an
empty runtime is ambiguous: it is what a cold `colima start` looks like for tens of seconds, and what a
restore that has not run yet looks like — deleting on the first reading would erase the very state the
start is about to read, and a restore that failed would lose the user's intent for every boot after it.
A deliberate stop does not depend on this rule: `stop_runtime` removes the row outright, because the
process may exit before a capture ever runs.

**3. One restore mechanism: the start runs the same transaction `f` runs.**

`restore_auto_layer()` loads the auto row and calls the same `begin_restore`/`run_restore`
(`T0`…`T11`) as the manual restore, so the order — chain session, sidecar, apply, exits, proxy,
arming — is the order `f` already proved, with its rollback and its `LayerPartial`. `capture_layer`
and the observation now share one builder (`build_layer`), because two writers that disagree about
what a state *is* would produce a snapshot that cannot be restored.

The previous second copy — `apply_runtime(desired)` — survives only as the fallback for a machine with
**no** auto row (an upgrade), and it is what every earlier build did.

**The restore is the daemon's, and only the daemon's.** `spawn_startup_restore` returns unless the
mode is `Daemon`, for the same reason `spawn_auto_capture` does: the row is the daemon's observation,
and an embedded runtime dies with its process (`ADR-0163`), so restoring there would claim a
continuity the product does not have — from a state an embedded start is not the continuation of. It
is also the behaviour that already existed: the pre-iteration-63 replay was `mode == Daemon` only, and
embedded startup clears the persisted plan on purpose. So `NEKOTUI_RESTORE` is read by both binaries
and acted on by **one**: the interface carries the value to the install (`d`), and the daemon — the
process the registration starts at the next login — restores. A packaged run with the variable set
restores nothing by itself, which is why the recipe that sets it is named for the daemon
(`just run-package-dar`) and not for the run.

**4. The start waits, with backoff, and never panics.**

The restore is spawned, never awaited in `new`, so the interface opens while it happens. Before the
transaction opens, the container half waits for the carrier on `[0, 5, 15, 30, 45] s`; the resolver
re-arm polls on `[0, 15, 30, 45, 60, 90] s`. Each stage reports at most one line, and "could not" is a
sentence the user can act on, not an event storm. The carrier wake happens **before** the transaction,
never inside it — the rule `ADR-0150` exists for.

**The resolver needed a second entry point, not just the guard.** `guard` can restart a container that
exists and is stopped (`§D8`) and re-point a machine whose container is already serving, but a container
that is **absent** — which is what a reboot leaves — is created only by the `enable` transaction. The
start therefore does both, per attempt and in that order: `guard_once`, then `enable_quiet` (the same
transaction as the `e` key, with `Prompt::Never` because a daemon that has just come up has nobody to
ask). This is the "later tick" the guard's own comment had been promising since `ADR-0068`; it did not
exist, and polling the guard alone would have restored nothing on a machine whose container the runtime
did not bring back.

**5. The policy is three-valued, and it is stored in the configuration, not in the registration.**

`NEKOTUI_RESTORE` = `off` | `containers` | `full` (`neko_domain::RestoreOnStart`). It is resolved once
in `AppConfig::load_or_create`, and the **install** path (`d`, and the `b` switch that installs the
same registration) writes it back with `persist_restore_on_start`. That is why a later launch without
the variable still restores: the answer given at `d` outlives the shell that gave it.

The three platforms express "environment for a background unit" in three incompatible ways — a plist
dictionary, a unit `Environment=`, and on Windows **not at all** (a Task Scheduler action carries no
environment). A policy written into three registrations would be three sources of truth, and the
platform that cannot hold it would silently disagree with the other two. One field in one
configuration file is read by whichever process ends up owning the runtime.

**6. A stop that is a handoff is not a stop.**

`stop_runtime()` is the user's stop (`Reset runtime`, `QuitRuntime`): it clears the observation,
because "nothing is connected" is then the truth. `stop_runtime_for_handoff()` — the `b` switch and
the daemon's graceful shutdown — suspends the capture and **keeps** the row, because the tunnel is
about to be re-applied by the other owner and the next start must still know about it. The API bit is
`POST /v1/runtime/stop?handoff=true`, and an absent parameter is the user's stop: a default of `true`
would make every existing client silently preserve a runtime the user just asked to stop.

## Consequences

* A machine that rebooted comes back with the exits, the resolver, the tunnels and the chain session it
  had, in that order, without the user opening the interface.
* The default is `off`, and that is what a configuration nobody configured records: a run that says
  nothing restores nothing (`the_default_configuration_restores_nothing` pins both the field and the
  file's spelling of it).
* `just run-package-dar` is the launch recipe that carries `full` (or `containers`), and it restores
  nothing by itself — the install (`d`) records the policy and the daemon acts on it. That is one
  explanation in three places a user actually reads (`docs/release.md`, the recipe's comment, and
  `scripts/run-package.sh`), because the name says "daemon" while the keystroke that matters is
  elsewhere.
* `containers` restores the exits and the resolver and **never touches the runtime** — no apply, no
  `clear_runtime_desired`, no system proxy. That is what the policy promises.
* A failed restore does not erase the observation: the empty-reading rule keeps the row, so the next
  boot tries again instead of silently forgetting.
* **Amended by `ADR-0249` (iteration 96):** a boot restore whose chain **carrier** (the Primary) cannot
  be started applies nothing and keeps the row, and the daemon retries it lazily with backoff while the
  network is unavailable. Before that, the transaction dropped the failed Primary, forced `chain = off`
  and applied the AUX channels directly — a topology the user never asked for.
* The Windows path is the same code, and that is the point of decision 5; it is compiled and
  one-path, but it was **not** live-tested here (the working doc says so in §7).
* `CURRENT_SCHEMA_VERSION` moves to 21 and the verifier's pin is repointed, not removed.
* The verifier's carrier invariant grows `auto_layer.rs` — and gains a second assertion that
  `layer.rs`, which holds the transaction, never names a carrier wake.
