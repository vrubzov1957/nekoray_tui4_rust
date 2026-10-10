# ADR-0138 — one server holds one role, and the four things that follow from it

**Status:** Accepted (iteration 49)
**Date:** 2026-10-11
**Numbering:** the chain handbook reserves ADR-0124…0133 for chain decisions; this is the third
follow-up record after them (`ADR-0136`, `ADR-0137`) and takes the next free number.
**Introduced by:** the chain implementation handbook §7.3, §7.5 (M-8, M-9, the QUIC line), §8.1, §8.3,
§13, §14.6; the research §3.4 (M-8/M-9) and §6.7 (`R2`, `Q-08`); and the item `ADR-0137` deferred.

---

## Context

Iteration 48 left four things undone and named them, in order, in its report §9.3. This iteration takes
all four. Three of them turned out to be one question asked three ways, so they are decided together.

**The defect.** `AppService::toggle_aux` decided what the AUX key meant with
`adding = !conns.iter().any(|c| c.server_id == server_id)` — "is this server anywhere in the plan". That
asks about **membership**; the key's question is about the **role**. So on a row that held the Primary
role the predicate answered "already an AUX", the caller took the *removal* branch, and `+` on the
Primary row **tore the Primary down** — and, when the Primary was the only connection, stopped the whole
runtime. It is reachable with chain mode entirely off, and iteration 48 reported it rather than papering
over it.

**M-9.** §7.5's M-9 warns that an AUX coincides with the Primary and offers «Подключить всё равно?»
`[Да] [Нет]`; `Q-10` records "connecting is allowed". Iteration 48 deferred it because the daemon could
not honour the "yes". This iteration measured what honouring it would cost, and the answer is larger than
the earlier note guessed: the compiled plan's **identity is the server**, in four places.

* `AppService::load_runtime_specs` builds `specs: HashMap<ServerId, ServerSpec>` — one entry per
  connection, keyed by id, so a second entry for one node **overwrites** the first.
* `neko_runtime::singbox::CompileInput.specs` is the same map; the compiler looks the Primary up with
  `specs.get(&primary_conn.server_id)` and hands the map to `compile_aux`.
* `neko_runtime::coordinator::apply` looks it up three times, and the Xray-primary bridge **writes back**
  with `specs.insert(server_id, …)`.
* the WARP sidecar key is the bare node id, and `up_spec` reuses a live sidecar under the same key. A
  `WGx` node in both roles needs **two** sidecars — the Primary's without the hop, the AUX's with it
  (`CD-04`: the hop lives inside the sidecar because its UDP bypasses a `detour`) — and one key cannot
  hold two.

So "connect anyway" is not a modal over an action that exists; it is a migration of the plan's identity
from the server to the connection, across `control`, `runtime`, the compiler, the coordinator's port
allocator and the sidecar key — on the product's core proxy path — to unlock a chain of one server, which
M-9's own text says gives no benefit.

**M-8.** §7.5's M-8 confirms disconnecting the Primary while the chain intent is on, and §8.3 routes
deleting the Primary through it. Neither had a trigger: `AppService::disconnect_primary` existed but was
on neither the API nor the TUI, and `Enter` on the current Primary was a no-op with a notice.

**The QUIC line.** §7.5's last paragraph: "M-2 and M-4 may contain conditional lines. The QUIC line is
added only if the primary **or** the chosen AUX is a QUIC protocol." The research's `R2` defines the risk
more narrowly — «QUIC поверх QUIC (Hy2/TUIC **в обеих ролях**)».

## Decision

### 1. The AUX key's meaning is the plan model's, and it is about the role

`DesiredRuntime::aux_key_intent(server_id) -> AuxKeyIntent` is the predicate, on the plan, with three
total answers: `Add`, `Remove { index }`, `RefusePrimaryRole`. `toggle_aux` reads it and nothing else, so
every branch — the unpinned removal, the pinned slot's toggle, the add and the ceiling — asks one
question once. It is a pure function of the plan, which is what the defect deserved and did not have: the
regression that produced it is now pinned by a test that needs no runtime.

The **defect is fixed here**, at its root: the predicate no longer conflates "in the plan" with "in the
AUX set", so `+` on the Primary row is no longer a removal.

### 2. A server holds one role, and the overlap is refused by name

