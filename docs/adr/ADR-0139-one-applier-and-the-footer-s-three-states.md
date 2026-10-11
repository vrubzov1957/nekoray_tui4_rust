# ADR-0139 — the interface's copy of a row, the footer's three states, and two things that were doing work in the draw path

**Status:** Accepted (iteration 50). Decisions 3, 5 and 6 were **revised within the same iteration** at the
maintainer's request, after they looked at the running mode: the footer's signal is blue and inverted
rather than red, the map starts at `You` and resolves a Primary from another group, and the `m` window's
flow read was moved off the render thread — which is what the earlier "bounded, not awaited" version of
decision 6 had failed to do.
**Date:** 2026-10-11
**Numbering:** the chain handbook reserves ADR-0124…0133 for chain decisions; this is the fourth
follow-up record after them (`ADR-0136`, `ADR-0137`, `ADR-0138`) and takes the next free number.
**Introduced by:** the chain implementation handbook §7.2, §7.3, §7.4, §9; iteration 49's report §11.2
and §11.3; and four observations the maintainer sent against the running mode (recorded as F1–F4).

---

## Context

Iteration 49 finished PR B and recorded, in its own §11.3, the thing it had not done: **§9's mandatory
chain logging did not exist anywhere in `crates/`**, which is why that iteration's whole live
investigation had to be conducted by reading sing-box's stderr. It also recorded two defects it had
found and one it had fixed only half of:

* §11.2 fixed `neko_control::catalog::apply_patch` to carry `measured_via_chain`, and wrote down the
  reason in the general form — "a cache that drops a field is a second, disagreeing answer to the same
  question". The same iteration did **not** touch the second cache.
* §11.3 recorded that a refused measurement's reason "is invisible on the row".

The maintainer then reported, against the running product, that the `[C]` mark appears only after a
group switch (F1), that the `m` window freezes for over a second when it opens (F3), and specified a
restyle of the footer and the chain button (F4) — including that the tinted footer band should go. F2
(Reality AUX nodes failing through a chain) arrived with the same message.

## Decision 1 — one applier for a `ServerPatch`, on the type it is about

There were two hand-written appliers of `ServerPatch` onto a cached `ServerSummary`: the daemon's active
catalogue and the interface's own copy. Iteration 49 fixed the first. The second —
`neko-tui/src/app.rs`, the `Event::ServerPatched` arm — applied every field **except**
`measured_via_chain`, which is exactly F1: the interface renders from its own copy, so a live patch
dropped the mark and only a full catalogue re-install (a group switch) brought it back.

The mapping now lives once, as `neko_domain::ServerSummary::apply_patch`, and both call sites use it. It
also owns the `update_rev` staleness guard and returns whether it applied anything, so the two callers
cannot disagree about *that* either.

**Rejected:** adding `measured_via_chain` to the TUI's arm as well. That is the third copy of the
mapping, and the defect is not "someone forgot a field" — it is that a second copy exists. The type the
patch is about is the only place the mapping can be stated once.

## Decision 2 — §9's six event names are `neko-domain` constants, and the emissions are not

`neko-domain` is the pure crate and has **no `tracing` dependency**; it must not gain one, because
logging is I/O. `neko-runtime` and `neko-control` both emit and neither depends on the other, so neither
can own a list the other reads.

So the six **names** are `pub const` strings in `neko-domain/src/chain.rs` (`CHAIN_LOG_*`, collected in
`CHAIN_LOG_EVENTS`), and each site emits with `target: neko_domain::CHAIN_LOG_TARGET, event =
neko_domain::CHAIN_LOG_…`. One spelling, no dependency moved, no boundary crossed.

`scripts/verify-static.py` asserts both halves: each name is defined in `neko-domain` and each is
referenced from a call site outside it. Either half alone is the failure mode this exists for — a name
nobody emits is precisely the state iteration 49 found.

**Rejected:** adding `tracing` to `neko-domain`. The dependency is not new to the workspace, but it is
new to the one crate that does no I/O, and that property is what makes the domain layer testable without
a runtime.

