# ADR-0035: The zapret control lands as its own toggle with its own accent, and picks a strategy from the catalog until the group exists

Status: Accepted
Date: 2026-09-28

Extends: ADR-0031 decision 2 (the header control's shape, deferred until backed)

## Context

ADR-0031 decision 2 fixed the header control's **shape** and refused to build it:

> The header gets one control with its own accent … a single right-side control in the runtime row,
> immediately after `TUN`, bound to `z`, labelled `Zapret` … it is deliberately **not** a
> `HeaderMode` variant.

and it listed the four missing links that made a `z` binding at the time "a control with nothing to
apply, which is worse than no control". It also fixed the contract that would let the control be
built later without a design argument: *the button lands with links 1–3, as one slice*.

Links 1–3 are now built — the catalog has a reader, `neko-control::ZapretService` has
`enable`/`disable`/`catalog`/`engine`, and `neko-api` exposes `/v1/zapret/*` with a client method on
both arms — and the user asked for the control directly:

> нужно доделать чтобы была кнопка включения zapret захвата вверху рядом с tun

So this ADR records what was built, the one design point ADR-0031 left open in practice, and the one
part that is deliberately **interim**.

## Decision 1 — the control is a third `ControlKind`, and it is purple whenever it is live

`ControlKind` gains `Zapret` alongside `Toggle` and `Status`. It behaves like a toggle for the label
and the off state (an off `Zapret` is an ordinary white option, not a missing feature like an
uninstalled `Service`), and it is painted `theme::PURPLE` whenever it is active — **whatever the
header's own mode is**.

That last clause is the point. `Toggle` borrows the current mode's accent, which is correct for a
control that *is* a way of serving that mode. The raw tier is not: it is a second packet plane that
is orthogonal to the port-owning planes (ADR-0031 decision 2 records why), and the exclusion with
TUN is its only coupling (ADR-0030). Painting it in the header's accent would say "this is how the
current mode is served", which is false in exactly the state that matters — raw tier live while
SOCKS serves the connection. The lilac is the same accent the palette already defines, so this is a
new *use* of an existing colour rather than a new colour.

`runtime_buttons` takes the predicate as a plain `bool` like its siblings, so the label/active
contract stays unit-testable without a bootstrap fixture; the row order is
`o System SOCKS · t TUN · z Zapret · d Service`, keeping the two packet-plane controls adjacent as
the user asked.

## Decision 2 — the control is "live" when the slot is ready **or** the engine says so

`UiState::zapret_active()` is `runtime_slot_ready(RuntimeSlot::Zapret) || zapret.status == Running`.
Both sources are consulted because they answer different questions — the slot is "the runtime is
steering traffic", the snapshot is "the engine reports it is running" — and they can disagree in a
window the user can be in: a daemon left live by a previous session appears in the snapshot before
the fresh runtime's slot catches up.

This is the same cache-versus-authority rule that ADR-0033 decision 4 applies to `stop` and
ADR-0034 decision 1 applies to the exclusion. The reason it needs to be stated here as well is the
failure it prevents: a control that only trusted the slot would render **off** while the machine was
steering packets, and the user's next action (`t`) would be taken against a UI that is lying about
the state it is about to change.

## Decision 3 — the control's confirm path is the plane-switch modal

Pressing `z` while TUN is live sets `ModalState::PlaneSwitch` instead of calling the API, exactly as
ADR-0034 decision 2 specifies for the other direction. The control therefore never performs a
runtime-taking operation without the user having confirmed it, and the two controls share one modal
rather than each growing its own.

## Decision 4 — the strategy comes from the catalog, and that is interim on purpose

The control needs a strategy to activate, and the surface that would choose one — the virtual
`Zapret` group in `zapret-open-work.md` §4.2 — is not built. `UiState::active_zapret_selector()`
therefore returns **the persisted active strategy, else the first in the catalog**, and `None` when
the catalog is empty.

`None` is not an error path, it is a legitimate state (nothing has been imported yet), and the
control reports it rather than guessing. The two alternatives were rejected:

* *Pick the first strategy unconditionally* ignores the user's own choice on the second press, which
  makes the control unusable as a switch.
* *Disable the control when the catalog is empty* is right, but only because of an implementation
  accident — the group will change what "the selected strategy" means, and a control whose
  enablement rule is "until we build the real picker" is a rule nobody will remember to remove.

Recording it as interim is the point: **this rule is scheduled to be replaced by the group's own
selection**, and it is stated here so the replacement is a decision rather than a bug report. The
group slice (S5) is the only remaining piece of the user's ask, and it is recorded as a skeleton in
`docs/architecture/zapret-embed-tui-work-notes.md` §8.1.

## Consequences

* `neko-tui` gains a `neko-control` dependency to name `ZapretCatalog`. This is inside the existing
  dependency direction (the TUI reaches the product through `neko-control`/`neko-api`, never through
  `neko-runtime`), and the alternative — a mirrored TUI-local catalog type — would be a second
  definition of a type the API already returns.
* ADR-0031's contract is satisfied rather than violated: the control landed **with** its backing, so
  the repository still has no placeholder control that silently does nothing.
* The interim selector is testable in isolation (`active_zapret_selector` is a pure function of the
  state), which is what lets it be replaced confidently when the group lands.
* The remaining work is now **the virtual group** (which supplies the real selection). The S3
  remainder in ADR-0033 — install-service covering both agents, `status` reporting embed vs service,
  the embed orphan guard — has since been built.

## References

* `docs/architecture/zapret-embed-tui-work-notes.md` — RC-5 (no zapret surface in the TUI), slice
  S4, the interim note, and the S5 skeleton.
* `docs/architecture/zapret-open-work.md` §4 (the header spec) and §4.2 (the virtual group).
* ADR-0031 decision 2 (the control's shape and the four missing links), ADR-0034 (the switch modal),
  ADR-0032 (the catalog data the selector reads).