`ErrorCode::AuxMatchesPrimary` is new. A server that holds the Primary role and no AUX entry is refused
when it is asked to become an AUX, with `neko_control::chain::aux_matches_primary_text` supplying the
reason — the chain-of-one sentence when the intent is on, and the plain one-role sentence when it is not.
The check runs **before** the missing-Primary guard, so a user who pressed `+` on the Primary row while
chain is a plan is answered about their own mistake.

`UnsupportedProtocol` is not reused: it means a node the product cannot run at all, and this is a rule
about roles.

### 3. M-9 is a notice, not a question — a recorded deviation from §7.5

`ChainIntercept::AuxIsPrimary { reason }` is a **single-button** acknowledgement, the shape M-5 and M-7
already use. §7.5 opens with "all modals are confirmations with two buttons, except where stated
otherwise", and this is a case where the shape has to follow the daemon: the daemon is *refusing*, not
asking, and a `[Да]` button that did nothing would be the interface promising a connect it cannot
perform — the failure `ADR-0037` names. The daemon decides and the interface presents (`R8`), which is
also why the TUI does not pre-check the role.

### 4. `Enter` on the Primary disconnects it, and M-8 confirms while the intent is on

`ConnectIntent::DisconnectPrimary(id)` joins the three existing runtime moves, and the `SelectConnect`
arm sends it when the row already holds the role. The key that set the role is the key that unsets it —
which is what `+` already does for an AUX channel — and it replaces a no-op notice that left the product
with **no** way to disconnect only the Primary.

`AppService::disconnect_primary` stops delegating to `toggle_aux` (with a role-aware predicate it can no
longer be expressed that way), gets its own body, and returns the `RuntimeSnapshot` its two callers need.
A Primary that was the only connection **stops the runtime** rather than handing the coordinator a plan
`normalize` must reject.

**Two routes into M-8, one modal.** §8.3 routes deleting the Primary through it, so `ConfirmDelete`
raises M-8 with `and_delete: true` and the confirm performs the disconnect and then the delete. The
`bool` is the modal's **intent** — "the user was deleting this row" — which §5.4 allows; the command is
re-derived at confirm time. The plain disconnect is deferred off the render thread like every other
runtime move; the delete route blocks, as `ConfirmDelete` already does, because the two calls are one
transaction from the user's point of view.

**The API.** `POST /v1/runtime/disconnect`, no body: the row acted on is whichever holds the role, so a
body naming a server would be a second and worse answer to a question that has one. It returns the new
snapshot, the shape `/v1/runtime/stop` and `/v1/runtime/tun` already return.

### 5. The QUIC line fires on **both** ends — a recorded deviation from §7.5's "or"

`chain_view::quic_over_quic(primary, aux)` is `true` when the Primary **and** at least one AUX member are
QUIC protocols, and M-2 and M-4 carry the same line from the same constant. That is `R2`'s "в обеих
ролях", and it is the reading that carries information: M-10 already warns when a QUIC node is connected
as an AUX, at the moment of connecting, so a line that also fired for one QUIC end would duplicate M-10
on every QUIC AUX and fire on every QUIC Primary for no reason.

The protocols arrive as a second lookup (`ProtocolLookup`), so `chain_view` stays a pure function of the
snapshot and the catalogue, and the predicate is `neko_domain::is_quic_protocol` — the policy table's
own, made public in iteration 48 for exactly this (`R12`).

### 6. The §13 CI wiring and the two documentation paragraphs

`extended.yml` gains a `chain-live` job on `ubuntu-24.04`: it installs `just` (the runner image does not
ship it, and a job that silently assumed it would fail with "command not found" and read as a chain
regression), caches `dist/linux-amd64/bin` under a key carrying `hashFiles('upstream/*.toml')`, runs
`just upstreams`, then `just chain-check`. `native.yml` gains the two named chain steps on the macOS
arm64 and Windows x86_64 legs. `docs/release.md` records that a release does not run unless `chain-live`
was green on the same commit; `docs/upstream-pinning.md` records §14.6's paragraph as a rule of the
runbook, with the "not overridden without an ADR" clause.

`ci.yml` is unchanged: §13 says so, and the existing lanes pick the chain tests up by name.

## Deferred, with the exact shape of the migration

**One server in both roles.** Lifting §2's rule is a change to the plan's identity, and this is the map:

1. `LoadedRuntimeSpecs.specs` and `CompileInput.specs` key on the **connection** rather than the
   `ServerId` — a `Vec` aligned with `desired.connections` is the least invasive shape, since
   `normalize` already fixes the Primary at index 0.