## Decision 3 — the footer's chain label is three states, and its signal is the text colour

`ChainFooter` becomes `Off | Pending | Ready | Active { chains }`, reading `CHAIN PENDING`,
`CHAIN READY`, `CHAIN ACTIVE (n)`.

This replaces §7.3's cut, which separated the two *plan* states from each other ("no Primary chosen" vs
"a Primary is in the plan but not up"). The maintainer's cut separates **"not carrying traffic"** from
**"carrying traffic"**, and it is the better one for a one-line label: the two plan states are equally
"not yet", and the distinction the old cut made is already drawn where there is room for it — the `m`
map (`§7.4`), which still says "waiting for a primary" and lists every route. The Primary's name leaves
the footer for the same reason.

The colour moves off the surface and onto the text: while the intent is on, the footer's **key hints**
and the label are painted as **inverted blue blocks** — a solid `BLUE` chip with the dark `BASE` colour
for the text, the same shape an active zapret tier's key uses. `theme::CHAIN_FOOTER_SURFACE` is
**removed** rather than left unused, so that "the footer is tinted while chain is on" cannot return
without reintroducing the constant and its call site together.

The label carries **no brackets**: the chip is what says "this is a badge", and `[…]` on top of it would
be two ways of saying the same thing. The words remain, which is what `ADR-0037` requires.

`ADR-0037` holds throughout: the label names the state in words, so the colour is never the only signal.

**Revised after the first draft, and the revision is the maintainer's.** The first version painted these
`RED` on a plain surface. They asked for blue and for the inverted shape instead, which is both prettier
and more consistent: the footer's key hints are already blue glyphs, so making them blue *blocks* while
the mode is on changes the shape of the signal rather than introducing a second hue into a footer that
has to stay legible. The test asserts the `BLUE` **background**, not a blue foreground — the ordinary
hints print blue glyphs on `SURFACE`, so a foreground check could not tell the two footers apart.

**Rejected:** keeping the surface and recolouring it. The maintainer's objection is the right one — the
footer carries the entire interface's key hints, so a tinted band across it fights the text it has to
stay legible against — and the old constant's own doc comment was already half-arguing the same thing.

## Decision 4 — the chain button has three states, and the third borrows zapret's purple

`ControlKind::Chain(bool)` becomes `ControlKind::Chain(ChainControl)` with `Off` / `Armed` (blue) /
`Active` (purple). `Armed` is a plan, or an applied chain with no member; `Active` is at least one
member going through the chain.

The maintainer asked for the button to take the active zapret tier's colour when a chain is running.
Making the control three-state is the same move `ZapretControl` already makes, for the same reason: "the
user asked for the mode" and "the mode is carrying traffic" are different facts, and one lit colour for
both reads as "the chain is working" over a chain with nothing in it. `Armed` keeps `§7.2`'s blue, so a
plan waiting for a Primary is still lit — the reason the control followed the intent at all.

## Decision 5 — the chain map names hops by endpoint, starts at `You`, and resolves beyond the group

`ChainMap` takes an `EndpointLookup` and prints `You → host:port → host:port → destination`. Three
things, one idea: the map is a **path**, and a path has a start.

* **Endpoint, not name.** Two hops a subscription gave the same name are indistinguishable in a map that
  prints names — which is the moment the map is needed. Neither the address nor the port is a secret
  (`R11` covers the credential), and both are already visible in the row's detail view.
* **`You` first.** Without it the leftmost endpoint looks like where the traffic *begins*, which is the
  one thing a chain's map must not imply.
* **Resolvable across groups.** The maintainer reported `unknown` for a Primary that is a WARP node while
  the user was looking at a subscription group, and the cause is structural rather than a lookup bug:
  `UiCatalog` holds **one group's** rows, and a WARP node lives in a group of its own (`ADR-0112`). The
  fix is a session memory — `UiState::seen_endpoints`, filled from every catalogue the TUI installs
  through `UiState::install_catalog` — consulted after the live catalogue. Connecting a node as the
  Primary means its group was on screen, so the common case resolves; a server never loaded this session
  still reads `unknown`, which is the previous answer, so the cache is strictly an improvement and never
  a fabrication.

