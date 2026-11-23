# ADR-0246 — The mega-chain mode is a context, and only two facts end it

**Status:** Accepted (iteration 94).
**Date:** 2026-11-23
**Related:** `ADR-0243` (the mode), `ADR-0239` (the four gestures), `ADR-0037` (a state must not be
shown as a colour alone), `crates/neko-tui/src/state.rs::reconcile_mega_control`,
`crates/neko-tui/src/reducer.rs::Action::MegaChainControl`,
`crates/neko-tui/src/app.rs::mega_gesture`, `crates/neko-tui/src/render.rs::header_mode`,
`crates/neko-tui/src/table.rs::fit_result_cell`, `crates/neko-runtime/src/singbox/compiler.rs::compile_mega`.

---

## Context

Iteration 92 shipped the mode with a deliberately short life: `ADR-0243` ended it on `Esc`, on a
second `shift+m`, on **any number**, on **any window opening** and on entering the `Zapret` view.
The maintainer tested the feature and reported four things about that contract:

1. switching groups drops the mode, which is wrong: the mode names a channel, and a group is a
   table the channel is not in;
2. with the mode armed the whole **title bar** should turn yellow, and that colour must win over the
   other state colours (TUN red, system-proxy blue, SOCKS green, the channel and idle greys);
3. `shift+m` on a row that is not a connected second-level AUX answers with a footer line, but the
   prerequisite needs a window — the footer is gone before it can be read;
4. the mode must not leave **by itself**, and it should end on `shift+m` anywhere or `Esc`. In
   testing it also ended where the user had done nothing to end it.

The last point is the design error: the mode is a **context for the next numbers**, and a context
that a group switch, a confirmation or a finished gesture takes away is one the user has to rebuild
before every action. The maintainer's own workflow — arm once, then `shift+1`, `shift+2`, `shift+3` —
was three disarmings long.

The same test round found a second class of defect in the table: a long `test result` cell was not
fitted at all, so a chained measurement pushed its `⇉` past the column edge with no ellipsis. The
iteration-93 fit covered the address, the name and the strategy name but not the one cell whose
suffix is a fact about the chain.

## Decision

### 1. The mode is sticky; only `Esc` and `shift+m` end it by hand

`mega_gesture` no longer clears `mega_control`, and `reduce_local` no longer clears it when a modal
opens. A number acts and leaves the mode armed. A group switch (`[`/`]` or the manager) leaves it
armed. A confirmation, the help screen, the `m` window and an import preview leave it armed, and it
is still armed when they close. `Esc` on the main screen and a second `shift+m` — on any row — end
it, and both say so in the footer.

A refused number keeps the mode too, and its notice names the channel it is still armed on:
`<reason> · the mode is still armed on :2082 · Esc leaves it`. The refusal is about the row, not
about the channel.

### 2. Two facts end it automatically, and both say "arming off" and why

The mode is a promise about a **channel** and about what a **number** means. Two changes break one
of those promises and cannot be survived:

- **the `Zapret` view is entered**: its numbers select strategies, and `cursor_id` names a server row
  the user cannot see;
- **the named AUX channel leaves the plan**: chain off, the channel disconnected, or a restore that
  replaced the plan.

The maintainer confirmed both. Each writes one footer flash:

```text
third-level chain arming off · <reason> · press shift+m to arm it again
```

The wording says what was turned off (the arming, not the chain), the reason, and the key that
restores it. Nothing else — not a window, not a group, not a number — ends the mode.

### 3. The armed mode owns the title bar's colour

`header_mode` checks `mega_control` **first**, before the TUN, the system proxy, the SOCKS rung and
both greys. It returns `HEADER_MEGA_SURFACE` (a dark yellow, the same family as the other surfaces)
with `theme::YELLOW` as the accent. A red TUN bar under an armed mode would leave the screen saying
"TUN" while the next digit changes a chain; the mode is the context of the screen, so it is the
bar.

This is a surface, not a second badge: the footer keeps its yellow chip naming the channel, and the
header makes the whole screen unmistakable. `ADR-0037` still holds — the chip's words carry the
state, the colour only makes it legible at a glance.

### 4. A failed arming is a modal, not a footer line

