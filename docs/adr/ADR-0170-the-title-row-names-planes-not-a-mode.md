# ADR-0170 — the title row names planes, not a mode

**Status:** Accepted (iteration 65, visual pass after the first review).
**Date:** 2026-10-30
**Related:** `ADR-0037` (the interface may not claim a state it is not in), `ADR-0064` (the Primary is a
role the plan may hold zero times — the sixth header state), `ADR-0117` (the WARP indicator left the
header), `ADR-0169` (the TUN exits through a port), `ADR-0171` (a zapret exit is a SOCKS channel), and
handbook §15.7.

---

## Context

**What the row said.** Until this pass the title row read

```
 🐱 NekoTUI — Proxy Servers  ● SOCKS 0.0.0.0:2080 | 3 SOCKS (2 AUX) | 1/1 srv  [Embedded]
```

and, when nothing was serving, `◆ SERVER SELECTED  runtime off` or `○ RUNTIME OFF` in the same slot. Four
separate things were being said in it, and three of them were second copies of something else on screen:

* the mode tag (`● SOCKS` / `● TUN` / `● SYSTEM` / `● AUX` / `◆ SERVER SELECTED` / `○ RUNTIME OFF`) —
  the *colour* of the header already carries the mode, and the tag's word repeated it;
* the Primary's address (`0.0.0.0:2080`) — a fixed property of the base port that the `m` window prints
  per channel, with the LAN address beside it;
* `(2 AUX)` — a count of *channels that are not the Primary*, which is a strange denominator: the reader
  asks "how many ways out do I have", and the answer excluded the one that is up;
* `[Embedded]` — the backend, which the right-hand buttons already spell out as
  `Engine: [temporary]` / `Engine: [background]`.

**What was asked for.** Approximately

```
(кошка) NekoTUI - Proxy Servers | 3 SOCKS (2 LAN) | TUN | 1/1 srv
```

with three explicit rules: `3 SOCKS` counts **all** channels including the Primary, and appears whenever
at least one is up; the parenthesised number counts the **LAN-shared** channels and the whole
parenthetical disappears when nothing is shared; `TUN` moves to the **end** of the group — the place
`SYSTEM` occupies when the system proxy is on — and is omitted entirely when the TUN is off. `[Embedded]`
goes. Then, separately: `RUNTIME OFF` and `SERVER SELECTED` are not needed as header **labels**; and,
last, `RUNTIME OFF` should still appear, but in the slot the channel count would occupy.

## Decision

**1. The mode group is a list of segments.**

`header_line` builds `segments` and joins them with ` | `: the channel count (or `RUNTIME OFF`), then
`TUN`, then `SYSTEM`. A segment that says nothing is **absent** rather than printed as zero — no
`(0 LAN)`, no `TUN` on a machine without one — which is what makes the row readable at 80 columns and is
the rule the request spelled out.

The row **counter** is not one of them. It used to close the group (`| 1/1 srv`); one revision later the
maintainer moved it to the **group bar**, and the reason holds: the counter is a fact about the *table* —
where the cursor is in this group's rows — and the group bar is the line that already describes the
table. Its old neighbour there was `1 srv` (a bare total); the bar now prints `1/1 srv`, the cursor's
position over the same population, through one helper (`cursor_counter`) shared with the zapret view's
`i/n strateg`. A `-` rather than a `0` when no row is under the cursor, because `0/12` is a position no
row holds and the table draws no `>` marker in that state.

**2. The count is every ready channel, the Primary included.**

`UiState::effective_connection_count()` was already that number; it is now the number the header shows.
The old `(2 AUX)` denominator is gone because it answered a question nobody asked: a reader wants to know
how many ways out exist, not how many of them are not the Primary.

**3. `(N LAN)` is a subset of the count, and vanishes at zero.**

`lan_shared_connection_count()` applies the same readiness filter plus `share_lan`, so the parenthetical
can never exceed the number in front of it. A loopback-only setup reads `1 SOCKS`, not `1 SOCKS (0 LAN)`.

**4. The planes come last, in the order TUN then SYSTEM.**

The tail is where `SYSTEM` has always been, and the two planes belong together because both are "on top
of" the channels rather than being channels. `TUN` is omitted when the TUN is off; `SYSTEM` when the
system proxy is off (which already required a Primary).

**5. The backend tag leaves the row.**

`[Embedded]`/`[Daemon]` was the one fact in the row that a *button* already carried
(`Engine: [temporary]`/`Engine: [background]`). One fact, one place.

**6. `HeaderMode` becomes colour-only: `accent`, `surface`, `neutral`.**

The `marker`/`label` pair is deleted, and with it two rungs of the ladder collapse: "idle with a
remembered selection" and "idle with nothing selected" are still different facts, but the **table** says
which row is selected and `1/1 srv` says whether there is anything at all. Both keep the idle surface and
the muted accent. Note that this also removes the blue accent the `SERVER SELECTED` rung used to paint the
title text with — blue means "on and waiting" everywhere else in this interface (`ADR-0147`), and an idle
header painted blue was the same kind of false claim `ADR-0037` forbids, only quieter.

**7. `RUNTIME OFF` survives as a segment, in the count's slot.**

An empty group would have left the row with no statement about the runtime at all, so the word stays —
but as the first segment, where the count would be, rather than as a tag in front of the title. This is
the maintainer's follow-up, and it is the one label that is not a duplicate of anything else on screen:
"nothing is serving" is a fact the table cannot state.

## Consequences

* The title row is one sentence about the **runtime**: *what this is* | *how many ways out* | *which
  planes are on top*. The **table** has its own line — the group bar — which now carries the cursor's
  `i/n` beside the row count: `G:Main  2/94 · 1/12 srv · …`. Nothing is said twice, and each fact sits on
  the line a user reads it from.
* The colour rule is untouched and is now the **only** thing the header says about the mode: grey =
  nothing serving, green = SOCKS channels, blue = the system proxy, red = the TUN, and the lighter AUX
  grey of `ADR-0064` for a channel serving with the Primary role unheld.
* `RUNTIME OFF` now appears exactly once in the interface, in a place a user reads as a statement about
  the runtime rather than as a mode they selected.
* `verify-static.py`'s header invariant was **repointed**, not dropped: it named `label: "AUX"`, which no
  longer exists, and now names the two composers that replaced the tag (`segments.push("TUN"…)` and the
  channel count) plus `state.zapret_channel_count()`.

## Files

| File | Change |
| --- | --- |
| `crates/neko-tui/src/render.rs` | `header_line` builds `segments`; the counter leaves the header for `group_text`/`zapret_group_text` via `cursor_counter`; `HeaderMode` loses `marker`/`label`; `header_mode` collapses to four colour rungs + the zapret rung of `ADR-0171`; 7 tests |
| `crates/neko-tui/src/state.rs` | `lan_shared_connection_count` (with `ADR-0171`'s two zapret counters and `socks_channel_count`) |
| `scripts/verify-static.py` | the header-palette invariant repointed at the segments and the counters |
