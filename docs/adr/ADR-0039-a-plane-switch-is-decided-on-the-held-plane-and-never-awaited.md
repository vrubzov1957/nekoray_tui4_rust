# ADR-0039: A plane switch is decided on the *held* plane, confirmed by the user, and never awaited on the render thread

Status: Accepted
Date: 2026-09-28

Amends: ADR-0034 decision 2 (the confirmed switch — its trigger was narrower than the rule it
implements, so the modal was absent in exactly the window it exists for)
Extends: ADR-0037 decision 3 (one reader of the raw tier's state; here the *width* of that reader
becomes explicit), ADR-0035 decision 2 (the "live is the engine, not the cache" rule)

## Context

A session against the built TUI produced three reports. Two of them are the same defect seen from
two ends, and the third is a consequence of how the first two were implemented.

1. «при переключении на группу пишет 1/75, хотя реальных групп 74 и пишется 1/74» — the group bar
   numbered the virtual `Zapret` entry as if it were a position in `groups`.
2. «при включении/отключении движка zapret, включении/отключении стратегии лаги интерфейса
   существенные … нужно чтобы интерфейс не блокировался» — the interface froze for the whole of a
   plane transition.
3. «во время включения tun … кнопка сиреневая и виртуальная группа отключается, но когда жмём `z`
   то только тогда написано отключено … модалка уже есть но не тогда когда надо появляется, так как
   состояние неверно система отслеживает. Без модалки строго не должно переключаться с zapret на
   tun и наоборот» — the confirmation modal did not appear when it should have.

### The defect behind report 3

ADR-0034 decision 2 already decided that the TUN ⇄ raw-tier exchange is an explicit, confirmed
switch, and it named the property that makes the modal trustworthy:

> The TUI's plane toggle and the backend's refusal now agree about what "live" means, which is the
> property that makes the modal trustworthy: the modal appears exactly when the backend would have
> refused.

**That property did not hold in the code.** The two sides asked different questions:

| Side | Predicate | Width |
|---|---|---|
| Backend refusal (`coordinator.rs`) | `tun.is_some()` / `raw_tier_is_live()` — the coordinator's *held* slot, or the daemon's own status | a plane that is starting, stopping or degraded is **held** |
| TUI modal trigger (`app.rs`) | `UiState::tun_active()` / `zapret_active()` — built on `runtime_slot_ready()` | requires an **observed-ready** slot, and `tun_active()` additionally requires a ready *primary connection* |

`runtime_slot_ready` is `applied == Running && observed.ready`. The health observation arrives on a
tick, so between a plane's apply and its first observation — and again on the way down — the TUI
reported "not live" while the backend would have refused. That window is not an edge case: it is
precisely the interval in which the user, seeing the button change, presses the other key. The
modal was therefore skipped exactly where ADR-0034 requires it, and what the user got instead was a
backend refusal (`ZapretMutualExclusionTun`) or a no-op — which is the "state is tracked
incorrectly" the report names. The `z`-off-then-on and the header/group disagreement in the same
report are further faces of the same divergence: three readers of one fact, updated at three
different moments.

## Decision 1 — the exclusion is decided on the **held** plane, and that predicate is named

Two predicates are added next to the two that paint the header, and the exclusion uses only these:

```rust
fn tun_plane_held(&self) -> bool     // applied.slots.tun == Running || desired.tun_enabled
fn zapret_plane_held(&self) -> bool  // applied.slots.zapret == Running || Starting | Running | Stopping
```

Three properties are deliberate:

* **Wider than the header's predicates, and that is the point.** `tun_active()`/`zapret_active()`
  answer "is this plane steering *this session's* traffic", which is what the header paints and what
  a ready primary connection is needed for. The exclusion asks which plane has the packet path, and
  a plane between two states still has it.
* **Narrower than "the engine exists".** `Idle` and `Failed` do not hold the path, so they do not
  raise the modal. The question is not whether a binary is installed.
* **`desired` is consulted for TUN** because the toggle flips the request before any apply reports
  back; reading only `applied` would call a just-requested TUN "off" for the whole round trip.

The two predicates are used at every entry point — `Action::Tun`, `Action::Zapret`, `Enter` in the
`Zapret` view — and the confirm handler re-decides from them, so the modal's trigger and the
backend's refusal are finally the same question. The engine's own snapshot is re-read immediately
before the decision (`refresh_zapret_engine`), because it is the only reader that survives a process
boundary and the decision is about the machine.

## Decision 2 — the exchange stays confirmed, and a *flip* is not the same as a *stop*

ADR-0034 decision 2 stands unchanged in its conclusion: no zapret ↔ TUN switch happens without the
user confirming it, `Esc` leaves both planes exactly as they were, and the backend keeps refusing
coexistence as defence in depth. What this ADR fixes is the trigger, not the rule.

