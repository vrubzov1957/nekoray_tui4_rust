# ADR-0137 — a measurement through chain is the tester's config, and the intercepts are one view-model

**Status:** Accepted (iteration 48)
**Date:** 2026-10-10
**Numbering:** the chain handbook reserves ADR-0124…0133 for chain decisions; this is the first
follow-up record after them, and it takes the next free number.
**Introduced by:** the chain implementation handbook §3.5 (PR B's second half), §4.5, §5.2, §5.3, §7.5,
`CD-14`, `CD-13`, and the decisions `ADR-0133` deferred.

---

## Context

Iteration 47 made chain mode reachable: the key, the footer, the button, the map and the three
confirmation modals. Two things were still missing from §3.5's content list, and they are the two ends
of one promise — that the interface never shows a state the runtime is not in.

**The measurement.** A measurement of a node while a chain is applied ran **direct**: `compile_test_config`
built one proxy outbound with no hop, so the number a user read described a path the user had not
chosen. `ADR-0133` had already decided the *mark* (one additive column, default `0`, set by the tester's
write path) and deferred the write path itself. Building it raised questions the decision did not answer:
where the hop physically goes for a node whose test runs a sidecar rather than sing-box, what happens to
a node that cannot chain at all, and what a write that is *not* a measurement should do to the column.

**The intercepts.** Six of §7.5's remaining seven modals interrupt flows that already exist. Without
them, chain mode silently changes the meaning of `Enter`, `+`, `shift+<n>` and `z` — the class of defect
`ADR-0037` names.

## Decision

### 1. The measurement's chain context is the tester's, and it is a fact about the plan

`ServerTester::test` (and the three private calls below it) takes `chain: Option<&ChainRoute>`.
`compile_test_config(spec, port, chain)` attaches the hop with **the same three calls an AUX makes** —
`strip_domain_resolver`, `set_detour`, `chain_hop_socks` — so `S1`'s live half validates one shape rather
than two. `ServerTestResult.measured_via_chain` is `chain.is_some()`, set in `test` **before** the run so
a probe that ran through the chain and failed is still marked as a chained probe.

The route is built by `AppService` and passed down, not re-derived in the runtime: the runtime does not
read the plan (`R8`'s argument one layer down), and control already owns the plan.

### 2. Where the hop goes depends on where the dial is

* A **direct-dial** test (sing-box, the common case) gets the hop in its own test config.
* A **sidecar-backed** test gets **no** hop in the test config, because the hop is in the sidecar:
  * `WGx`: `probe_*` starts the node's sidecar with `sidecar_hop_for_node`, so the sidecar dials the node
    through the chain and the test config only dials the sidecar's loopback listener. A hop in the test
    config would send a loopback dial through the Primary, which cannot reach this machine's loopback —
    the same rule `compile_aux` applies to a sidecar-backed AUX (`CD-04`).
  * An **Xray-required** node's test runs an Xray sidecar that carries no hop, so the measurement would
    leave the machine directly while the chain is on. It is **refused** rather than measured wrong.

### 3. A node that cannot chain is refused, not measured directly

`neko_control::chain::measurement_route` — a **pure** function over the snapshot and the two specs — is
the one place the question is answered:

* `Ok(None)` — no chain is applied, **or the node is the Primary**. The Primary's own dial is the chain's
  entry rather than a hop through it (`CD-15`), so measuring it is an ordinary measurement and its result
  is not marked. This is why the check is about the **role** and not about the spec: a check that looked
  at the spec alone would refuse the one node whose number the user most needs.
* `Ok(Some(route))` — measured through the chain.
* `Err(ChainUnsupportedProtocol)` — a chain is applied and the node cannot go through it. Refused,
  because the alternative is a direct measurement wearing the face of an ordinary result (`R2`).

### 4. `S-I′` is refused at the operation, and `S-I″` needs no new code

With the intent on and nothing applied, `start_latency_*`/`start_speed_*` refuse with
`ChainRequiresPrimary` **before** any row is touched: the condition is a property of the plan, not of any
node, and reporting it as N node failures would be a lie about what failed.

`S-I″` (a measurement whose generation moved is `Cancelled`, not `Error`) is met by the mechanism the
runtime already has — the operation's `CancellationToken`, checked at every await point in
`run_sing_box`. The iteration pins it rather than building a second one.

### 5. The mark is tri-state at the write

`DbHandle::patch_latency`/`patch_speed` and `ServerPatch.measured_via_chain` take `Option<bool>`:
`None` means "this write is not a measurement, leave the column alone", `Some(_)` means "a probe ran,
this is its answer". Three call sites pass `None` — the `Running` status, a cancelled probe restoring
the previous verdict, and the compatibility pre-check that never ran a probe. A `bool` would make those
**erase** the mark a real measurement left, which is a worse lie than the one the column prevents.

### 6. The intercepts are one view-model and one modal

`neko_tui::chain_view::ChainIntercept` holds the six sentences and their verbs; `ModalState::ChainIntercept`
is one variant; the renderer and the key handler both read `is_actionable()`. The sentence is composed
when the key is pressed, from the facts the press was made against (`§5.4`), and the action is re-derived
from the intercept's own data at confirm time rather than stored as a prepared command.

**The daemon decides; the interface presents (`R8`, `§7.6`).** So M-5 and M-7 are **not** pre-checks:
they are `ChainRequiresPrimary` and `ChainUnsupportedProtocol` arriving as errors, which `show_error`
turns into the modals the handbook names. That is why the interface has no opinion about whether a
Primary exists or whether a protocol may chain — a remote client and the TUI get the same answer to the
same request.

M-4, M-6 and M-10 *are* the interface's own: they are warnings about a plan change the user is about to
make, and the daemon has no refusal for them. M-10 is asked **once per session per node**
(`UiState::chain_quic_warned`), and the "is this QUIC" question is answered by
`neko_domain::is_quic_protocol` — the policy table's own predicate, made public so the interface does not
grow a second copy (`R12`).

### 7. `ChainUnsupportedProtocol` is one code for one fact

The handbook names it in §8.1 (`ConnectAux`) while §8.2 lists only `ChainRequiresPrimary` as new. It is
added, and the **enable pre-flight adopts it too**: `check_members` now returns it, because
`refusal_text`'s own doc says the enable pre-flight and the AUX connect must say the same thing about the
same block. `UnsupportedProtocol` keeps its own meaning — a node the product cannot run at all — and
M-7's text is never put in front of one, because M-7 advises "use another node" for a node the user may
legitimately use as the Primary.

### 8. Enabling chain stops an engaged zapret tier

`§5.2` step 5, `§15.1` and `R7`: zapret never runs through a chain, so `set_chain(true)` stops the tier
when it is engaged. The **read** is best-effort — a machine with no container router must still be able
to turn chain on — while the **stop** is strict, because the alternative to stopping it is enabling a
mode whose own rule says it must not be running. `ZapretEngineStatus::is_engaged` is the predicate, and
it counts `Stopping` as engaged for the reason it counts `Starting`: the packet filter is loaded for part
of both windows.

## Consequences

- A number in the results column is now attributable: the `· chain` suffix (`§7.4`'s last line) says
  whether the measurement went through the chain, and the column says so after a restart because it is
  persisted (`CD-14`).
- `R3` holds for the measurement as it does for the plan: with no route, `compile_test_config` renders
  byte-for-byte what it rendered before, and `chain_golden.rs` proves it by re-compiling with the field
  present and absent.
- An Xray-required node cannot be measured while a chain is applied. That is a **new refusal** and it is
  visible (a row goes to `error`, the reason is logged) rather than silent. The alternative — teaching
  the Xray **test** sidecar the hop the way `xray_wg` teaches the `WGx` sidecar — is a change to a config
  generator shared with the `WGx` path, and it is deferred rather than smuggled in.
- `toggle_aux` now consults `chain_support` on the add path, so a node that cannot chain is refused at
  the `+` key with the sentence the enable pre-flight uses.

## Deferred, with the reason

- **M-9** (`Aux совпадает с primary`). The handbook's text offers "connect anyway" (`Q-10`:
  «подключение разрешено»), and the daemon cannot honour it: `toggle_aux` treats a server **already in
  the plan** as a *removal* (`adding = !conns.iter().any(|c| c.server_id == server_id)`), so `+` on the
  Primary row takes the Primary down rather than adding an AUX beside it. Making M-9 real means letting
  the plan hold one server in **both** roles — `adding` must mean "no *non-primary* entry with this id",
  the removal must target that entry, and `DesiredRuntime::normalize`, the AUX port allocator and the
  sidecar key must each accept the duplicate. That is a plan-model change, not a modal, and it is
  recorded for the iteration that takes it up. Until then the situation stays reachable, and it is a
  defect in the **ordinary AUX key** rather than a missing chain modal — reported as one.
- **M-8** (`the user disconnects the primary`). No key or route disconnects only the Primary:
  `AppService::disconnect_primary` exists but is exposed on neither the API nor the TUI, and `Enter` on
  the current Primary is an explicit no-op. M-8 needs a new user-facing action first, which is an
  interface decision rather than a modal.
- **The QUIC conditional line in M-2** (`§7.5`'s last paragraph). M-4's own conditional line moves with
  M-2's — the pair is one feature — and M-2's is a one-line follow-up.
- **The §13 CI wiring and the manual Linux scenario.** Unchanged from iteration 47's record.

## Alternatives rejected

- **Putting the flag on `ChainSnapshot` and deriving it at read time.** The snapshot is in memory and
  transient; the result row persists across restarts, and `ADR-0133` already decided the row carries its
  own mark.
- **A `bool` instead of `Option<bool>` on the patch.** It would erase the mark on every status-only
  write, including the `Running` write that happens at the start of the *next* measurement.
- **Refusing a chain measurement per row instead of at the operation.** It reports a plan-level condition
  as N node failures.
- **Pre-checking M-5 and M-7 in the TUI.** It would make the interface's answer diverge from a remote
  client's, which is exactly what `R8` and `§7.6` forbid.
- **Teaching the Xray test sidecar the hop now.** A change to `generate_config`, shared with the `WGx`
  sidecar, for a case that a refusal already handles honestly.
- **Building M-9 as a modal whose confirmation removes the Primary.** The interface showing one action
  while performing another.

## Verification

- `crates/neko-runtime/tests/chain_golden.rs` — the test config with and without a route; the additions
  are the whole change.
- `crates/neko-control/src/chain.rs` — `measurement_route`'s five cases, including the Primary's
  exemption.
- `crates/neko-control/tests/chain_slice.rs` — `S-I′` on both measurement paths, and its negative.
- `crates/neko-store/src/actor.rs`, `migrations.rs` — the tri-state write and migration `0019` against a
  populated v18 database.
- `crates/neko-tui/src/{chain_view,app,modal/mod,table}.rs` — the sentences, the intercepts, the
  rendered modal and the `· chain` suffix.

## Related records

- `ADR-0133` — the flag itself; this record builds the write path it deferred.
- `ADR-0136` — the chain surface as one pure view-model; the intercepts follow the same rule.
- `ADR-0124`, `ADR-0130` — the session is not persisted, and the fail-closed rule this record extends to
  the measurement.
- `ADR-0037` — colour is never the only signal, and the interface must not claim a state the runtime is
  not in.
