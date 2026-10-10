# ADR-0136 — the chain surface: one view-model, English texts, a snapshot-derived map, and a token checked first

**Status:** Accepted (iteration 47)
**Date:** 2026-10-10
**Numbering:** the chain handbook reserves ADR-0124…0133 for the chain decisions it names; 0134 and 0135
belong to the WARP consolidation. This ADR records the decisions PR B's first half makes, which the
handbook did not name one.
**Introduced by:** the chain implementation handbook §3.5 (PR B), §4.2 (the snapshot and the API), §7
(the interface), `CD-17`, `CD-19`, `R8`, `R15`, and `ADR-0037`.

---

## Context

PR A gave the daemon a chain. PR B is the surface, and the handbook fixes most of it: `Shift+C` (§7.1),
a footer colour plus a sentence (§7.2/§7.3), a chain map in the `m` window (§7.4), the confirmations
M-1…M-10 (§7.5), and `POST /v1/runtime/chain` with `{"enabled", "expected_generation"}` (§4.2).

Four things the handbook leaves open — or states in a way the codebase cannot take literally — were
decided while building it, and one defect in PR A surfaced the moment the surface was exercised.

## Decision

1. **The chain surface is one pure view-model.** `crates/neko-tui/src/chain_view.rs` derives the footer
   state, the button state, the map and the three confirmation bodies from a
   `neko_domain::RuntimeSnapshot` plus a **name lookup** — the one fact a snapshot cannot carry. It reads
   no client, no process and no clock, so every state §7.3 and §7.5 names is testable without a terminal.
   This is what `R8` asks for: the daemon answers, the view presents, and no second place decides.

2. **The handbook's UI texts are the content, not the language.** §7.3 and §7.5 are written in Russian
   because the handbook is. The product's interface is not: there is no Cyrillic string anywhere in
   `neko-tui`, and introducing the first one would make chain the only subsystem that speaks a different
   language from the window it lives in. The texts are rendered in the product's language, with the same
   facts in the same order — the footer still names the state in words (`ADR-0037`), and M-2 still names
   the restart, the broken chain and the address disclosure. The handbook's own terms (`chain-in`,
   `detour`, `dialerProxy`) appear in neither, which is `R15` and is asserted by test.

3. **The map is derived from the snapshot, not from `/v1/runtime/flows`.** §4.2 says the chain map in
   the `m` window comes from the flows endpoint with a `chain_member` field per row. This iteration takes
   the other route: `ChainSnapshot` already carries `members` (the coordinator fills it from the plan
   whenever a chain is applied), so the map is a pure function of a fact the UI already receives — no new
   wire field, no new runtime bookkeeping, and nothing to keep in sync. The two describe different things,
   and the plan is the one a map is about: `flows` describes **sockets**, so a member whose connections
   happen to be idle would vanish from its own map.

4. **The generation token is optional, and it is checked first.** `ChainAction { enabled,
   expected_generation: Option<u64> }`; `None` means "apply to whatever the plan currently is", which is
   legal because the daemon is a trusted local channel (`CD-19`) and a one-shot CLI has no generation to
   quote. The check runs **before** the no-op shortcut: a command that asks for the state already in
   effect is still refused when its token is stale, because "nothing to do" and "you are looking at an
   old plan" are different answers and only one is safe to give silently. The refusal carries the current
   generation in `current_revision`, so a client can rebuild without a second read.

5. **`S-A` is implementable: the intent may be set with nothing connected.** PR A's `set_chain` always
   went through `apply_runtime`, and `DesiredRuntime::normalize` refuses `socks_enabled` together with an
   empty connection list — so **turning chain on an idle machine failed** with `InvalidArgument`, which is
   exactly the state the handbook's M-1 exists for. `set_chain` now derives `socks_enabled` from the plan
   (`!connections.is_empty()`) instead of carrying it over. With a connection present the flag is
   unchanged, so this is not a second rule about `socks_enabled`; it is the empty case, which the model
   already says cannot have SOCKS on.

