# ADR-0043: Enter changes only the Primary role, and reset is its own confirmed key

Status: Accepted
Date: 2026-09-28

Reverses: `docs/architecture/implementation-foundation-handbook-v1.md` §9.3 item 3's second bullet —
`if it is the sole active Primary -> stop SOCKS/TUN runtime` — and narrows §9.4's key list, where
`Shift+Enter` was an AUX toggle. That §9.3 text calls itself "a UX contract, not an incidental Go
behavior", so it is reversed by a record rather than edited away.

Related: ADR-0039 (a plane switch is decided on the *held* plane), ADR-0037 (the UI must not claim a
state it is not in) — both are about the same failure mode this ADR removes: a key doing something
the user did not ask for, in a way that is invisible afterwards.

Enables: ADR-0042 decision 1, which refuses to promote a zapret exit to Primary. That refusal is a
check at the top of `connect_primary`, and it is only a one-line addition *because* this ADR removes
the `vec![one]` body that made the function a rewrite target (see Decision 5).

## Context

The user reported one symptom: **"I pressed Enter and the AUX servers fell off."** Reading the entry
point (`crates/neko-tui/src/app.rs`, `Action::SelectConnect`) found **two** defects in one branch, and
the second was worse than the report:

1. `connect_primary` built `vec![one]` (`crates/neko-control/src/app.rs`). The incoming connection set
   was never read, so the coordinator was handed a plan with **no** AUX connections and correctly
   stopped the AUX slot. The AUX servers were lost before the coordinator ever saw them.
2. The same branch fell through to `stop_runtime()` when the cursor server was the *sole* active
   Primary — and `stop_runtime()` stops **everything**: the system proxy, TUN, the AUX plane, Xray and
   the zapret raw tier (`neko-control/src/app.rs` → `coordinator.rs`). So in the most common case the
   symptom was not "AUX fell off" but "the most-pressed key in the interface is a full teardown".

Both follow from one thesis being absent: **`Enter` selects a role, it does not manage the machine.**
The set, the other planes and the zapret subsystem are not the cursor's business.

## Decision 1 — `connect_primary` rebuilds the set from the desired one, and releases the former Primary

The method now reads `current.desired` (the way `toggle_aux` already did) and computes the new set with
a pure function, `with_primary`, so the invariant is testable without a store, a coordinator or a
process spawn.

The former Primary is **released** — dropped from the set — rather than demoted into the AUX slot the
incoming server vacated. This is decision `Р2 = B` of
`zapret-aux-scoping-implementation-plan.md` §0.2, and it buys two properties:

* **the set never grows on a switch.** One in, one out, so the 16-connection limit
  (`neko-domain/src/runtime.rs`) cannot be reached by pressing Enter repeatedly;
* **no SOCKS port is handed to a server the user did not put there.** A server that is still wanted
  goes back with `+`, which is an explicit action with a visible row.

**The Primary port is a role, not an identity.** The incoming connection inherits the outgoing
Primary's port and LAN exposure, so applications pointed at that port keep working across a switch.
This is the rule `toggle_aux` already applies when it promotes a member
(`conns[0].socks_port = primary_port`) and the one `toggle_lan` implies by treating `share_lan` as a
property of the port. It is read off the **applied** snapshot, not the desired one: a port that was
never bound is not a port to preserve.

## Decision 2 — Enter on the already-active Primary is a no-op with a notice

Asking for the state the runtime is already in returns the current snapshot and **applies nothing**. A
generation bump for a no-op would rebuild the whole plan and restart processes to arrive at the same
place, and — worse — would make "press Enter twice" a machine event rather than a cursor event.

The no-op is **visible**, not silent: the notice says the row is already the Primary and names the key
that resets. That is the same rule ADR-0042 decision 1 imposes on the zapret-exit refusal — a refusal
the user cannot see is indistinguishable from a bug.

## Decision 3 — reset is its own key, and it is confirmed

Reset is exactly what `Enter` used to do as a side effect: Primary, the AUX set, TUN, the zapret raw
tier and the system proxy go down, and `desired` is cleared. It is now `Shift+Enter`, with `\` as a
second binding to the same action, and it is **confirmed by a modal** before anything happens.

Two things about this are load-bearing rather than cosmetic:

* **`\` is not a convenience fallback.** `input.rs` already documented, before this ADR, that most
  terminals drop the modifier on Enter without the Kitty keyboard protocol and deliver a plain `Enter`
  — which is why F2 exists for modals. In such a terminal `Shift+Enter` silently *becomes* `Enter`,
  i.e. "change the Primary role", which is not destructive but is also not what the user asked for.
  `\` is the half of the binding that always arrives, so both keys are in the footer
  (`action.rs`'s `BINDINGS` is the single source for input, help and footer — handbook §15.12).
* **the modal names what will stop.** The planes are read from the *held* predicates (ADR-0039's
  predicates, not the "is it painting" ones) and the AUX line is a **count of live AUX connections**,
  not the word "everything". A prompt that asks "reset everything?" without a subject is the same
  opacity one layer earlier, and opacity is the complaint this track exists to answer. When nothing is
  running there is no modal at all — a confirmation whose only content is "this will do nothing" is
  noise, so the action becomes a notice.

## Decision 4 — the AUX toggle moves off Shift+Enter

`+` was already the primary AUX key and stays; `Alt+Enter` is kept as the second path;
**`Shift+Enter` is removed from the AUX toggle** and given to reset. Leaving it on both would make the
destructive action and the additive one the same keystroke, which is the defect this ADR is about.

The handbook is amended in the same change (§9.3 item 3, §9.4's key list and its new paragraph, and
§15.12's core map). Without that, code and contract diverge — the repo has already paid for that once
(ADR-0038's renaming left two records asserting a state the tree was not in).

## Decision 5 — this is done before the zapret-exit guard, on purpose

ADR-0042 decision 1 needs a refusal at the top of `connect_primary`. Writing that refusal first would
have meant editing a function whose body was already wrong. Removing `vec![one]` first makes the guard
a check rather than a rewrite — which is the whole reason this ADR's work precedes the container
track.

## Consequences

**Positive.** Enter is safe to press, and the AUX set, TUN and the zapret plane survive a server
switch. Reset becomes a deliberate act with a stated subject. `connect_primary` is now a function over
a set, with the invariant pinned by a pure helper and seven unit tests, instead of a function that
could only be exercised through a live runtime.

**Negative.** Switching the Primary now **disconnects** the former one, so an application pointed at
the *former* Primary's port loses its server until the user puts it back with `+` — the set does not
grow, and that is the trade. `Shift+Enter` may not reach us on terminals without the Kitty protocol,
which is why `\` is mandatory rather than optional.

**Neutral.** `\` is an unusual binding for a TUI; it is chosen for exactly one property — it arrives
everywhere — and it is shown in the footer so it is discoverable.

## References

* `docs/architecture/zapret-aux-scoping-implementation-plan.md` §1 — the plan, including the
  behaviour table and the cost of `Р1`/`Р2`; §4 lists this ADR's acceptance criteria.
* `docs/architecture/zapret-aux-scoping-and-primary-switch-map.md` §0.0 — the code verification that
  found both defects, and the three corrections it forced on the plan.
* `docs/architecture/implementation-foundation-handbook-v1.md` §9.3, §9.4, §15.12 — the amended
  contract.
* `docs/adr/ADR-0042-zapret-exits-are-aux-only-plural-and-protocol-free.md` decision 1 — the guard
  this work makes cheap.
* `docs/adr/ADR-0039-a-plane-switch-is-decided-on-the-held-plane-and-never-awaited.md` — the "held"
  predicates the reset modal reads.
