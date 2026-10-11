# ADR-0140 — the snapshot layer: one table, one gate, one transaction, and the shape of a slot

**Status:** Accepted (iteration 51).
**Date:** 2026-10-11
**Numbering:** the chain handbook reserved ADR-0124…0133; this is the sixth follow-up record after them
(`ADR-0136`…`ADR-0139`) and takes the next free number.
**Introduced by:** `nekotui-snapshot-handbook-v1.md` — the whole feature. The handbook is the
specification and this record does not restate it: what follows are the decisions the handbook left to
the implementation, plus the four points where its own text was ambiguous enough that the choice has to
be written down.
**Companion:** `ADR-0141` records the six places this iteration deviates from the handbook, and why.

---

## Context

The maintainer asked for one key that saves the whole runtime state and another that restores it as a
single transaction, and supplied two documents: a research supplement and a handbook that declares
itself the single source of decisions for the feature. The handbook fixes the data shape, the check
order, the transaction's phases and the interface; §17 fixes the PR order and §16 the test names.

What it does not fix — and what this record does — is everything that only becomes visible when the
policy meets the code: where the gate lives, what a slot is measured from, what the interface is
allowed to say when the row cannot be read, and which of the two halves of a chain layer survives a
closed gate.

## Decision 1 — the layer is its own table, and its row carries the two facts the read needs first

`runtime_layer` is a singleton (`CHECK (id = 1)`) holding `schema_version`, `saved_at_ms` and a JSON
payload, and it is **not** `runtime_state.desired_json` and **not** a config backup. The intent row is
the *live* plan, rewritten by every apply; the layer is a *saved* state that must not move when the plan
does. A config backup carries secrets and is meant to move between installations; the layer carries none
and is local.

`schema_version` and `saved_at_ms` are duplicated between their columns and the payload **on purpose**:
the read decides on the columns, so a row written by a newer build is refused without this build ever
parsing a payload it may not understand. That is the only thing that makes a forward schema change safe
for a format whose shape may change, and it is why `0020` must stay additive — `migrations.rs` does not
refuse a newer schema, it returns early, so an older binary will open this database.

## Decision 2 — a slot is an offset from the **base**, never from the Primary

A slot is the AUX number 1…15 and a pinned port is `base + slot`. The handbook states it and this
records why it matters: the pinned keys `shift+<n>` set `base + n`, and the base moves
(`NEKOTUI_BASE_PORT`). An offset from the Primary's port would break every pinned key the day the base
changed, and would silently do so — the ports would still be numbers, just not the ones the keys name.
The layer therefore records `saved_base_port`, and a restore resolves a slot against the base in force
at that moment.

## Decision 3 — one gate, and the mutators **check** it while the transaction **holds** it

`Inner.layer_gate` is one `tokio::sync::Mutex<()>` per process. A capture holds it for its whole call
(including the synchronous part), a restore holds it from `T0` to the end of the task, and every public
runtime mutator calls `ensure_runtime_free()`, which **tries** the lock and releases it immediately.

Three consequences are load-bearing:

* the check is `try_lock`, never `lock().await` — a lock awaited from an HTTP handler or from the render
  thread is the freeze this product spent three iterations removing;
* a mutator that checked and *held* would deadlock the restore against itself, which is why the
  transaction calls the internal paths (`§11.3`) and never a public mutator (`F-04`);
* the refusal is `RuntimeBusy` with `retryable: true`, so a caller that retried has a reason to.

`ensure_runtime_free()` sits at the **top** of each mutator, before any side effect. The list is the
handbook's `G-2` list; the one name in it that does not exist is `zapret_teardown` — there is no such
method in this tree, and the closest thing (`stop_runtime`) is already on the list.

## Decision 4 — the fact factory is one function, and the policy stays pure

`plan_restore` is a pure function of a layer, a `RestoreFacts` and two capability flags. Every
machine-dependent question it asks — does the profile exist, is the node still in the catalogue, can it
go through a chain, is the port free, is TUN authorized, is the proxy ours — is answered by
`AppService::restore_facts` and nowhere else. That is what makes every row of the handbook's check
table an assertion over values: the 25 domain tests construct a layer and a fact set and read the
verdict, with no runtime, no database, no container engine and no machine.

The chain question is asked the way `chain_preflight` asks it — each member against the Primary's
protocol, through the one `chain_support` table (`R12`) — so the pre-flight and the restore cannot
disagree about which node may sit behind a chain.

## Decision 5 — the chain gate is closed, fail-closed, and the code that opens it is written and tested

`RESTORE_CAPS` is `{ chain_restore: false, tun_with_chain: false }`. Both halves of the open path are
implemented and exercised by tests that pass the capabilities **explicitly**, so the day `F2`/`S-R12`
and `S-TUN` close is a one-line change with a test that already covers the other side.

