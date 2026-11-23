# ADR-0243 — The third level is a mode, and the screen says which channel it is on

**Status:** Accepted (iteration 92); decisions 2–5 amended by `ADR-0246` (iteration 94).
**Date:** 2026-11-23
**Related:** `ADR-0237` (the third level enters by port), `ADR-0238` (its port run), `ADR-0239` (the
four gestures), `ADR-0240` (one process per chain), `ADR-0241` (order and partial failure),
`ADR-0242` (the service gesture and the snapshot), `crates/neko-tui/src/state.rs::MegaControl`,
`crates/neko-tui/src/app.rs::mega_gesture`, `crates/neko-tui/src/chain_view.rs::mega_badge_text`.

> **Amendment (iteration 94, `ADR-0246`).** The mode is **sticky**: a number, a group switch, any
> modal and a confirmation no longer end it. Only `Esc` and a second `shift+m` end it by hand, and
> exactly two facts end it automatically — entering the `Zapret` view and the named AUX channel
> leaving the plan — each with a footer flash that says the arming is off and why. The armed mode now
> paints the whole title bar yellow, outranking every other header state colour. A failed arming is a
> warning **modal** (`MegaWarning`, formerly `MegaNeedsChain`), not a footer notice. Read decision 4
> below as "two ways out by hand, two facts that invalidate it", and decision 5 as "yellow title bar
> plus the footer chip".

---

## Context

Iteration 91 gave the daemon `toggle_mega`, the API a route and the snapshot a schema for
`Primary → AUX → AUXM`. None of it was reachable from the product: there was no key, no mode and
nothing on screen. The maintainer's gesture is explicit:

- `shift+m` on a connected AUX channel **arms** that channel for third-level management;
- `shift+<n>` on a row adds, removes, moves or rebuilds a chain on `base + 1000 + n`, entering
  through the armed channel;
- the number leaves the mode, `Esc` leaves it, and while it is armed the footer's chain chip turns
  yellow and names the channel.

The TUI already owns three kinds of state: facts from the snapshot, session memory, and modal text
composed at the key press. This ADR records which of them the mode is, and what the screen owes the
user while it is on.

## Decision

### 1. The mode is TUI-local, and it names a port

`UiState::mega_control: Option<MegaControl>` holds one fact: the public SOCKS port of the AUX
channel the mode was armed on, e.g. `2082`. Nothing is persisted and nothing is sent to the daemon —
arming changes no runtime fact. The gesture is `POST /v1/runtime/mega`, which already exists.

A **port** rather than a `ServerId`, because the channel is the identity (`ADR-0237`): `shift+<n>` on
another row replaces the node and keeps the port, and the mode stays armed on the same channel. A
server id would go stale the moment the user did the thing the mode exists to survive.

### 2. Arming is a local decision with four answers

`shift+m` (a local action, handled in `reduce_local`) answers:

- **armed already** → disarm, with a flash naming `shift+m`;
- **chain intent off** → the `MegaNeedsChain` modal, whose body names `shift+c`;
- **intent on, nothing applied** → the same modal, saying the chain is a plan and there is no entry
  to dial yet;
- **the row holds no channel, or is itself a third-level exit, or the Zapret view is open** → a
  notice with the key that fixes it.

The last two are the fail-closed half: a mode whose number would create a listener with no entry is
not a mode worth arming.

### 3. One number, one act, and the number leaves the mode

`shift+<n>` is an AUX key by default, so the mode is checked **before** the Zapret view and before
the AUX meaning, in `perform_action::ToggleAuxPinned`. The gesture is `mega_key_intent`'s — the same
function `toggle_mega` asks — read here only to choose between an immediate call and a confirmation:

| Intent | What happens |
|---|---|
| `Remove` | the call, immediately |
| `Add` on a free port | the call, immediately |
| `Move` onto a free port | the call, immediately |
| `Move` with the target held | **one** `MegaConfirm`: move + rebuild, naming the displaced chain |
| `Replace` | `MegaConfirm`: the chain on that port is rebuilt for this row |
| any refusal | a notice, with the mode-off sentence |

Every branch clears `mega_control` and says so — a flash when the gesture is on its way, a notice
that combines the reason with the way back when it could not act. This is the maintainer's "one
press, one act": a confirmation does not keep the mode armed behind it.

### 4. Five ways out, and all of them are visible

The mode ends on `Esc`, on a second `shift+m`, on any number, on any window opening, and on entering
the **`Zapret` view**. A modal swallows keys, and that view maps `shift+<n>` onto a strategy while
`cursor_id` still names a server row the user cannot see — so a mode armed on a server's channel
cannot be used in either place, and a chip claiming otherwise would be the lie `ADR-0037` forbids.

`UiState::reconcile_mega_control`, called once per tick beside `reconcile_zapret_view`, is where the
exits that are not a key press converge: a window opened from `perform_action` (the `m` window, the
help screen) never passes through `reduce_local`'s own clear, a chain turned off, a parent
disconnected and a restore that replaced the plan all arrive through the runtime snapshot, and the
`Zapret` view is a local flag. Each names its reason in the notice, followed by the key that arms
the mode again. The `Zapret` view is also guarded a second time in the `shift+<n>` dispatch, so the
number can never reach the gesture with an invisible row selected.

Since nothing is persisted, a restart cannot leave a mode behind.

### 5. The screen: yellow only for the mode

`render_footer` paints `crate::chain_view::mega_badge_text(port)` —
`MEGA-CHAIN MANAGEMENT MODE FOR :2082 (Esc to exit)` — as an inverted **yellow** chip, and drops the
ordinary chain chip while it is up. Yellow appears nowhere else: the chain's blue is what every
other chain surface uses, and a second yellow state would make the mode indistinguishable from a
warning.

