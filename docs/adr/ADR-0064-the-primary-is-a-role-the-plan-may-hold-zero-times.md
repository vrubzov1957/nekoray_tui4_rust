# ADR-0064: The Primary is a role the plan may hold zero times

Status: Accepted
Date: 2026-10-01

Relates to: **ADR-0047** and **ADR-0059** (the AUX pool, and its displacing occupants). Those decide which
port a channel gets; this one decides whether a plan can consist of AUX channels alone, and what
`toggle_aux` is allowed to do to the role.

## Context

The user:

> Bug — if the primary is not connected and we enable aux, then instead of enabling aux the selected
> server is set as primary. Think about how to do this properly, architecturally, for us — and what the
> header should look like when there is aux but no primary (we thought a slightly lighter grey — i.e. yet
> another header colour state).

`AppService::toggle_aux` opened with

```rust
if current.applied.connections.is_empty() {
    return self.connect_primary(server_id).await;
}
```

so with nothing applied, `+` / `shift+<n>` on a server row **promoted** it to Primary on the base port
instead of putting it on an AUX slot. The shortcut reads as a convenience — "the first connection is the
Primary" — and it is wrong for a key that names a slot: `shift+1` means `base+1`, and the user got `base`.

Removing the shortcut was not enough, because the plan model could not *express* the state it would
produce. `DesiredRuntime::normalize` **forced** index 0 to be the Primary:

```rust
let primary_pos = self.connections.iter().position(|c| c.primary).unwrap_or(0);
self.connections.swap(0, primary_pos);
for (index, conn) in self.connections.iter_mut().enumerate() {
    conn.primary = index == 0;
}
```

and `toggle_aux`'s own final loop repeated the rule. Everything downstream assumed the conflation:
`compile_plan` read `connections[0]` as the Primary, `compile_aux` iterated `.skip(1)`,
`preserve_role_ports` / `assign_missing_ports` treated `connections[0]` as the role port, and
`apply_runtime` wrote `primary: idx == 0`. An AUX-only set was not representable, and the shortcut was what
hid that.

## Decision 1 — `normalize` preserves the role instead of inventing it

`DesiredRuntime::normalize` now moves a flagged member to the front **if one carries the flag**, and
otherwise leaves the order alone and promotes nothing. The list order stays "Primary first when there is
one", because that is what every reader assumes; what changes is that "there is one" becomes a question
rather than an axiom. The role is held **zero or one** times.

The type answers the question through three accessors, and every reader that wrote `connections[0]` now
asks one of them:

* `primary() -> Option<&RuntimeConnection>`,
* `aux() -> impl Iterator<Item = &RuntimeConnection>`,
* `has_primary() -> bool`.

The compiler renders a Primary slot only when `primary()` is `Some`, and `compile_aux` iterates `aux()` —
with the Primary held zero or one times, `.skip(1)` would drop a real AUX channel on an AUX-only set. The
coordinator's `preserve_role_ports`, `assign_missing_ports`, `apply_runtime` connection mapping and the
Xray guard all read the role too.

## Decision 2 — the ceiling is the block, not a flat 16

A plan may hold at most one Primary plus `ports::AUX_SLOTS` auxiliaries, which is exactly one member per
port in the distribution block. The old flat `> 16` check let a plan with no Primary hold sixteen AUX
connections and bind a sixteenth port the block does not have. The check is now against the block, and
`toggle_aux` reports `ConnectionLimit` at the same ceiling, so the model and the port namespace cannot
disagree.

## Decision 3 — `toggle_aux` never changes the role

The shortcut is removed, and so is the promotion-on-removal it shared a shape with: dropping the Primary
member leaves an **AUX-only** set rather than quietly promoting another member into the role. Promotion was
the other half of the reported defect, and the role now moves only when the user names the server that
should hold it — `Enter` / `connect_primary`, which is a role action, not a slot action.

## Decision 4 — the planes that need a Primary **resolve one**; `compile_plan` still refuses the plan