With the gate closed, a layer that asked for the chain has **every** AUX skipped rather than raised
directly (`F-01`). That is the whole point of the gate: the user turned the mode on to keep their AUX
nodes off the direct path, and raising them directly is the one outcome the mode exists to prevent.
The Primary is still raised — the machine stays usable — and the zapret exits go up directly, because
the raw tier never runs through a chain anyway (`CD-13`, `M-6`).

`ChainOutcome::NotRestored` is deliberately not `Off`: the user chose the mode, and a report that said
"off" would be claiming a state they did not choose. It reads as "waiting for verification" and does not
change the key that turns the mode on.

## Decision 6 — a refusal is a sentence, and the interface and the daemon say the same one

`RestoreRefusal` is a `neko-domain` type, and both surfaces render it: the daemon puts
`neko_control::layer::refusal_text` into the error's `detail`, and the interface composes its own from
the same enum in `neko-tui::layer_view`. Two spellings of one sentence would be one too many, but the
alternative — sending prose over the wire — would make the modal's text depend on the daemon's build.
The DTO is the shared source; the sentences are written twice, from it, and the TUI's copy is asserted
by its own tests.

## Decision 7 — the restore answers with an operation, and the interface reads the outcome from the error

`POST /v1/layer/restore` returns the `OperationSnapshot` immediately; the transaction runs off the
request. A restore can take tens of seconds with WARP nodes, and the handbook's `O-12` forbids a
timeout of its own — the coordinator serialises and bounds its own work. The progress and the outcome
arrive as the existing `OperationProgress` / `OperationFinished` events; **no new `Event` variant** is
added.

The outcome is carried by the error, not the state: a partial restore is `Finished` **with** a
`LayerPartial` error, and the footer's severity rule (`§13.7`) reads `error.is_some()` before it reads
the state. The rule is written generally rather than scoped to `LayerRestore` — no existing path sends
`Finished` with an error, so the broader rule changes nothing for them and cannot be forgotten by the
next operation that needs it.

## Decision 8 — the cancel boundary is a stage, not a flag

`layer_stage` is an `AtomicU8` over `Done | Planning | Stopping | Applying`. Up to `T5` a restore has
only stopped things it can put back, so a cancel is honoured and the stopped exits are raised again
(`RB-Z`); from `T6` the coordinator owns an apply, so a cancel answers `RuntimeBusy` with the
instruction to wait. A single `bool` would answer "is a restore running" and force the cancel path to
re-derive the boundary — which is exactly the rule (`§9.2a`) that must not live in two places.

The stage is not on the wire, and that is deliberate: the interface's `Esc` asks the daemon to cancel
and reports the refusal it gets, so the boundary has one owner rather than two.

## Decision 9 — the restore hint is a pinned button, and the marker is a sign

The second line's hints became `BarHint { key, label, pinned }`, and the collapse loop drops the last
**unpinned** hint. The restore hint is pinned and sits between `R` and `?`, so a narrow terminal loses
`help` before it loses the button — and if even the pinned hint cannot share the width with the
left-hand state, it is not printed at all, because the state is authoritative and a truncated group name
is a worse lie than a missing key.

When a snapshot is saved the label gains `●` **and** the chip takes the active-control style. The
marker is what makes the state readable without colour (`ADR-0037`); the style is what makes it read at
a glance. Neither is the only signal.

## Decision 10 — the capture has no operation, and its one budget is a refusal

`F` is a synchronous call answering with a summary. It is short — a runtime snapshot, a name read, a
catalogue read — except for the container tier, which is read under a **ten-second** budget. An expiry
is `Timeout` and the layer is **not** written: a runtime that did not answer is a fact this capture does
not have, and saving a layer that silently dropped every exit would lose the user's zapret channels to a
slow `docker ps`. A machine with no container runtime is the opposite case and not an error: it has no
exits, and the layer is saved without them.

## Consequences

* `neko-store` gains a fifth singleton table and four `DbHandle` methods; `DB_QUEUE_CAPACITY` is
  unchanged, and a layer operation makes at most three calls.
* `neko-platform` gains `port_is_free` and `tun_ready`; no other crate grows a per-OS branch.
* `neko-api`'s minor version is 2 and it declares the `layer` capability, which is what an interface
  reads before it shows the button (`§10.3`).
* `neko-tui` gains two keys, four modals, one view-model module and one pending slot. The layer's
  state is a `LayerSummary` on `UiState`, filled from the bootstrap and by every capture.
* The gate is process-wide and checked by twenty mutators. That is the cost of the barrier; the
  alternative the handbook rejected is a feature flag, which would have to be declared by eight crates.