2. The compiler's two lookups (`compile_plan`'s Primary and `compile_aux`) become index-aware, and the
   coordinator's three (`aux_needs_xray`, `xray_source_spec`, the Xray bridge's write-back) with them.
3. The WARP sidecar key becomes role-aware (`{id}` for the Primary's, `{id}#chain` for the AUX's), and
   `retain`/`exited`'s keep list is built from the same derivation.
4. `toggle_aux`'s `adding` and the removal both stop being role-blind — already true as of this record —
   and `AuxKeyIntent::RefusePrimaryRole` is deleted.

Steps 1–3 are the migration; step 4 is done. The rule to re-open it is a decision that a chain of one
server is worth the identity change, which is a product call and not a code one.

## Rejected

* **Deriving the AUX key's meaning from membership** (the old predicate). The defect.
* **Reusing `UnsupportedProtocol`** for the role overlap: it means "this node cannot run", and M-9's
  advice is the opposite — the node is fine, it is holding the other role.
* **Building M-9 as a `[Да]/[Нет]` question** with a confirmation that performs the connect: it cannot,
  and a modal whose confirmation does the opposite is the interface showing one action while performing
  another.
* **Refusing the overlap only while a chain is applied.** The rule is the model's and holds with chain
  off; the *reason* is what changes with the intent, and the daemon picks the true one.
* **Pre-checking the role in the TUI** instead of presenting the daemon's refusal: a remote client would
  then get a different answer to the same request (`R8`).
* **Making `Enter` on the Primary a new key's job.** A new binding is a new surface the handbook did not
  ask for, and the role's own key is the discoverable inverse.
* **Firing the QUIC line on one end** (§7.5's "or"): it duplicates M-10 and makes the line noise.
* **Running the CI job without `just`** (direct `cargo` commands): §13 names the recipes, and duplicating
  their bodies in the workflow is how the two come to disagree.
* **Caching the whole `dist/`** rather than `dist/linux-amd64/bin`: `dist/` also holds release archives,
  which must never be restored into a build.

## Consequences

* The AUX key's three meanings are one tested function, and the defect it replaced is unreachable.
* M-8 and M-9 exist, so §7.5's modal set is complete for the protocols this product chains.
* A chain of one server is **refused** rather than allowed. The user is told the rule and the two ways
  forward; the migration above is the way to change the answer.
* The API grows one route and one error code; the wire surface is otherwise unchanged. No new
  dependency, no new Cargo feature (`CD-20`), no new process, no schema change. `R10` holds.

## Verification

* `neko-domain` — `DesiredRuntime::aux_key_intent` over four plans, including the one the defect was
  about (`RefusePrimaryRole`, not `Remove`).
* `neko-control/tests/chain_slice.rs` — the defect end to end (`the_aux_key_does_not_remove_the_primary`),
  M-9's chain reason, the ordinary member still added, and `disconnect_primary` with no Primary.
* `neko-control/src/chain.rs` — `aux_matches_primary_text` in both branches, and the `R15` term check.
* `neko-tui` — `quic_over_quic`'s six cases, M-2's line present and absent, M-4's from the same constant,
  M-8's two titles and verbs, M-9's body being the daemon's sentence verbatim, the M-9 mapping in
  `show_error`, `aux_intercept` not firing for a row that holds the Primary role, and the three rendered
  modal shapes.
* `neko-api` — the route names are namespaced and distinct from `/v1/runtime/stop` and
  `/v1/runtime/aux`, and the new code maps to `409`.

## Related records

* `ADR-0037` — the colour is never the only signal; the interface shows what the daemon is doing.
* `ADR-0136` — the chain surface is one view-model, and the token is checked first.
* `ADR-0137` — the measurement through chain and the intercepts; this record takes its deferred M-9.
* `ADR-0135` — WARP is an ordinary group; relevant because the sidecar key is one of the four places the
  plan's identity lives, and the superseded `ADR-0080`/`0082`/`0084`/`0112`/`0117` are not a source of
  truth for it.
* `docs/architecture/nekotui-implementation-chain-handbook-v1.md` §7.5, §8.1, §8.3, §13, §14.6.
* `docs/research/nekotui-chain-research-v3.md` §3.4 (M-8/M-9, `Q-10`), §6.7 (`R2`, `Q-08`).