Every `shift+m` refusal raises `ModalState::MegaWarning` — the variant `MegaNeedsChain` became,
because "chain mode is off" was only one of its five subjects. Each body names the sequence that
fixes it:

| Cursor / state | Title | What the body asks for |
|---|---|---|
| chain mode off | `Chain mode is off` | `shift+c`, then a Primary and an AUX |
| a plan not applied | `Chain mode is not running yet` | connect the Primary and an AUX |
| the `Zapret` view | `The Zapret view has no AUX channel` | `]` back to a group |
| no row | `No server under the cursor` | move onto the AUX row |
| a third-level exit | `A third-level exit is not a channel` | its AUX row |
| the Primary | `The primary is not a channel` | `+`/`shift+<n>` makes an AUX |
| a row with no channel | `This server has no AUX channel` | connect it with `+`/`shift+<n>` |

`Enter` and `Esc` close it; nothing is confirmed. A warning that needs three keys is not a
one-second footer line.

### 5. The tester's report is fitted, and the chain mark is reserved

`server_table` fits the `test result` and `traffic` cells with the columns it actually lays out
(reading them from the **end** of the vector, so `svc`/`colo` cannot shift the wrong index). The
result is not fitted as one string: `fit_result_cell` reserves the two cells of ` ⇉` and fits the
measurement to `width - 2`, so a long report reads `1234ms ↓56.… ⇉` rather than losing the arrow to
the ellipsis. A row that did not run through a chain uses the ordinary fit.

### 6. A third-level exit is shared like any other connection

`share_lan` is a field on `RuntimeConnection`, and a third-level child is a `RuntimeConnection`.
`compile_mega` already moved its inbound to `0.0.0.0`; the claim is now pinned by a compiler test
and by the live run, which toggles `_` on the exit, asserts the applied connection is
`0.0.0.0:port` with `share_lan = true`, carries a request through it, and turns it off again. The
table needed no change: `connection_marker` already reads `=` before `^`, so a shared third-level
row shows `=` like every other shared channel.

### 7. The live harness ends what it starts

`mega_live` now calls `stop_runtime` at the end, and its shadowsocks farm refuses the `BASE` and
`CONTROLLER` windows when it draws free ports. Both were harness defects: a passing run left the
embedded Primary and AUX alive, and the next run then failed `PortBusy` on `24080` before the chain
existed. The product's own quit path was already correct — `stop_runtime` stops every third-level
child before the AUX and the Primary — and the live run exercises it.

## Consequences

- Easier: arm once, add as many exits as the channel has slots; a window or a group read no longer
  costs the arming.
- Easier: the screen says which state owns it. The title bar is yellow exactly while a digit will
  change a chain.
- Harder: the mode can be armed while a modal is up, and the modal swallows the numbers. That is
  deliberate — the mode is not lost, and closing the window returns the numbers to it. The footer
  chip is still visible behind the modal's contour.
- Harder: entering the `Zapret` view is now a visible loss of the mode, so its flash has to be clear
  about the reason and the way back; that is decision 2's sentence.
- Must be maintained: `reconcile_mega_control` is the only automatic exit and it owns exactly two
  reasons. A third one would have to be a fact that makes the numbers meaningless, not a preference.
- Not decided here: whether `shift+m` should work **inside** a modal. It does not today, because the
  modal owns the keys; `Esc` closes the modal first and the main-screen `Esc` then ends the mode.

## Alternatives considered

- **Keep "one number, one act" and re-arm automatically after an add.** Auto-arming would be a
  gesture the user did not make, and it would revive a channel they may have finished with.
- **End the mode on a group switch and call it a context change.** The channel is not in a group;
  the mode is a fact about the plan, and the table is a view. That was the reported defect.
- **Paint only the header's accent yellow.** The maintainer asked for the background, and an accent
  on a dark grey field reads as one more control, not as the screen's context.
- **Keep the footer notice for a failed arming.** It vanishes in a second, and every body here is a
  sequence of keys; the modal is the only surface that survives being read.
- **Fit the whole result string and accept the lost arrow.** The arrow is the only mark that
  distinguishes a chained measurement from a direct one; losing it exactly on the rows with the most
  data is the worst case.
- **Treat third-level LAN sharing as a new feature.** It is the existing field on the existing
  connection type; only the proof was missing.
