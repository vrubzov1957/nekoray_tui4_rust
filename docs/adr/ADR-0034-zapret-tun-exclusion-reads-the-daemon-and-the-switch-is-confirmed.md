# ADR-0034: The TUN exclusion is computed from the daemon's real state, and an explicit confirmed switch is how the user resolves it

Status: Accepted
Date: 2026-09-28

Amends: ADR-0030 (the TUN ⇄ raw-tier exclusion)

## Context

ADR-0030 settled the *policy*: TUN and the raw tier must not run together, because both take the
packet path and the combination is not a firewall rule but a routing conflict.
`tun_and_raw_tier_are_mutually_exclusive()` returns `true` on every platform, and
`mutual_exclusion_error` is called on both sides of the decision. The policy value was never in
question.

Two things ADR-0030 left unsettled, and both were exposed by the same user report — *"когда включаем
tun, то zapretd все перехватывает"*:

1. **What "the raw tier is live" means across a process boundary.** The check fed the policy a
   *liveness* input from in-process state:

   ```rust
   // TUN side
   mutual_exclusion_error(
       tun_and_raw_tier_are_mutually_exclusive(),
       desired.tun_enabled,
       plane.health.is_alive(),      // in-memory, per-process
   )
   // raw side
   mutual_exclusion_error(…, tun.is_some(), true)   // in-memory, per-process
   ```

   `plane` and `tun` are fields of a coordinator that lives inside one process. Because the macOS
   daemon used to outlive the process that started it (ADR-0029), a **fresh** TUI or CLI saw
   `plane = idle` while the daemon was really steering packets. The policy was right; the liveness
   it was fed was wrong. A user who then enabled TUN got exactly the reported symptom: TUN came up
   on top of a rooted packet filter that was still intercepting.

2. **What the user is supposed to do about it.** ADR-0030 made coexistence an error. An error is the
   correct backend answer, but it is not an interaction: the user who presses `t` while the raw tier
   is live was told "no" with no statement of what "yes" would cost. The user's requirement:

   > появляется модальное окно с описанием что будет произведено переключение. если подтверждает —
   > то отключается старое и переключение идет, если escape и отмена — то ничего не делается.
   > в обратную сторону также.

## Decision 1 — the raw side of the exclusion is the engine's reported state, not an in-memory slot

The TUN apply path now asks the **daemon** whether it is steering
(`raw_tier_is_live` → the control socket's `status.running`) rather than trusting the per-process
plane, and it does so **only when TUN is actually being requested**. Two properties are deliberate:

* **Only when TUN is requested.** The status call is an I/O round trip; a TUN *disable*, or any apply
  that does not touch TUN, must not pay for it.
* **The engine's answer, not the slot's.** The runtime slot is a cache that this process filled in
  for itself. Whether a rooted interceptor is steering is a fact about the machine, and the daemon
  is the authority on it. The same reasoning already applies to `stop` (ADR-0033 decision 4): the
  in-memory slot is a cache, not the source of truth.

A consequence worth stating plainly: on macOS this makes the TUN plane's readiness depend on a live
control socket, so a daemon that is installed but not answering *blocks* TUN rather than being
ignored. That is the conservative direction, and it is the direction the symptom demands — a TUN
started over a wedged daemon is precisely the outage that was reported.

## Decision 2 — the switch is an explicit, confirmed exchange, and it is symmetric

`ModalState::PlaneSwitch` is the UI half. Pressing `t` while the raw tier is live, or `z` while TUN
is live, shows a modal **describing the exchange**; confirming stops the plane that holds the
runtime and starts the one being asked for; `Esc`/cancel does nothing at all. The two directions use
the same modal and the same code path.

The backend does **not** relax: `mutual_exclusion_error` still refuses coexistence, and the confirm
handler stops the old plane *before* starting the new one, so the runtime never holds both. The
modal is a statement of intent that lets the client perform an ordered stop-then-start; it is not a
way to bypass the rule that produced the error.

### Why a modal rather than a silent switch

A silent switch would be one button whose effect depends on hidden state: `t` means "start TUN", or
"stop the raw tier and start TUN", with nothing in the UI distinguishing the two. The user's
requirement names the property that matters — the operation that *takes the runtime away from a
running plane* is the one that must be announced. Cancellation must also leave the machine exactly
as it was, which a modal gives for free and a background switch does not.

### Why not "TUN wins" or "refuse and stop there"

* *TUN wins* (stop the raw tier silently) makes a root-owned packet filter disappear without the
  user asking, which is the opposite of the requirement in ADR-0033 that the user decides when the
  raw tier runs.
* *Refuse and stop there* is what the code did, and it is the reason the symptom was reported as
  "zapretd перехватывает всё" rather than "TUN refused to start": the refusal was not reachable from
  the interaction the user was performing, and on a fresh process it was not even computed
  correctly.

## Consequences

* A TUN apply can no longer start on top of a daemon left steering by a previous process — the
  reported symptom's root cause is removed at the point where it was produced, not just reported
  better.
* The TUI's plane toggle and the backend's refusal now agree about what "live" means, which is the
  property that makes the modal trustworthy: the modal appears exactly when the backend would have
  refused.
* The exclusion remains uniform across platforms (ADR-0030) — this ADR changes the *input* to the
  check and the *interaction* around it, not the policy.
* On Linux and Windows the status round trip reaches the same supervisor the process owns, so the
  behaviour there is unchanged; the change is real only on macOS, where the engine can outlive the
  process.
* The swap is stop-then-start, so there is a window in which neither plane owns the runtime. That is
  the honest cost of the exclusion, and it is visible in the modal rather than implied.

## References

* `docs/architecture/zapret-embed-tui-work-notes.md` — RC-3 (the wrong liveness), D2 (the modal
  rule, quoted verbatim), slice S2 and the modal half of S4.
* ADR-0030 (the exclusion policy — amended here in its liveness input and its interaction, not in
  its conclusion), ADR-0033 (placement and teardown, which is why a daemon can be left steering at
  all), ADR-0031 decision 2 (why the raw tier is orthogonal to the port-owning planes).
