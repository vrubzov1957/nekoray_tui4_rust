# nekotui-rs — iteration 46 working doc

**Status on the day:** in progress. This file is the plan and the journal behind
`docs/iteration_reports/nekotui-rs-iteration-46-report.md`, and it is written **before** the code so
the scope is fixed and a partial result can be reported honestly.

**Base:** `HEAD` = `0c495a9` (iteration 44 committed). Iteration 45's work — the sing-box seam of
PR A — is in the tree and is the starting point of this iteration. The WARP ADR consolidation
(`ADR-0135`) also landed in the tree before this iteration and changes nothing in code.

**Environment:** macOS arm64, Rust 1.99.0. Pinned engines present at `dist/darwin-arm64/bin/`
(`sing-box 1.14.3`, `Xray 26.3.27`). `NEKOTUI_SING_BOX` / `NEKOTUI_XRAY` override the paths.

---

## 1. What this iteration is for

Iteration 45 built the **sing-box seam** of PR A and left a clearly named remainder
(its report §8): the `WGx` sidecar hop, the sidecar spec-hash key, the `epoch`-keyed restart, the
`measured_via_chain` flag with migration `0019`, and `chain_slice.rs`.

This iteration takes the **`WGx` sidecar seam** — the last piece of the runtime that the `WGx` row of
the handbook's §4.5 table promises. It is a single coherent subsystem:

* the hop lives **inside the Xray sidecar's own config** (`CD-04`) — not as a `detour` on the AUX,
  because the sidecar's WireGuard UDP would bypass that;
* the sidecar's identity becomes `(node, epoch, spec_hash)` (`CD-24`, `CD-09`), where the hash now
  covers the hop too;
* a restart tries the **previous port** first (`CD-10`), so an epoch change normally does not move the
  port the AUX plan dials.

That is a four-layer change (`neko-domain` → `neko-runtime`: `chain.rs`/`xray_wg.rs`/`spec.rs` →
`neko-control`: the actor, the app, the coordinator → the compiler), which is why it is its own
iteration rather than a rider on iteration 45.

### 1.1 The line, drawn where the handbook's own invariants let it be drawn

* `measured_via_chain` (`CD-14`) is `neko-store` plus the tester's write path, and the tester has no
  chain context yet. It is a separate subsystem and stays in iteration 47.
* `chain_slice.rs` needs an `AppService` harness that `neko-control/tests/` does not have; building
  one is a task of its own.
* PR B (the API, `Shift+C`, the footer, the modals) is the handbook's §3.5, untouched.

## 2. In scope

1. **The hop in the sidecar config** (`CD-04`). `xray_wg::render` gains an optional hop: with one it
   appends the `chain-hop` SOCKS outbound and points the `wireguard` outbound at it through
   `streamSettings.sockopt.dialerProxy`, **keeping the existing `finalmask`** (`P0.4`'s merge, already
   written in `chain.rs`). With no hop the config is byte-for-byte what it is today (`R3`).
2. **The sidecar key** (`CD-24`, `CD-09`). `spec_digest` stops being a function of the secrets alone:
   it hashes the hop as well — port, password and `epoch` — so a changed hop or a changed `epoch`
   restarts the sidecar, and the diagnostics say which of the two it was.
3. **Port preservation** (`CD-10`). A restart tries the port the process was holding; only if it is
   taken does the sidecar take a fresh ephemeral one.
4. **The compiler's sidecar exemption** (`CD-04`). An AUX whose plan entry is a bridge to a sidecar —
   not a directly dialled node — carries **no `detour`**: the hop is the sidecar's, and a `detour` on
   the bridge would route its loopback dial through the Primary. `CompileInput` gains the set of
   sidecar-backed node ids for this.
5. **The control seam.** `AppService` builds the hop from the intent (`desired.chain`) and the applied
   `epoch`, attaches it when it starts a sidecar, and re-runs the sidecar start after an apply whose
   `epoch` advanced (`CD-09`). The hop is attached only while a chain is applied and the plan carries
   a Primary, so `S-A` (intent on, no Primary) starts nothing chained.
6. **The diagnostics** (handbook §9): `chain.sidecar_restarted` with the reason (`epoch` or
   `spec_hash`) and whether the port moved.
7. **The tests.** `chain_golden.rs` gains the sidecar: off is byte-identical, on adds exactly the hop
   and keeps the decoy. `chain_live.rs` gains a live leg that proves the pinned `Xray 26.3.27` dials
   the WireGuard endpoint **through** the hop — an endpoint the hook actually reaches.
8. **`ADR-0126`** — the WGx hop decision, the one the handbook reserved for this work.

## 3. Out of scope, with the reason