TUN is carried by the Primary's config (`single_config(..., tun_bridge_port)`), and the system proxy dials
the Primary's port. So both need a Primary. The first cut of this change made both **refuse** an AUX-only
set, and that was wrong: it lost behaviour the empty-runtime path already had. Before AUX-only existed,
"nothing is connected" was the only state with no Primary, and enabling TUN on it started the **persisted
selection** — `profile.selected_server_id`, what the last connected server left behind, which survives a
restart. Allowing AUX without a Primary added a second such state, and refusing it told a user with an AUX
channel up to "connect a Primary first" when they had asked for the one action that *needs* one.

So both actions now **resolve** a Primary through one shared helper, `ensure_primary`, with the precedence
the empty case always used:

1. the persisted selection — promoted if it is already in the set (its AUX slot becomes the role port) or
   added if it is not;
2. otherwise the first connection already up, promoted ("whatever was connected");
3. otherwise the caller's own refusal ("select a server before enabling TUN / the system proxy").

A promoted connection's `socks_port` is cleared, so the role is placed on the block's **base** port by the
coordinator rather than keeping the AUX slot number it held. `ensure_primary` returns `Ok(false)` when it
resolved nothing, so the sentence differs per action while the rule stays one function.

The system proxy keeps its second refusal — `Primary SOCKS is not observed ready` — for a Primary
connection that *exists* but is not up, which is a different state from "there is none".

`compile_plan` still refuses a plan that enables TUN with no Primary ("TUN requires a Primary
connection"), because it is a pure function reachable with a plan that never went through `toggle_tun`;
the resolution belongs at the action that can read the persisted selection, not at the compiler.

## Decision 5 — the header's sixth state is a lighter grey

`header_mode` had five states keyed by `tun_active()` / `system_proxy_active()` / `primary_active()` /
`selected_id`. An AUX-only runtime has `primary_active() == false`, so it fell through to `SERVER SELECTED`
or `RUNTIME OFF` — the screen said nothing was running while a listener was up. The sixth state is decided
by a new predicate, `UiState::aux_only_active()` = `!primary_active() && runtime_slot_ready(Aux)`:

* its own label, `AUX`, so it names what is actually up;
* its own surface, `theme::HEADER_AUX_SURFACE` — a deliberate step **lighter** than `HEADER_IDLE_SURFACE`,
  which is the requested "yet another colour state", and the only thing distinguishing it from idle at a
  glance;
* `neutral: true`, because there is no mode colour to borrow, so the runtime controls keep their neutral
  palette.

## Consequences

**Positive.** The reported gesture does what it says: `+` and `shift+<n>` touch the AUX set and nothing
else, and the header describes an AUX-only runtime instead of denying it.

**Positive.** The model and the port block agree by construction (decision 2), and every reader that used
to assume `connections[0]` is a role lookup now.

**Negative.** Removing promotion-on-removal is a behaviour change for a user who pressed `+` on the
Primary expecting another member to take over. The role is now explicit (`Enter`), which is the point, but
it is a change.

**Neutral.** `AppliedConnection.primary` is still written on the applied snapshot, now from the plan's flag
rather than the index; every existing reader of that field is unaffected.

## References

* `crates/neko-domain/src/runtime.rs` — `normalize`, `primary`, `aux`, `has_primary`, and the role tests.
* `crates/neko-runtime/src/singbox/compiler.rs` — optional Primary, `aux()` iteration, the TUN refusal.
* `crates/neko-runtime/src/coordinator.rs` — role-aware preservation/allocation, the applied mapping, the
  Xray guard.
* `crates/neko-control/src/app.rs` — `toggle_aux` (no promotion, block-sized ceiling), `toggle_tun`.
* `crates/neko-tui/src/state.rs` — `UiState::aux_only_active`; `crates/neko-tui/src/render.rs` and
  `theme.rs` — the sixth header state.
* ADR-0047, ADR-0059 (the pool), ADR-0063 (the block's base port).
