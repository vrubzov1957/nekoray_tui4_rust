# ADR-0205 — A wildcard listener is a channel, and the acquire form draws only the rows its arm uses

**Status:** Accepted (iteration 75).
**Date:** 2026-11-19
**Related:** `ADR-0104` (the acquire modal), `ADR-0109` (its cursor list), `ADR-0169` (a TUN target
is a port), the `share_lan` bind in `crates/neko-runtime/src/coordinator.rs`, `ADR-0203` (the `Via`
row introduced in iteration 74).

---

## Context

**The reported symptom.** In a chain run with one Primary and three AUX channels, the `Via` row of
`a` offered only the zapret exits. Not even the Primary's `:2080` appeared. The live plan on the
maintainer's machine named the reason: all four connections carried `share_lan: true`, and the
coordinator writes a shared connection's `socks_addr` as `0.0.0.0:<port>`. The list was built with
`SocketAddr::ip().is_loopback()`, so every one of them was filtered out.

That filter encoded the wrong fact. **A wildcard bind is reachable at `127.0.0.1:<port>`**; that is
what binding `0.0.0.0` (or `::`) means. `_` publishes a listener to the LAN and does not stop it from
serving this machine. The list should refuse the addresses this machine cannot dial — a socket pinned
to a *specific* foreign interface — not the ones it can.

**The second symptom, in the same modal.** `Path` was drawn on both arms of the form. On the
generate arm it was an inert sentence ("a generated profile reads no file"), and the maintainer
reported it as an always-empty row left over from the old model. The import arm has the mirror case:
`Via` says it has nothing to route. A row that never does anything is not a stable layout; it is a
control that lies about being one.

## Decision

**1. The selector offers every listener this machine can dial.** `UiState::warp_via_ports` accepts a
loopback **or an unspecified** address, maps both to the `127.0.0.1:<port>` the registration actually
dials, and skips only a listener bound to a specific non-loopback interface. Running zapret exits are
added from the corroborated exit list as before. Duplicates are still collapsed, and a selection
whose listener stopped still reads as `—`.

**2. The form is built from the rows its arm uses.** `Source` and the action row are common;
`Generate` draws `Transport` and `Via`, `Import` draws `Path`. `Tab`/`Down` and `Shift+Tab`/`Up` walk
that visible set with the same wrap as every other list. `Enter` on `Source` is how the user changes
arms, so nothing becomes unreachable. A stale row index (state edited by hand, or a reopened modal)
lands on `Source`, which is always drawn.

**3. The reason is the model, not the renderer.** The list is still derived on every draw from
`applied.connections` and the exit status; no port is remembered. The test pins a loopback listener,
a wildcard listener, a specific foreign listener and a zapret exit in one plan, so the old filter
fails it.

## Consequences

- A user who shares a channel on the LAN can still send the Cloudflare registration through it, and
  through the Primary in chain mode.
- A listener bound only to another interface is still not offered: dialling `127.0.0.1` would not
  reach it, and offering it would be the same false promise in the other direction.
- The modal has two shapes rather than one. That is visible, deliberate, and cheaper than two inert
  rows that teach the user to ignore the form.