| Deferred | Why it is not here |
|---|---|
| `measured_via_chain` + migration `0019` (`CD-14`) | The tester's write path; the tester has no chain context yet. Its own iteration. |
| Measurement cancellation by `generation` (`§5.3`) | Same subsystem. |
| `chain_slice.rs` | No `AppService` harness exists in `neko-control/tests/`; building one is a task of its own. |
| PR B: API, `Shift+C`, footer, `M-1…M-10`, `chain_view.rs` | Handbook §3.5. |
| A re-apply when a preserved port cannot be reclaimed (`CD-10`'s tail) | Normally unreachable: the sidecar is stopped before it restarts, so the port it held is free. The rare path is recorded as a limitation, not half-built. |
| The live chaos matrix (`kill primary in chain`, loss) | Needs a stand; `chain_live.rs` covers the deterministic halves. |

## 4. Decisions taken while designing

### 4.1 The hop is a domain value, and it carries the `epoch`

`ChainHop { port, password: SecretString, epoch }` sits in `neko-domain/src/chain.rs` beside
`ChainRoute`: it is the fact the control layer and the sidecar renderer share, and `epoch` belongs to
it because the sidecar's identity is the triple the handbook names (`§4.6`). The password stays a
`SecretString`, so `Debug` redacts it and no `tracing` call can print it (`R11`).

### 4.2 The epoch is known one apply late, so the start is in two steps

`load_runtime_specs` runs **before** the coordinator applies the plan, and the `epoch` is only decided
during that apply (it counts Primary (re)starts). So the sidecar is started at load with the epoch it
currently believes, and `AppService` re-runs the start **after** a successful apply when the applied
epoch moved on. The second call passes the new epoch, the digest differs, and the sidecar restarts on
the port it was holding (`CD-10`). On an apply that does not move the epoch — adding an AUX, toggling
TUN — the second call passes the same epoch and the actor reuses the process. The hash is what makes
"restart exactly when the handbook says" fall out of the ordinary `up_spec` idempotence rather than a
second restart route.

### 4.3 The AUX's chain keys depend on whether it *is* a sidecar dial

`compile_aux` adds `detour` to every proxy outbound today. That is right for an ordinary node and
wrong for a `WGx`/`Mu` one, whose plan entry is a SOCKS dial to a sidecar this process owns: chaining
that loopback dial would send it through the Primary and back. So the compiler needs to know which
AUX entries are bridges. `CompileInput` gains `sidecar_nodes: Vec<ServerId>`, produced by control where
the bridge is made, and threaded through `RuntimeManager::apply` beside the specs.

### 4.4 The hop is attached only when a chain is applied *and* a Primary is in the plan

The handbook's `I2`: an AUX is compiled with the hop only when the chain is applied. A sidecar is
started with the hop only under the same condition, so `S-A` (intent on, no Primary) starts no chained
sidecar and `chain = off` starts a sidecar identical to before (`R3`).

## 5. Journal

- Reconnaissance: the handbook (§1, §3.1–3.4, §4.1–4.6, §5.1–5.3, §9, §11, §16, §17),
  iteration 45's report and working doc, `chain-spike-results-v1.md`; then the code of every seam this
  iteration touches (`neko-domain/chain.rs`, `neko-runtime/{chain,xray_wg,spec,compiler,coordinator}`,
  `neko-control/{warp,app}`).
- The one measurement the handbook demanded before this work — `S3`, that
  `streamSettings.sockopt.dialerProxy` and `finalmask` coexist on `Xray 26.3.27` and the WireGuard
  endpoint dial really leaves through the hop — is taken as part of this iteration and recorded in
  `chain-spike-results-v1.md`.
- Wrote this document; then implemented in this order:
  1. **Domain.** `ChainHop` in `neko-domain/src/chain.rs`, with its unit tests.
  2. **Runtime renderers.** `xray_wg::render(.., hop)` and `spec::render_for(.., hop)`.
  3. **The actor.** `Command::UpSpec` carries the hop; `spec_digest(secrets, hop)`; the previous port
     is tried before a fresh one; the restart is logged with its reason.
  4. **The compiler.** `CompileInput.sidecar_nodes`; `compile_aux` skips the hop for a bridge.
  5. **The coordinator.** `apply`/`Command::Apply` carry `sidecar_nodes` to the compiler.
  6. **Control.** `ensure_sidecar_for(.., hop)`, the hop builder, the post-apply `epoch` reconcile.
  7. **Tests.** the sidecar cases in `chain_golden.rs`, and the live `S3` leg in `chain_live.rs`.
- (journal continues as the work proceeds — see the report for the final state)

## 6. Deferred, and why (carried into the report)

* `measured_via_chain` (`CD-14`) and its migration `0019`.
* `chain_slice.rs`.
* PR B.
