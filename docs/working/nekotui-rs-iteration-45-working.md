# nekotui-rs — iteration 45 working doc

**Status on the day:** in progress. This file is the plan and the journal behind
`docs/iteration_reports/nekotui-rs-iteration-45-report.md`, and it is written **before** the code so
that the scope is fixed and a partial result can be reported honestly.

**Base:** `HEAD` = `0c495a9` (iteration 44's work is committed; the tree is clean). Iteration 44
closed the preconditions (`P0.1`–`P0.4`, the gate set) and left PR A and PR B untouched.

**Environment:** macOS arm64, Rust 1.99.0. Pinned engines present at
`dist/darwin-arm64/bin/{sing-box,xray}` (`sing-box 1.14.3`, `Xray 26.3.27`). Network reachable.

---

## 1. What this iteration is for

Iteration 44's report (§8) says the next iteration should start **PR A** in the handbook's order. The
handbook's Шаг 3 content is: `ChainSession`, `AppliedChain`, `ChainSupport`, `chain-in` in the
Primary, `chain-hop` in the AUX, the hop in the WGx sidecar, `epoch`, the apply order, the pre-flight
in control, the port reservation, `measured_via_chain` with migration `0019`, and the tests.

That is a four-file-wide change across five crates and cannot be one honest iteration. So iteration
45 takes the **sing-box seam of PR A** — the part that makes the product actually emit a chain — and
leaves the WARP-sidecar seam, the measurement flag and the interfaces (PR B) to later iterations.

The line is drawn where the handbook's own invariants let it be drawn cleanly:

* `chain-in` and `chain-hop` are sing-box config, and `S-CFG`/`S1`/`S5` already proved the pinned
  sing-box accepts them;
* the WGx hop is Xray config (`CD-04`) and its sidecar-key change (`P0.3`/`CD-24`) and `epoch`
  restart (`CD-09`) are a subsystem of their own;
* `measured_via_chain` is `neko-store` plus `neko-tester`, which no chain code reaches until the
  tester is chained;
* the API and the TUI are PR B by the handbook's own split.

## 2. In scope

1. **The domain contract.** `ChainSession`, `AppliedChain`, `ChainSnapshot` and `ChainRoute` in
   `neko-domain/src/chain.rs`, beside the existing `chain_support` table. `DesiredRuntime.chain`
   (the intent), `AppliedRuntime.chain` (the fact), `RuntimeSnapshot.chain` (what the UI reads).
2. **The compiler.** `CompileInput.chain: Option<ChainRoute>`. With a route, the Primary config gets
   `chain-in` and its route rule first (`CD-06`); an AUX config gets `detour` + `chain-hop` and loses
   `domain_resolver` (`CD-08`). With no route, every config is byte-for-byte what it is today (`R3`).
3. **The port.** `chain-in`'s port is chosen from `20000…32767` by a bind probe, excluding the
   AUX block and reserving it against the runtime's own pool (`CD-05`, `R14`).
4. **The coordinator.** It consumes `desired.chain`, passes the route to the compiler, counts the
   `epoch` when `chain-in` (re)starts, and publishes `AppliedChain`/`ChainSnapshot`.
5. **The control seam.** `AppService::set_chain` turns intent on and off through the existing
   `apply` path (`CD-16`), with the pre-flight that refuses an unsupported AUX and a chain that
   cannot be built (`CD-12`, §5.2 step 1).
6. **The tests.** `chain_golden.rs` (chain off is byte-identical; chain on has the fixed shape),
   `chain_slice.rs` (pre-flight refusals and the intent/applied transition, without processes), and
   the domain unit tests for the snapshot.

## 3. Out of scope, with the reason

| Deferred | Why it is not here |
|---|---|
| WGx sidecar hop (`sockopt.dialerProxy`) and the `spec_hash` sidecar key (`CD-04`, `CD-24`) | The Xray-sidecar seam; needs `warp.rs`/`xray_wg.rs` and the sidecar-key change, and `epoch` must key it. Its own iteration. |
| `epoch`-keyed sidecar restart (`CD-09`) | Needs the WGx seam to have a consumer. The `epoch` counter is produced here; nothing sidecar-side reads it yet. |
| `measured_via_chain` + migration `0019` (`CD-14`) | `neko-store`'s result rows and the tester's write path; no chain code reaches them until the tester is chained. |
| Measurement cancellation by `generation` (§5.3) | Same: it is the tester's concern. |
| Zapret `M-6` (`CD-13`) | The test-config chain context is the tester's; the zapret path is separate. |
| API `POST /v1/runtime/chain`, TUI `Shift+C`, footer, modals (`M-1…M-10`), `chain_view.rs` | PR B by the handbook's §3.5. |
| The live halves of `S1`/`S3` and the chaos matrix | Needs a live stand; `chain_live.rs` already covers the config halves. |

## 4. Decisions taken while implementing

### 4.1 The control layer builds the session; the coordinator consumes it

The handbook's §5.2 step 2 has the **actor** choose the port and create the `ChainSession`. This
iteration gives that to **control**, because control is already the only writer of `DesiredRuntime`
from API and TUI (`CD-16`), already owns the pre-flight (§5.1), and already knows the connection
ports the window must avoid. The coordinator then treats `desired.chain` as read-only input. The
observable behaviour is unchanged: intent still lives only in `DesiredRuntime`, nothing is written to
disk, and the port is fixed for the session's life. Recorded in ADR-0124.

### 4.2 `DesiredRuntime.chain` is `#[serde(skip)]`

`AppService::apply_runtime` persists the whole `DesiredRuntime` to `runtime_state.desired_json`
(`neko-store::save_runtime_desired`). A `ChainSession` carries the session **password**, so the field
is `#[serde(skip)]`: it exists in memory for the session's life and never reaches the database or the
snapshot (`CD-01`, `R11`). On load it is `None`, which reproduces `S-K` ("restart ⇒ chain off").

### 4.3 The password is a `SecretString`, and `ChainRoute` keeps it one

The compiler needs the raw password to write it into a config. `ChainRoute` is the compiler-facing
twin of `ChainSession` and holds a `SecretString` rather than a `String`, so `CompileInput`'s derived
`Debug` prints `<redacted>` and no `tracing` call can leak it by accident (`R11`).

### 4.4 The `epoch` is produced, not yet consumed

`AppliedChain.epoch` is incremented when the Primary slot (which carries `chain-in`) is (re)started
while a route is present. Nothing reads it this iteration; the WGx sidecar seam will.

## 5. Journal

- Reconnaissance: read the handbook (§1–§19, concentrated on §2.1, §3.4, §4.1–§4.6, §5.2, §11), the
  iteration-44 report, `chain-spike-results-v1.md`, and the existing `neko-domain/chain.rs` /
  `neko-runtime/chain.rs` / `compiler.rs` / `coordinator.rs` / `ports.rs` / `runtime.rs`.
- Confirmed the persistence path that forces §4.2: `save_runtime_desired` serialises `DesiredRuntime`
  wholesale to `runtime_state.desired_json`.
- Confirmed the ripple of adding fields: nine `DesiredRuntime` literals, two `AppliedRuntime`
  literals (one is `Default`), four `RuntimeSnapshot` literals.
- Wrote this document; then implemented in this order:
  1. **Domain.** `ChainSession`, `ChainRoute`, `AppliedChain`, `ChainSnapshot` in
     `neko-domain/src/chain.rs`; `DesiredRuntime.chain` (`#[serde(skip)]`), `AppliedRuntime.chain`,
     `RuntimeSnapshot.chain` in `runtime.rs`. Updated the nine `DesiredRuntime` literals — the two in
     `connect_primary`/`toggle_aux` carry the session forward, the rest pass `None`.
  2. **Runtime helpers.** `choose_chain_port`, `create_chain_session` and the 32-byte password in
     `neko-runtime/src/chain.rs`, with tests for the window, the reservation and the random secret.
  3. **Compiler.** `CompileInput.chain`, `single_config`'s `chain-in` + first rule, `compile_aux`'s
     `detour` + `chain-hop` + `strip_domain_resolver`, and the primary's `chain-in` listener added to
     `expected_listeners` so readiness covers it.
  4. **Coordinator.** Owns `chain_epoch`; derives `ChainRoute` from `desired.chain`; publishes
     `AppliedChain`/`ChainSnapshot`; clears the applied chain when the Primary or the Xray sidecar
     exits.
  5. **Control.** `neko-control/src/chain.rs` (pure pre-flight over `chain_support`),
     `AppService::set_chain`, `chain_preflight`, `chain_reserved_ports`, and the fail-closed guard in
     `toggle_aux`.
  6. **Tests.** `tests/chain_golden.rs`, the `neko_control::chain` unit tests, the domain route and
     round-trip tests.
- Found and fixed three clippy warnings the new code introduced (two doc backticks, one
  `int_plus_one`); re-ran clippy and confirmed `chain.rs`/`chain_golden.rs` contribute none.
- Ran the gate set: `cargo fmt` clean; `cargo check` warning-free in both configurations;
  `cargo test --workspace` **1195 passed, 0 failed, 6 ignored**; `verify-static.py` **191 passed**;
  the four `chain_live` gates re-run green on the pinned engines after the compiler change.

## 6. Deferred, and why (carried into the report)

* The `WGx` sidecar hop (`ensure_dialer_proxy` is written and tested, but nothing calls it in a
  production path yet), the sidecar `spec_hash` key (`CD-24`) and the `epoch`-keyed sidecar restart
  (`CD-09`).
* `measured_via_chain` and migration `0019` (`CD-14`), and measurement cancellation by generation.
* `chain_slice.rs`: there is no `AppService` slice harness in `neko-control/tests/` today (the two
  existing slices drive `WarpAcquire` and `ZapretService`, not `AppService`), and building one is a
  task of its own. The pre-flight and the connect guard are covered at the module level instead.
* PR B: the API endpoint, `Shift+C`, the footer, the modals and `chain_view.rs`.