## Consequences

- One module owns the chain surface's text, so the footer, the button, the map and the three modals cannot
  disagree about what a state is called. The tests are string assertions and rendered-buffer assertions,
  and they cover every state §7.3 names.
- The interface stays one language. A future localisation would translate `chain_view.rs` and the other
  view modules together, which is a decision about the whole product and not about chain.
- No `chain_member` field is added to the flows wire type, so nothing in the runtime has to learn what a
  chain member is in order to describe a socket.
- The stale-token contract is the one the TUI already needed and that did not exist: `§5.4` says the TUI
  sends a command with `expected_generation` and rebuilds the modal on `StaleRevision`, and before this
  iteration there was no runtime mutation that accepted one.
- `S-A` works. The defect was found by `chain_slice.rs` — the `AppService` harness PR A's own exit
  criterion asked for and did not have — which is the argument for the harness in one sentence.

## Alternatives rejected

- **Building the modal bodies inside `render.rs`.** The texts depend on the snapshot (is a Primary in the
  plan? is the chain applied?), so a render-time composition would change the text under the user's
  cursor, and it would put a chain decision in the renderer (`R8`).
- **Keeping the handbook's Russian strings verbatim.** It would make one window of the interface a
  different language from every other, and the handbook's own §7.6 says the windows are built from the
  snapshot by `chain_view.rs` — the language was never the requirement.
- **Adding `chain_member` to the flows rows as §4.2 describes.** A second source for a fact the snapshot
  already carries, and one that would make the map come and go with socket activity.
- **A required `expected_generation`.** It would break the CLI's one-shot invocation and every existing
  client for a guarantee the handbook itself does not ask for (`CD-19`).
- **Checking the token after the no-op shortcut.** Cheap, and wrong: it makes a stale command look
  successful whenever the requested state happens to match, which is precisely when a client is most
  likely to be reading a plan that has moved.
- **Resolving a Primary in `set_chain`, the way TUN and the system proxy do.** That is what those two
  actions need (their planes are served by the Primary); chain is the one mode that must be expressible
  **before** a Primary exists (`S-A`, `Q-09`).

## Verification

- `crates/neko-tui/src/chain_view.rs` — sixteen tests over every state of the footer, the button, the map
  and the three prompts, including the two `R15` sweeps.
- `crates/neko-tui/src/render.rs` (`chain_footer_render_tests`) — the footer drawn into `ratatui`'s own
  `TestBackend`: the chain surface is painted and the state is named, and neither happens with the intent
  off. The key hints and the version survive the chain line.
- `crates/neko-tui/src/modal/mod.rs` (`chain_modal_render_tests`, `chain_map_render_tests`) — the
  confirmation's title, body and verb; the map's routes and its `R-18` disclosure, and its absence when
  there is no chain.
- `crates/neko-tui/src/input.rs` and `reducer.rs` — `Shift+C` in both layouts, plain `c` still free, the
  registry row, and the prompt composed from the snapshot the key was pressed against.
- `crates/neko-control/tests/chain_slice.rs` — the plan, the fixed session, the secret-free snapshot, the
  stale token (including the ordering above), and the fail-closed refusal.
- `crates/neko-api/src/wire.rs` — the body round-trips with and without the token.

## Related records

- `R8`, `R15`, `CD-17`, `CD-19` — the handbook rules this ADR implements.
- `ADR-0037` — a state is named, never only coloured; the footer sentence and the button label are that.
- `ADR-0124` — the session is not persisted; the view-model reads the snapshot and never the session.
- `ADR-0130` — fail-closed; `chain_slice.rs` asserts the connect-side refusal this ADR's §4 depends on.
- `ADR-0133` — the `measured_via_chain` flag and its marker, still deferred; the marker is the one §7.4
  line this iteration does not draw.
