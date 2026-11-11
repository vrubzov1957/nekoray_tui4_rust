# ADR-0185 — a capture window has a direction

**Status:** Accepted (iteration 69).
**Date:** 2026-11-11
**Related:** `ADR-0062` (the Zapret group is storage, not a group), `ADR-0086` (a name is identity
only within one engine), `ADR-0096` (the `--lua-init` pin and the asset rule), `docs/working/nekotui-rs-iteration-69-working.md`, `zapret-strategy-audit-2026-11-11.md` §5.

---

## Context

`ZapretStrategySpec` could describe a desync on **outbound** packets only. `WindowSpec` had no
direction at all: `--filter-tcp`, `--dpi-desync-*` and the `--hostlist` rules all applied to the
outgoing direction, and the compiler emitted one `--wf-tcp` set with one `--qnum`.

The vendored `bobr` strategy (`general ALT13 mod+TIMER [bobr]`) is the first entry that needs the
other half. Its idle watchdog is two functions in `stallaware.lua`:

* `stall_arm` starts a timer on the outgoing `ClientHello`;
* `stall_progress` cancels that timer — and it can only see **inbound** bytes.

Installed without an inbound rule, `stall_progress` never runs, the timer is never cancelled, and
every healthy connection is reset three seconds in — `stallaware.lua`'s own header says so, and the
lab's `mvp/argv.txt` shows the profile the strategy was measured with running `--lua-desync=stall_progress`
on **inbound** packets (`--in-range=a --out-range=x --payload=all`). A strategy that is *installed*
and actively harmful is worse than one that is absent, because the user has no way to tell it apart
from a working row.

The product could not even import the strategy: the capture steered outbound only, and gate **G3**
refused any `--in-range` other than `x`. So this was a prerequisite of the vendoring task, not a
refinement of it.

The engine supports the distinction — `--wf-tcp` with `--qnum` per direction, and an inbound hook
priority (`-150`) that is separate from the outbound one — so the IR, not the engine, was the gap.

## Decision

**1. `WindowSpec` carries `inbound: bool`, defaulting to `false`.**

`#[serde(default, skip_serializing_if = "std::ops::Not::not")]`, so every existing strategy — and
every fixture written before this — deserialises as outbound-only and serialises without the key. The
wire format does not change for a strategy that does not need it.

**2. `Direction` is a first-class enum in the capture layer, and it owns the two strings that differ.**

`Direction { Outbound, Inbound }` with `chain()` (`output` / `input`) and `port_field()` (`dport` /
`sport`). Both are iptables vocabulary, and a caller that spelled them itself would be a second place
for the direction to be expressed — the class of defect that put two builders of one runtime layer in
`neko-control` (iteration 63).

**3. An inbound window gets its own hook priority.**

`INPUT_HOOK_PRIORITY = -150`, distinct from the outbound one. Two rules on one queue number with one
priority would be one rule as far as nfqws is concerned.

## Consequences

* The `bobr` strategy can be imported at all, and the profile the lab measured it with is the profile
  the product runs — inbound desync included.
* Every strategy in the catalog is unchanged on the wire: `inbound` is absent unless it is true.
* The IR gained a dimension that the compiler, the capture rules and the validator now all read. A
  future strategy that needs a third direction (a `forward` hook) extends the enum rather than
  adding a second boolean.
* G3 refuses only `--wf-*-in` (an inbound port set of its own, which a single-window IR cannot carry)
  and `circular`. A strategy that needs both directions on different ports is now expressible, and one
  that needs two port sets is still refused by name.
* The alternative — a strategy-owned Lua file that hard-codes its own inbound filter — was rejected:
  the filter belongs to the strategy's *spec*, so that a user can see and edit it, and a Lua file
  that smuggled it in would be a rule nobody could review.

## Alternatives considered

* **`direction: Option<String>` on the window.** Strings on the wire where an enum is available is
  how a typo becomes a silent no-op, and the capture layer would still have to map the string to
  `output`/`input` somewhere.
* **A separate `inbound_windows` list beside `windows`.** Two lists of the same shape, kept in step
  by hand, with the ordering rules duplicated. One list with a flag has one order and one reader.