One consequence of the client's shape is recorded rather than left implicit. `Client` offers
`toggle_tun`, not `set_tun(bool)`, so "stop TUN" and "flip TUN" are the same call **only while TUN
is wanted**. A TUN that is already going down (`applied` running, `desired` off) still holds the
path — so it still blocks the raw tier — but flipping it would bring it back *up*. The confirmed
exchange therefore carries whether the TUN side still has to be stopped, decided once by the caller
from the state it raised the modal on, instead of re-deriving it inside the task.

## Decision 3 — a plane transition runs on the runtime; the render thread only polls it

Bringing the raw tier up spawns a privileged process and waits for its control socket; taking it
down signals a rooted daemon and reaps it; a TUN flip is a privileged sidecar. All of it used to run
through `rt.block_on` **inside the event loop**, so input and repaint stopped for the duration —
report 2.

A transition is now a spawned task behind a polled handle, in the idiom the import preview already
established:

```rust
rt.spawn(async move { run_plane_intent(&client, intent).await })   // PlaneIntent → PlaneOutcome
```

and the loop collects it with `is_finished()` + `rt.block_on(finished_handle)` — which returns at
once. The two pending slots (import, plane) live in one `PendingWork`, and **nothing is awaited on
the render thread on this path at all**: the catalog re-read that `enable`/`disable` require
(ADR-0037 decision 3) happens *inside* the task, so the render thread does no I/O either.

Two supporting rules:

* **The result is applied in one place.** `apply_pending_plane` writes the engine snapshot, the
  runtime snapshot and the catalog from the one outcome, so a transition cannot leave the `z`
  control, the header, the virtual group's presence and the strategy rows disagreeing about what
  happened. Convergence is the property report 3 was really about.
* **A second plane control is refused while one is in flight, and the refusal is announced.** The
  controls are *flips*: `toggle_tun` inverts the current request, so a second press issued before
  the first landed would be applied against the pre-transition state and cancel it out. This is a
  correctness requirement, not politeness.

The transition's intermediate state — neither plane up — is not a state the user asked for, so the
two-step exchanges run as one task rather than as two visible operations.

## Decision 4 — the virtual entry is named in the bar, not numbered

The group bar's `i/n` counted the virtual entry as position 1 of 75 on a machine with 74 real
groups. 75 is a number no `[`/`]` walk reaches, because the last real group is `74/74` — so the bar
contradicted the navigation it was describing.

The virtual entry is not a position in `groups` (ADR-0036's own rule), so it does not get one: the
bar reads `G:Zapret  Z/74 · …`, where `Z` names the entry and the denominator stays the count the
walk actually visits. The entry remains *in* the order — only the counter stops numbering it, and a
test pins both halves so the denominator cannot later hide a real entry.

## Consequences

* The modal now appears whenever the backend would refuse, which is the property ADR-0034 asserted
  and this ADR delivers. The user's rule — no switch without confirmation — holds in both
  directions for every entry point.
* The header's predicates and the exclusion's predicates are deliberately different widths, and that
  is now stated in code rather than implied. A future plane state must decide which of the two
  questions it is answering.
* A plane transition is no longer observable as a freeze, and the interface says what it is doing
  while it happens (`starting the zapret raw tier…`). The cost is that the interface can be a few
  hundred milliseconds "ahead" of the machine; the notice is what makes that honest rather than
  confusing.
* `z`/`t`/`Enter` are refused for the duration of a transition. That is a new refusal, and it is
  announced rather than silent.
* The `1/75` counter is gone. The bar's total is the real group count, so it can no longer disagree
  with `]`.
* The macOS embed spawn/reap path is still unexecuted on this host; decision 3 changes *where* it
  runs (a spawned task rather than the loop), not what it does.

## References

* `docs/architecture/zapret-embed-tui-work-notes.md` — report list, slice S7, the progress log.
* ADR-0034 (the exclusion's liveness and the confirmed switch — amended here in its trigger, not its
  conclusion), ADR-0037 decision 3 (the engine is the authority for "what is running"; this ADR
  makes the *width* of the authority explicit), ADR-0030 (the policy itself, untouched),
  ADR-0036 (the virtual entry is a view, not a `groups` row — which is why it has no position to
  report).
* `crates/neko-tui/src/state.rs` — `tun_plane_held`, `zapret_plane_held`, and the tests that pin the
  two widths against `tun_active`/`zapret_active`.
* `crates/neko-tui/src/app.rs` — `PendingWork`, `PlaneIntent`, `run_plane_intent`,
  `apply_pending_plane`, and the four gated entry points.