A hop the catalogue does not hold prints `unknown` rather than being dropped: a route with a hole in it
is a truthful picture of a plan naming a server this group does not contain, and shortening the path
would hide exactly that.

**Rejected:** asking the daemon for the row when the map needs it. That is a round trip on the draw path
of a window this ADR's decision 6 exists to stop blocking on, to answer a question the session already
knows.

## Decision 6 — nothing that draws may enumerate interfaces, spawn a CLI, or await a read

Three things in the `m` window's path did work the draw path must not do:

* `neko_platform::net::lan_interface()` — a full interface enumeration plus a UDP socket — was called
  **inside the render arm**, i.e. once per frame, up to sixty times a second during any animation, for a
  value that changes when the machine's network changes and at no other time.
* Opening the window awaited `client.zapret_exits()` — which spawns the container runtime's CLI three or
  four times — **with no bound at all**, on the thread that draws the interface.
* **Every second while the window was up**, and again on `r` and on open, it awaited
  `client.runtime_flows()`. That one is the freeze the maintainer kept reporting after the first two were
  bounded: `runtime_flows` queries up to three sing-box clash controllers with a **1.2 s budget each**, so
  a single unresponsive slot is a second of frozen interface per refresh — **with no relation to how many
  flows come back**, which is why "there is only one chain and ten connections" was the right observation
  and the wrong suspect.

The LAN interface is sampled when the window opens and on `r`, and stored on `UiState`; the draw arm reads
it. The exit probe goes through `request_router_check`, the slot that already existed for exactly this
reason, and its answer lands as a `RouterProbe` — one strike on a timeout, rather than being left to look
like "there are no exits". The flow read goes through a new `PendingFlows` slot on `PendingWork`, and its
answer lands in `UiState::live_flows`.

`live_flows` is an `Option` and lives on the state rather than in the modal, for two reasons: the read is
issued off the render thread and must land somewhere that outlives a window the user can close and reopen
while it is in flight; and `None` — "we have not looked" — is a different claim from `Some(vec![])`, which
the window now renders as `reading…` and `(none)` respectively.

**Rejected:** making the modal's data flow async. `rt.block_on` in an action handler is the existing idiom
for every modal in this file; the defect was the *reads* on the render thread, not the idiom. **Also
rejected:** bounding the *zapret action* probes the same way — those are explicit user work on a
container, where waiting for the daemon is the operation rather than an obstacle to drawing. **And
rejected:** keeping `flows` on the modal and adding a cache beside it, which is the two-copies shape
decision 1 exists to remove.

## Decision 7 — the Reality-in-chain report is a finding, not a fix

F2 is recorded in `docs/architecture/chain-reality-in-chain-findings.md` as **NOT CLOSED**, with two
hypotheses eliminated by reading the pinned sources and three surviving. Nothing in the chain path was
changed on the strength of a hypothesis.

What is established: `reality verification failed` is **sing-box's own** client-side string
(`sing-box/common/tls/reality_client.go:238`), so the failing party is the AUX and the failure is the
client rejecting the server's certificate — the server did not recognise the handshake as its own. The
chain is a byte-transparent SOCKS hop and cannot corrupt the ClientHello, whose raw bytes are the
handshake's AEAD additional data; and Xray's `minClientVer` is parsed but never compared in the pinned
revision, so it is not the cause either.

What survives is (H1) a subscription whose `shortId`/`publicKey`/SNI does not match the server — which
fails with the chain off too, and is the first thing to test; (H2) `CD-08`'s `strip_domain_resolver`,
which changes how a **hostname-named** node is resolved under a chain and is the only difference our own
compiler introduces; and (H3) the `WGx` primary's WireGuard path, whose live half (`S3`) was never run.

