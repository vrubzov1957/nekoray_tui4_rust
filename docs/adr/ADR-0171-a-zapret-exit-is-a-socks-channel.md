# ADR-0171 — a zapret exit is a SOCKS channel

**Status:** Accepted (iteration 65, visual pass after the first review).
**Date:** 2026-10-30
**Related:** `ADR-0037` (the interface may not claim a state it is not in), `ADR-0042` (a zapret strategy is
AUX-only and can never be the Primary), `ADR-0048` (the exit is a container), `ADR-0159` (the published
address is the reachability fact), `ADR-0170` (the title row names planes), and `ADR-0064` (the AUX-only
header state).

---

## Context

**The report.** With no server connected and one zapret strategy running, the title row read `RUNTIME OFF`
on a grey header while a listener was answering on `127.0.0.1:<port>` — and the `Zapret` button in the same
row was lit purple, because that button reads `zapret_strategy_steering()`, which *does* look at the exits.
Two readers of one fact, disagreeing in one frame.

**Why they disagreed.** The header's count came from `RuntimeSnapshot::applied.connections`, which holds
the sing-box channels: the Primary and the AUX slots. A zapret exit is not in that list and never will be —
its storage is a container, not a slot (`ADR-0042`, `ADR-0048`). So the header's population was
structurally missing every strategy exit.

**What an exit is, factually.** A container that publishes a local port; a client dials `127.0.0.1:<port>`
and gets a SOCKS5 listener. That is the same fact the header counts for the Primary and for a server's AUX
channel — the difference is bookkeeping, not capability. The `m` window already lists exits beside the
channels for exactly this reason.

**The rule it broke.** `ADR-0037`: an interface may not present a state it is not in. `RUNTIME OFF` over a
serving listener is that claim, in its plainest form.

## Decision

**1. One population, computed once: `UiState::socks_channel_count()`.**

```
socks_channel_count() = effective_connection_count() + zapret_channel_count()
```

The title row's number and the header's colour both read it, so they cannot disagree — the failure mode
being fixed is precisely two readers of one fact. `socks_lan_channel_count()` is the same sum over the two
LAN subsets, which keeps the `(N LAN)` parenthetical a subset of the number in front of it by construction.

**2. An exit counts when it is a channel, not when the engine is up.**

`zapret_channel_count()` counts `ZapretExitRow::is_connected_channel()` — not a probe, running, and
carrying a published port. Deliberately **not** `runtime_slot_ready(RuntimeSlot::Zapret)`: the slot says
the tier is up, the row says a listener answers. A tier running with no published port serves nothing a
user can point at, and counting it would put a number in the header that no client can use — the same
mistake in the other direction.

**3. LAN for an exit is `lan_endpoint`, not `share_lan`.**

`share_lan` is the **container's** publish address, and on Windows that address is inside the WSL2
distribution where no phone can reach it (`ADR-0159`). `lan_endpoint` is stamped by
`AppService::zapret_exits` only when the host-side publication is actually running, so it is the field that
means "another device can dial this". The two server-side and exit-side predicates are therefore
deliberately different, and each is the reachability fact for its own kind of listener.

**4. The header's colour ladder gains a green rung for the exits, above the AUX-only rung.**

> **Superseded by `ADR-0173`** (same iteration, third review round): the maintainer reserved green for
> proxy servers — an exit-only runtime keeps `1 SOCKS` in the count but takes the lighter channel grey
> (`HEADER_AUX_SURFACE`, renamed `HEADER_CHANNEL_SURFACE`) instead of green, and an AUX node now shares
> the Primary's green. The ladder below is the shape this ADR shipped, not the shape that survived.

```
TUN (red) → SYSTEM (blue) → Primary (green) → zapret exit (green) → AUX-only (lighter grey) → idle (grey)
```

Green, because the exit is a channel and green is this header's colour for "SOCKS is serving". It is its
own rung rather than a clause of the Primary's because the Primary is **not** up in this case — the whole
point of the report.

It outranks the `ADR-0064` AUX rung on purpose, and the distinction is not arbitrary: a zapret exit can
**never** hold the Primary role (`ADR-0042`), so there is nothing for a "you have a channel but no Primary"
nudge to suggest; the tier is doing exactly what it can. An AUX-only runtime keeps the lighter grey for the
opposite reason — that channel is one `Enter` away from the role, and the grey is the nudge.

## Consequences

* A machine whose only way out is a strategy reads `1 SOCKS` on a green header. With two exits, `2 SOCKS`;
  with one of them shared, `2 SOCKS (1 LAN)`.
* The AUX-only grey state of `ADR-0064` is untouched: it is about the missing **Primary role**, not about
  whether a channel is serving, and the two are now clearly different questions.
* The count is a pure read of two snapshots already in `UiState`; nothing on the draw path enumerates
  containers, lists interfaces, or awaits. `zapret_exits` is the status the `m` window's open path and `r`
  already refresh, so the header costs a `Vec` scan over at most a handful of rows.
* A stale `zapret_exits` (`None`, never read) counts zero — which is the honest answer for a session that
  has not looked, and the same convention the `m` window uses for "not read yet".

## Files

| File | Change |
| --- | --- |
| `crates/neko-tui/src/state.rs` | `zapret_channel_count`, `zapret_lan_channel_count`, `socks_channel_count`, `socks_lan_channel_count` |
| `crates/neko-tui/src/render.rs` | the count reads `socks_channel_count`/`socks_lan_channel_count`; `header_mode` gains the zapret rung; 2 tests (`a_zapret_exit_counts_as_a_socks_channel`, `only_a_published_exit_is_counted_and_a_shared_one_says_lan`) |
| `scripts/verify-static.py` | the header invariant also names `state.socks_channel_count()` and `state.zapret_channel_count()` |
