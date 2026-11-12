# ADR-0200 — the system proxy dials a channel, not only the Primary

**Status:** Accepted (iteration 71).
**Date:** 2026-11-12
**Related:** `ADR-0169` (the TUN exits through a port, not a server), `ADR-0008` (a proxy we set is
a proxy we put back), `ADR-0042` (a zapret strategy is AUX-only), `ADR-0138` (one server, one role),
`ADR-0166` (a start restores what the daemon last saw), snapshot handbook §9.5 (`SP-1`…`SP-4`).

---

## Context

**What the system proxy is, in this product.** It is not a tunnel either. It is an OS setting that
tells every application on the machine to dial a **SOCKS endpoint**, and the program already had the
right shape for it: `enable_system_proxy_on_applied_primary` resolves the Primary's `socks_addr`,
proves its slot is observed ready, records the OS state it is about to overwrite, applies
`backend.apply_socks(host, port)`, and journals both states so `disable_system_proxy_owned` can put
the machine back if the proxy was ours.

**What the endpoint was.** Always the Primary's. An AUX-only runtime — the model `ADR-0138` and the
`+`/`shift+<n>` keys established — therefore had to have a Primary resolved before `o` could work,
which the service does by promoting the remembered selection (`ensure_primary`). That is fine for
`o`: the key is about the machine, and "the machine's proxy goes through the Primary" is a complete
sentence.

**The request.** The same gesture the TUN already has, for the proxy: `shift+o` points the OS proxy
at the **server under the cursor's AUX channel**, so an application can be sent through a server that
is not the Primary. `o` keeps its meaning and keeps dialling the Primary.

## Decision

**1. The AUX channel is the endpoint, and nothing new is bound.**

An AUX channel already owns a SOCKS listener (`aux-socks-in-N` → `aux-proxy-N`, no split rules), and
the platform backend already accepts an arbitrary SOCKS `host:port`. So `shift+o` is a change of
**which endpoint** the same write uses, not a second mechanism: the TUN's argument applies verbatim —
the channel's reachability is the endpoint's reachability, and the channel's choice of exit is the
channel's.

**2. The enable path has one implementation.**

`enable_system_proxy_on_applied_primary` and `set_system_proxy_aux` differ only in how they resolve
the endpoint, so the journal-record/apply/announce half is `enable_system_proxy_on_endpoint(runtime,
endpoint)`. A second copy would be a second place to forget the journal, and a proxy the user cannot
get rid of is exactly the failure the journal exists to prevent (`ADR-0008`).

**3. `o` and `shift+o` are one gesture once the proxy is up.**

`shift+o` turns an **already-on** proxy off, whichever endpoint it had, and otherwise points it at the
cursor's channel — the rule `ADR-0169` decision 3 fixed for `t`/`shift+t`. Moving a live machine-wide
dial must not be a silent side effect of pressing a key twice.

**4. The port is resolved by the service, from the applied snapshot.**

The client sends a `ServerId` (`SystemProxyAuxAction`), never a port: the AUX slot's port is the
coordinator's, and the refusal — "this server has no AUX channel" — has to be the same sentence for
a remote caller and for the TUI (`CD-19`). The TUI resolves the same port only to **preview** the
confirmation's numbers and to decide between the confirmation and the refusal; the service is what
decides.

**5. A channel that is applied but not observed ready is refused.**

`runtime_slot_is_ready(runtime, RuntimeSlot::Aux)` is the last check before the OS write. The header
may say the AUX slot is running while the supervisor has not observed it; pointing the machine's
proxy at a listener that is not proven to accept is the one outcome worse than refusing, because every
application on the machine would inherit the failure at once.

**6. The confirmation is a modal, and the refusal is a modal.**

As with `shift+t`, the key carries a row and moves a system-wide setting, so `Enter` is asked for.
The refusal names `+` and `shift+<n>`, because the fix is two keystrokes away. Both are their own
`ModalState` variants rather than a reuse of the TUN pair: the plane being moved is the sentence the
user must be able to read at a glance.

**7. The layer still restores a Primary proxy.**

A saved layer describes the plan — Primary, AUX set, TUN slot — and the system proxy was never part
of it: `SP-3`/`F-04` restore the proxy at the Primary deliberately, so a restore cannot promote a
server the layer never described. This iteration does not change that, and it does not add a slot to
`RuntimeLayer`: an AUX proxy is a live choice, not a saved one. That is a limitation, and it is
recorded rather than hidden.

## Consequences

- `shift+o` works on exactly the rows that `shift+t` works on (an AUX member), with the same two
  refusals and the same "already on means off" rule, so the two gestures need one sentence to teach.
- No new port, no new engine, no new inbound and no schema change: the wire gains one route and one
  payload, the service gains one method and one shared endpoint helper, the TUI gains one action, one
  mapping and two modals.
- The opinionated part: the OS proxy now has a second possible target, so `m` and the header must keep
  saying **which** endpoint is live — `SystemProxySnapshot.endpoint` already carries it, and the
  journal records it, so the information existed; nothing new had to be stored.
- A restore re-points the proxy at the Primary (decision 7). A user who wanted the AUX target to
  survive a restart must press `shift+o` again. This is the same trade `ADR-0169` refused to make for
  the TUN by storing a slot, and the difference is stated: the TUN is part of the plan the layer
  saves, the proxy is part of the machine's state the journal restores.
