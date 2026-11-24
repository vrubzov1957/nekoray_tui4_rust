# ADR-0248: a third level carried by a sidecar hops through its parent

**Status:** accepted
**Date:** 2026-11-24
**Iteration:** 96
**Supersedes:** `ADR-0240` decision 5 (a sidecar-backed child is refused) and its open question
"how the control layer obtains the internal port for a sidecar-backed child".

## Context

`ADR-0240` gave every third-level chain its own process: a public SOCKS listener on `308n`, the
node's outbound with `detour: chain-hop`, and a hop into the **parent AUX's** `mega-in`. It also
refused any child whose node is carried by a sidecar — Xray, `sing-box-lx`, WARP — because the hop
has to live **inside the sidecar's own config** (`sockopt.dialerProxy` for Xray, `detour` for
`sing-box-lx`), and the internal port did not exist at the moment the sidecar was rendered.

The maintainer hit that refusal on a real chain: WARP Primary, an ordinary AUX, and a `VLESS-lx`
third level. `shift+<n>` answered

```
the third-level node on port 3081 is carried by a sidecar; its hop into the parent AUX is not wired
yet (ADR-0240)
```

and the chain could not be built at all.

Two facts made the refusal a sequencing problem rather than a protocol one:

1. every sidecar renderer already accepts a `ChainHop` and places it on the sidecar's own dial
   (`sidecar::render`, `ADR-0203`, `ADR-0209`, `ADR-0210`, `ADR-0212`);
2. `Control::load_runtime_specs` already iterated **every** `desired.connections` — third-level
   children included — and passed them the AUX hop, which names the Primary's `chain-in`. A child
   started that way would skip its parent AUX entirely.

The port itself is chosen inside the coordinator's apply (`assign_mega_in_ports`), which runs
*after* control has rendered and started the sidecars. That order is deliberate and stays: it is what
makes the plan's loopback dials live at start-up.

## Decision

**The control layer reserves the `mega-in` map before it starts any sidecar, and the sidecar carries
the hop.**

- `RuntimeHandle::reserve_mega_in` (new `Command::ReserveMegaIn`) runs the same allocator, with the
  same memory, that the apply will run. Nothing is bound: it answers "which port would this child be
  given" and remembers it. The apply that follows calls the same allocator and therefore sees the
  same numbers — one writer, and control serialises its applies.
- `AppService::apply_runtime` reserves once, before `load_runtime_specs`, and `load_runtime_specs`
  hands every member **its own** hop: the Primary none, an AUX the Primary's `chain-in`, a
  third-level child its **parent AUX's** `mega-in`. A chained child whose internal port is unknown is
  a member that cannot be started; it is never started un-hopped.
- `compile_mega` accepts a sidecar child: the spec it receives is the bridged loopback SOCKS dial, so
  the slot's outbound is that dial, with no `detour` of its own and no `chain-hop` outbound. The
  entry into the parent already happened inside the sidecar; a second one would send the loopback
  dial through the chain and back.

The traffic path is unchanged in shape: `app → child's public listener → child's sidecar → parent
AUX's mega-in → parent's outbound (its sidecar when it has one) → Primary's chain-in → internet`.

## Alternatives

- **Keep refusing and say "use a sing-box node for the third level".** The maintainer's node is a
  `VLESS-lx` shape stock sing-box cannot run, and a third level is exactly where a second engine is
  most useful. Refusing a working topology is not a safety property.
- **Bridge the sidecar without the hop and rely on the machine's TUN.** The sidecar's dial would be
  captured by the Primary's TUN and leave through the **Primary only**, silently skipping the parent
  AUX. That is a different chain than the user asked for, and `ADR-0240` rejected it for the same
  reason.
- **Put the hop on the child process's SOCKS outbound (`detour` on the loopback dial).** The child
  process would reach the sidecar through the chain, and the sidecar would then dial the node
  **directly** — the leak the chain track exists to prevent.
- **Derive the `mega-in` port from the child's public port.** Deterministic and sequencing-free, but
  it puts a listener on arithmetic rather than on a probe, and `ADR-0240` already rejected the
  collision risk.
- **Move `mega-in` allocation into the control layer entirely.** It duplicates the allocator's memory
  and its `PortBusy` policy in a second writer; the reserve command keeps one.

## Consequences

- Easier: a third level may use any engine the product supports, which is what "a third level is its
  own process" promised in the first place.
- Easier: the AUX hop and the child hop share one function (`member_sidecar_hop`), so the three roles
  cannot drift into two copies.
- Harder: `apply_runtime` now has one extra round trip to the coordinator before it loads specs. It is
  in-process, unbounded by I/O, and only does work when a chain with children exists.
- Must be maintained: the reserve and the apply must keep using the same allocator and memory. A
  second allocation site — or a caller that applies without reserving — would let the plan and the
  sidecar disagree about the port; the compiler refuses a child without one, so the mistake fails
  closed rather than leaking.
- Verified by: `chain_golden::a_sidecar_backed_third_level_dials_its_sidecar_and_keeps_the_chain`,
  `app::tests::a_member_hops_to_its_own_level_a_child_without_a_port_is_refused`, and the existing
  `a_third_level_adds_a_mega_in_to_the_parent_aux`.
- Not verified live in this iteration: the maintainer's `VLESS-lx` third level needs their real nodes;
  the plan shape is what the tests pin, and a live run is the manual step in the report.