The mode chip **outranks the version** in the footer, the opposite of the chain chip's rule. The
versions are static for the session; an armed mode is one keystroke from changing the plan, so a
footer that hid it to keep `sing-box … · xray …` visible would hide the explanation of the key the
user is about to press. When the two cannot both fit, the versions go.

The count follows: `ChainFooter::Active { chains, mega }` renders `CHAIN ACTIVE (N+M)` when `M > 0`
and the old `(N)` otherwise. `M` is `ChainSnapshot.mega.len()` — the **applied** chains, not the
aggregate `SlotStates.mega`, because a child that failed is absent from the list and must not be
counted as up (`ADR-0241`).

### 6. The map grows one node, and the table one mark

`ChainMap` appends one route per applied chain: `You → primary → AUX → AUXM → destination`, with the
same `host:port` labels as the four-node routes, and a note that names the exit as the node the
destination sees. The `m` window's channel list labels a third-level row `MEGA`, prints
`· via <parent port>` and the row's own endpoint, which is the port a client dials.

The server table marks the roles `*` Primary, `-` AUX, `^` third-level, `=` LAN-shared. The role is
read from the **plan** (`RuntimeConnection::parent_port`): an `AppliedConnection` carries only
`primary`, so a child and an AUX channel are indistinguishable in the snapshot.

Readiness is the child's **own** chain, not the `RuntimeSlot::Mega` aggregate. `SlotStates.mega` is
`Degraded` as soon as one of several planned chains failed, and reading it per row would blank the
sibling that did start — exactly the row a user needs after a partial failure. `UiState::
connection_ready` therefore asks `ChainSnapshot.mega` for a third-level row (server and port), the
Primary slot for the Primary and the AUX slot for a channel. That is also why a `^` row and its `m`
window line disappear together when its process does.

The same per-chain fact gates `shift+o`: pointing the machine's system proxy at a third-level exit
whose chain did not start is refused with "the third-level chain is not observed ready", rather than
writing the OS proxy at a port nothing answers.

`Enter` on a third-level row is **refused**, with a notice naming `shift+m`. `Enter` makes a row the
Primary, and one server holds one role, so promoting an exit would dismantle its chain — with a
confirmation that talks about an AUX switch. The mode is where a third-level role moves or ends.

### 7. Replacing an AUX says what it rebuilds

`shift+<n>` on another row while the channel carries children raises
`ChainIntercept::AuxRebuilds { port, children }` — a confirmation, not a refusal. The chains enter by
port, the port keeps its number, and the next apply rebuilds each child against the incoming node;
an exit that cannot sit behind it is refused by the daemon and stays down. `M-10`'s QUIC warning and
the ordinary AUX confirmations are checked after it, because it is the sharper fact.

Two existing prompts learned about the third level, because a warning that lists only the second one
is now incomplete:

- turning the chain off (`shift+c`) names the exits that hang off the AUX set, once with their
  count, and adds the TUN only when the TUN actually rides one of those exits;
- `+` and `shift+<n>` outside the mode still leave a third-level row alone: the AUX key refuses it
  (`ServerHoldsMegaRole`, naming `shift+m`) rather than silently dismantling a working chain.

## Consequences

- Easier: the whole feature is reachable with two keys and nothing else, and the mode cannot outlive
  the channel it names.
- Easier: the footer, the table and the map all read the same two facts — the plan's `parent_port`
  and `ChainSnapshot.mega` — so they cannot disagree about which row is a third-level exit.
- Harder: the footer now has two claims on its right edge, and the mode wins. On a narrow terminal
  the versions disappear while the mode is armed; that is deliberate and recorded here.
- Harder: `shift+<n>` has three meanings now (AUX, zapret exit, third-level) and the order of the
  checks is the guard. `perform_action::ToggleAuxPinned` states it, and a regression would add an AUX
  channel where the user asked for an exit.
- Not decided here: a QUIC caveat for an **attach** (`mega_support` warns, but the attach has no
  modal to put it in; the daemon still refuses an unsupported child). A later iteration may add one
  to the confirmation.
- Verified live: `crates/neko-control/tests/mega_live.rs` (recipe `just mega-live`) starts four real
  `sing-box` processes — three `shadowsocks` servers on loopback and the product's own
  Primary/AUX/third-level — builds the chain through the real `AppService`, and carries a real HTTP
  request through the third-level port. Removing the chain closes the port and leaves the AUX
  channel running. The destination is local, so the run needs no internet; the hops are real
  protocols over real sockets, so a mis-wired hop fails the request. WARP as a hop is `ADR-0244`'s
  scope and is not part of this run.
- Not decided here: live per-chain traffic and flow attribution. Each chain has its own clash
  controller, and `runtime_flows` still reads only the Primary, the AUX and the TUN controllers, so
  a third level's flows are absent from the `m` window and from the traffic totals.

## Alternatives considered

- **Persist the mode.** A restart would re-arm a mode the user cannot see the reason for, and
  `ADR-0237`'s channel may be gone. Session state is the honest scope.
- **Store the parent's `ServerId`.** Replacing the AUX — the gesture the mode exists to survive —
  would disarm it.
- **Keep the mode armed behind a confirmation.** A confirmation modal swallows keys; the next number
  would do nothing, and the chip would claim otherwise.
- **Paint the whole footer yellow (or the chip while not armed).** The maintainer asked for the mode
  only, and `ADR-0037` wants the text, not the colour, to carry the state — which the chip's words
  do.
- **Count `SlotStates.mega`.** It is an aggregate: with one chain up and one failed it says
  `Degraded`, and `(N+2)` would count a chain that is not there.
- **Read the role from the applied snapshot.** It is not there; adding it would change the wire for a
  fact the plan already carries.