**Rejected:** "fixing" H2 by reinstating `domain_resolver`. The removal is `CD-08`'s recorded decision
and the leak it prevents is real; if H2 is confirmed the fix is to point the key at a resolver that goes
**through** the chain, which is a change to a recorded decision and needs its own ADR.

## Decision 8 — the `m` window's presentation: silence over noise, one level of indentation, and a scrollable body

Three changes the maintainer asked for after seeing the window on a real machine.

**An empty exit list is silent.** The window printed `(no exits)` whenever the container router answered
and it had started none — which, on a machine that does not use zapret at all, is a claim about a
subsystem nobody asked about, sitting between two sections that do have content. "Nothing to show" needs
no announcement; "nothing was *read*" does, and that branch (`(exits not read — open this window again)`)
is kept. The three-state distinction the code already documented — not read, read and empty, read with
rows — survives; only the middle one stops speaking.

**One level of indentation, and a blank line between sections.** The window is one paragraph of five
sections and it read as a wall. The whole of the treatment is two spaces under each heading plus a blank
line between sections (`modal::indent`, `modal::section`), which is enough for the eye to see the
hierarchy and little enough that the flow list's columns do not move. Deliberately **not** a table, a box
per section, or a nested list: more chrome than a window answering "what is going through the machine
right now" can carry. Two smaller things follow from the same reading — the `Chain map:` heading is gone
(the map's own first line already is one, and a heading over a heading spends a third of the height
saying it twice), and a flow's `rule` is shown only when it is **not** `final`, because the default
outbound is the value the reader already assumes and printing it pushed the widest part of every row past
the modal's width and into a wrap.

**The body scrolls, and the hint is pinned.** The flow list is unbounded and the modal is not, so without
an offset the rows past the bottom edge could not be read at all. `↑`/`↓` (and `k`/`j`), `PgUp`/`PgDn`,
`Home`/`End` move `ModalState::Connections::scroll`; the body is a `Paragraph::scroll`, and the hint is a
separate pinned line — folding it into the scrolling paragraph let it ride the rows off the bottom edge,
which is the regression `ModalState::GroupManager` had already fixed one modal over.

The offset is **clamped in the render and written back there**, which is why `modal::render` takes
`&mut UiState` — the same shape as `rows_formatted_this_frame`. The render is the only place that knows
the view height; clamping for display alone would leave the stored value beyond the end and make the
first several `↑` presses look dead after the list shrank. `End` stores `u16::MAX` and lets that clamp
land it on the last page, so the key handler needs to know nothing about geometry.

**Rejected:** cyclic scrolling. The maintainer's phrasing allowed it, and clamping is the behaviour every
pager in this interface already has (`GroupManager` follows a cursor rather than wrapping); a list that
silently jumped from the last row to the first would be a second navigation idiom inside one window.

## Consequences

* The `[C]` mark is visible while the group is being looked at, which is the only time it is useful.
* A chain mode that does nothing now says so in the log (`chain.applied` with `applied = false`), and a
  refused measurement says why in the log and in the row's colour.
* The footer's chain signal is a word plus an inverted blue chip; the mode is legible on a terminal whose
  palette has been remapped, which the tinted band was not.
* `theme::CHAIN_FOOTER_SURFACE` no longer exists; a reference to it is now a compile error rather than a
  silently unused constant.
* The `m` window does one interface enumeration per open instead of one per frame, and **awaits nothing**:
  its two reads are issued and land through `PendingWork`, so neither a stopped container daemon nor an
  unresponsive clash controller can hold the interface. The window draws `reading…` for a flow list it has
  not got, which is the difference between "we have not looked" and "there are none".
* A chain whose Primary lives in another group — a WARP node, most often — draws its map instead of
  `unknown`, because the session remembers the endpoints of every group it has loaded.
* F2 remains open, with a runbook. Until H1 is tested, nothing about it should be reported as a chain
  defect.
