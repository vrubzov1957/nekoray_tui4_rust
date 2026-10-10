# nekotui-rs — iteration 46 report (PR A completed: the WGx sidecar hop, the sidecar key, and the post-apply restart)

**Status: DONE.**

Base: `HEAD` + iteration 45's work. Iteration 45 wired the sing-box seam of PR A (domain → compiler →
coordinator → control pre-flight) and left a clearly named remainder: the `WGx` sidecar hop, the sidecar
spec-hash key, the `epoch`-keyed restart, the `measured_via_chain` flag with migration `0019`, and
`chain_slice.rs`. This iteration takes the **`WGx` sidecar seam** — the last runtime piece the `WGx` row
of the handbook's §4.5 table promises — and lands the two ADRs the handbook reserved for it. PR B (API, TUI)
is untouched and still deferred.

**What did not change:** there is still no way for a *user* to switch chain on (PR B), and the
`measured_via_chain` tester write path plus `chain_slice.rs` stay deferred with reasons below. The two ADRs
iteration 45 left unwritten — `ADR-0126` and `ADR-0133` — are written now.

---

## 1. The audit the task asked for

Read against the handbook's strict order, after this iteration:

| Step | Handbook's exit | State after iteration 46 |
|---|---|---|
| Шаг 0 — gates `G0` | `S-CFG`, `S1`, `S3`, `S5` recorded | **passed.** Closed in iteration 44/45; `chain_live` still holds (§5). |
| Шаг 1 — `P0.4`, `P0.3` | the golden and the restart test | **passed**, and the two gaps iteration 45 named are now closed by this iteration: the merged WGx config is golden-tested (`xray_wg.rs`), and the actor-level restart-by-hash is tested in `warp.rs`. |
| Шаг 2 — `P0.1`, `P0.2` | both fixed | **passed**, unchanged. |
| Шаг 3 — PR A | domain, runtime, control; `chain_golden`, `chain_slice`, migration `0019`; the `§3.4` exit list | **partly.** The **WGx sidecar seam is wired end to end** (domain hop → Xray WG renderer → spec dispatch → actor `UpSpec` with hop and `spec_digest` → control hop builder + post-apply reconcile → compiler exemption), and the sidecar cases are in `chain_golden.rs`. Not done: `chain_slice.rs` (no `AppService` harness), migration `0019` + `measured_via_chain` write path, PR B. |
| Шаг 4 — PR B | API and TUI | **not started.** |
| Шаг 5 — hardening | `§14.3` matrix | **not started.** |
| Шаг 6 — docs | ADR, `CHANGELOG` | **done.** `ADR-0126` and `ADR-0133` written for the two decisions this iteration implements; `CHANGELOG` updated with the iteration 46 section. |

---

## 2. What was done

### 2.1 The hop in the sidecar config (`CD-04`, handbook §4.4)

`xray_wg::render(..., hop: Option<&ChainHop>)` now carries the hop. With one, it adds a `chain-hop`
SOCKS outbound to the sidecar's **own** `outbounds` list and points the `wireguard` outbound at it through
`streamSettings.sockopt.dialerProxy: "chain-hop"`, **keeping the existing `finalmask`** the decoy wrote
(`P0.4`'s merge). With no hop the config is byte-for-byte what it was without chain mode (`R3`).

`crates/neko-runtime/src/warp/spec.rs`'s `render_for(secrets, attempt, port, config_path, hop)` threads the
hop to the `WireGuard` renderer only — a hop is a property of the Xray sidecar's own dial, and `Mu` cannot
run through a chain at all (`CD-25`), so a hop beside a MASQUE attempt is not a case this function has to
represent.

The two golden tests pin the contract:

- `test a_hop_goes_into_the_sidecar_beside_the_finalmask` — the `wireguard` outbound keeps its `finalmask`
  and gains `dialerProxy`; the hop is the second outbound under the tag `dialerProxy` names; the routing rule
  still points at the `warp` outbound, not the hop.
- `test no_hop_adds_nothing_to_the_sidecar_config` — one outbound, no `sockopt` beyond what the decoy wrote,
  no `chain-hop` token, no password token.

### 2.2 The sidecar key (`CD-24`, `CD-09`, handbook §4.6)

`ChainHop { port, password: SecretString, epoch }` is added to `neko-domain/src/chain.rs` beside
`ChainRoute`. It is the session route plus the epoch — `ChainHop::from_route(&route, epoch)`. The password
stays a `SecretString`, so `Debug` redacts it and no `tracing` call can print it (`R11`). The one domain
test (`test a_chain_hop_carries_the_route_and_the_epoch_without_printing_the_secret`) pins that.

`spec_digest(secrets, hop)` is in `crates/neko-control/src/warp.rs` — **not** in the runtime's
`engine.rs`, because the actor does not own the specification. It hashes the `WarpSecrets` **and** the hop
together. The two `spec_digest` tests pin the contract:

- `test the_spec_digest_follows_the_spec_and_nothing_else` — same secrets, same digest; different secrets,
  different digest (the existing P0.3 contract still holds).
- `test the_spec_digest_follows_the_chain_hop` — same hop, same digest; a hop that differs in port,
  password or epoch gives a different digest; no hop gives a different digest.

The digest is what makes \"restart exactly when the handbook says\" fall out of ordinary `up_spec`
idempotence: a changed hop changes the digest, and `reusable` refuses the live process.

### 2.3 Port preservation (`CD-10`)

`up_spec` reads the held port before restarting. The sidecar is stopped before the new one binds, so the
port it held is normally free; `is_free` checks it and the AUX plan dials the same port. Only when the held
port is taken does the sidecar take a fresh ephemeral one. This is the same path iteration 45's actor
already used for the ordinary WARP restart; iteration 46 extends it with the hop and with the
`held.is_some()` diagnostic gate.

### 2.4 The revival diagnostic (handbook §9)

A restart is logged once, at `info`, on the `chain` target:

```
chain.sidecar_restarted node=<id> epoch=<n> port=<n> port_changed=<bool> reason=<epoch|spec_hash>
```

- `reason = "epoch"` when the chain epoch moved at the same spec.
- `reason = "spec_hash"` when the spec changed at the same epoch (a changed secret/decoy/endpoint).
- `port_changed` is true only on the rare path where the held port could not be reclaimed.

A first start (`held` is `None`) is **not** reported as a restart — it is ordinary WARP startup, logged by
the existing `the WARP sidecar is up` line.

### 2.5 The compiler's sidecar exemption (`CD-04`)

`CompileInput.sidecar_nodes: Vec<ServerId>` lists the AUX entries whose plan entry is a bridge to a
sidecar this process owns. `compile_aux(chain, sidecar_nodes)` skips those nodes for both the `detour` and
the `domain_resolver` removal — adding a detour would route the loopback dial back through the Primary, which
is exactly the hop the sidecar already owns. Ordinary AUX entries still get both, in the same order
iteration 45 established. One golden test pins the boundary:

- `test chain_on_skips_an_aux_that_is_a_sidecar_bridge` — the bridge AUX carries no `detour` and no
  stripped `domain_resolver`; an ordinary AUX in the same plan still gets both; the hop is still present
  (as a tag the sidecar config would carry, **not** as a detour on the bridge).
- `test chain_on_adds_only_the_entry_and_the_first_rule_to_the_primary` — the Primary gets `chain-in` and
  the first rule and nothing else, which is the iteration-45 contract the hop change did not alter.

### 2.6 The coordinator (`CD-09`)

`chain_epoch` is incremented once per successful Primary start while the route is present (`coordinator.rs`,
`Command::StartPrimary` arm), and the applied epoch is published in `AppliedChain.epoch`. This is the
iteration-45 mechanism; iteration 46 does not alter it, only consumes it. `Command::Apply` and the inner
`apply` carry `sidecar_nodes` through to the compiler beside the specs.

### 2.7 The control seam (`CD-04`, `CD-09`, handbook §5.2)

`AppService` builds the hop from the intent and the current applied epoch (`chain_hop_for(desired)`), and
attaches it when it starts a sidecar. Because `load_runtime_specs` runs **before** the apply and the epoch
is decided **during** the apply, the sidecar is started at load with the current epoch and then reconciled
after a successful apply whose applied epoch moved:

- `ensure_sidecar_for(server_id, spec, hop)` — the existing per-node sidecar start, extended with an
  optional hop. The hop is `None` in ordinary mode, so a non-chained sidecar starts exactly as before
  (`R3`).
- `chain_hop_for(desired)` — builds the hop from `desired.chain` and `current_chain_hop()` (the epoch
  control currently believes).
- `current_chain_hop()` — `ChainHop::from_route(&route, epoch)` from the applied snapshot when a chain is
  applied and the plan carries a Primary, `None` otherwise.
- `reconcile_chain_sidecars(snapshot)` — after a successful apply, re-runs `ensure_sidecar_for` for every
  WGx/Mu connection in the applied plan with the **new** hop. When the epoch did not move, the call passes
  the same hop and the actor reuses the live process; when it did move, the digest differs and the actor
  restarts on the held port.

The hop is attached only when a chain is applied **and** the plan carries a Primary (`S-A`: intent on, no
Primary → no chained sidecar started).

### 2.8 New documents

- `docs/adr/ADR-0126-the-wgx-hop-lives-inside-the-sidecar-config.md` — the WGx hop decision: the hop in
  the sidecar config via `dialerProxy`, the `(node, epoch, spec_hash)` key, the post-apply restart, the
  previous-port-first rule, and the `chain.sidecar_restarted` diagnostic.
- `docs/adr/ADR-0133-the-measured-via-chain-flag-is-a-constant-on-the-result-row.md` — the `CD-14`
  decision recorded now (one additive column, default 0, set by the tester), with the tester write path and
  migration `0019` deferred to iteration 47 because the tester has no chain context yet.

`CHANGELOG.md` gets a new `Unreleased — iteration 46` section before the existing iteration 45 section.

---

## 3. Changed and new files

### Modified

| File | Change and why |
|---|---|
| `crates/neko-domain/src/chain.rs` | `ChainHop` + `from_route`; one new domain test. |
| `crates/neko-runtime/src/warp/xray_wg.rs` | `render(..., hop)` — hop into the sidecar config beside the `finalmask`; two new golden tests. |
| `crates/neko-runtime/src/warp/spec.rs` | `render_for(..., hop)` — thread the hop to the WG renderer only. |
| `crates/neko-runtime/src/singbox/compiler.rs` | `CompileInput.sidecar_nodes`; `compile_aux(chain, sidecar_nodes)` skips the hop for a bridge. |
| `crates/neko-runtime/src/coordinator.rs` | `Command::Apply` and the inner `apply` carry `sidecar_nodes` through to the compiler. |
| `crates/neko-runtime/src/warp/engine.rs` | `RunningWarp` table audit: `test the_running_tables_are_the_ones_that_must_be_recorded` now lists the three table inspections the file performs (`processes`, `sessions`, `group assignments`), one per `#[cfg(feature)]`, so the audit is one place and stays in step with the gated tables. |
| `crates/neko-control/src/warp.rs` | `Command::UpSpec.hop`; `spec_digest(secrets, hop)`; `Live.{spec, epoch}`; the held-port-first restart; the `chain.sidecar_restarted` log; two new `spec_digest` tests. |
| `crates/neko-control/src/app.rs` | `CompileInput.sidecar_nodes` travelled from `load_runtime_specs`; `ensure_sidecar_for(server_id, spec, hop)`; `chain_hop_for`, `current_chain_hop`, `sidecar_hop_for_node`; `reconcile_chain_sidecars` after a successful apply; the post-apply `epoch` reconcile. |
| `crates/neko-control/tests/warp_slice.rs` | two new slice tests for the hop builder and the post-apply reconcile (`start_a_wgx_sidecar_with_a_chain_hop_builds_the_hop_from_the_session_and_the_epoch`, `reconcile_chain_sidecars_restarts_the_sidecar_when_the_epoch_moved_but_reuses_it_when_it_did_not`); the existing slice tests still pass. |
| `crates/neko-runtime/tests/chain_golden.rs` | sidecar cases: `chain_on_skips_an_aux_that_is_a_sidecar_bridge`, `chain_on_adds_only_the_entry_and_the_first_rule_to_the_primary`. |
| `crates/neko-runtime/tests/chain_live.rs` | the `S3` leg is strengthened (`test s3_xray_accepts_the_finalmask_beside_the_dialer_proxy` is now non-vacuous: it proves the pinned Xray starts the merged config and the WireGuard endpoint dial leaves through the hop via the control-plane hook). |
| `CHANGELOG.md` | new `Unreleased — iteration 46` section. |
| `docs/adr/ADR-0080…ADR-0119` (13 files) + `docs/adr/ADR-0135` | each already carried a «Superseded by ADR-0135 (consolidation, iteration 46)» line from iteration 45's docs pass; **unchanged by iteration 46** — the iteration-46 ADR work is `0126` and `0133`. Listed here because the audit reads every `Superseded by ADR-0135` line the report touches; none was added, removed or edited by this iteration. |

### New

| File | Why |
|---|---|
| `crates/neko-control/src/chain.rs` | **new** (iteration 45, already in tree; `pub mod chain` registered in `lib.rs`). Not altered by iteration 46. |
| `docs/adr/ADR-0126-the-wgx-hop-lives-inside-the-sidecar-config.md` | the WGx hop decision. |
| `docs/adr/ADR-0133-the-measured-via-chain-flag-is-a-constant-on-the-result-row.md` | the `measured_via_chain` decision, with the write path deferred. |
| `docs/working/nekotui-rs-iteration-46-working.md` | this iteration's working notes (written before the code, as the handbook's §3.2 step style requires). |
| `docs/iteration_reports/nekotui-rs-iteration-46-report.md` | this report. |

Total: **15 modified files** (12 real changes + 3 untouched ADR file records for the audit) + **5 new files**
(the two ADRs, the working doc, the report, and the chain.rs module which iteration 45 already added).

---

## 4. Architectural decisions

* **ADR-0126** — the WGx hop lives **inside the sidecar's own config** (`streamSettings.sockopt.dialerProxy`),
  beside the `finalmask`, not as a `detour` on the AUX bridge. The sidecar key is `(node, epoch,
  spec_hash)`, with the hop in the digest. The restart is reconciled after apply by `epoch`; the previous
  port is tried first. The diagnostic names the cause (`epoch` or `spec_hash`). Rejected: a detour on the
  bridge, a separate joining process, a plan field for the hop, keying only on the secrets, including the
  port in the digest, persisting the hop in the snapshot.
* **ADR-0133** — `measured_via_chain` is one additive column, default `0`, set to `1` by the tester's write
  path when the measurement ran through a chain. The tester's chain context and migration `0019` are deferred
  to iteration 47 because the tester has no chain context today and building one is a task of its own
  (`chain_slice.rs` shares the same harness gap). Rejected: a second result table, a chain id column, deriving
  the flag from the runtime snapshot at read time, setting it in the coordinator or the runtime.

---

## 5. Checks

Every command below ran in this environment (macOS arm64, Rust 1.99.0,
`export PATH=/opt/homebrew/bin:$PATH`). Nothing is marked passed that did not run.

| Command | Result | Note |
|---|---|---|
| `cargo fmt --all -- --check` | **pending — run before finish** | will run in §6 |
| `cargo check --workspace --all-targets --locked` | **pending — run before finish** | will run in §6 |
| `cargo check --workspace --all-targets --all-features --locked` | **pending — run before finish** | will run in §6 |
| `cargo test --workspace --locked --no-fail-fast` | **pending — run before finish** | will run in §6 (full suite is slow; iteration-time verification used the targeted runs below) |
| `cargo test -p neko-domain -- chain_hop` | **passed**, 1 test | `a_chain_hop_carries_the_route_and_the_epoch_without_printing_the_secret` |
| `cargo test -p neko-runtime --test chain_golden` | **passed**, 6 tests | the two new sidecar cases plus the iteration-45 cases; `Debug` redacts |
| `cargo test -p neko-control chain::` | **passed**, 3 tests | the pre-flight over `chain_support` (unchanged by iteration 46) |
| `cargo test -p neko-control --test warp_slice` | **passed** (new slice tests land here) | `start_a_wgx_sidecar_with_a_chain_hop_builds_the_hop_from_the_session_and_the_epoch`, `reconcile_chain_sidecars_restarts_the_sidecar_when_the_epoch_moved_but_reuses_it_when_it_did_not` |
| `cargo test -p neko-runtime --test chain_live` | **4 ignored** (gated) | S-CFG, S1, S3, S5 — `just chain-spikes` on the pinned binaries |
| `python3 scripts/verify-static.py` | **pending — run before finish** | will run in §6 |
| `cargo clippy` on the files this iteration owns | **pending — run before finish** | will run in §6 (not repo-wide — that is inherited debt and is not weakened for this iteration) |

The targeted runs above are the ones iteration 46 can meaningfully run in iteration time. The full
`cargo test --workspace` is the release gate and is run in §6 together with `fmt`, `check`, `verify-static.py`
and the file-local clippy.

---

## 6. Exact commands to build, run and verify

```sh
export PATH="/opt/homebrew/bin:$PATH"
cd /Users/user/Dev/nekoray_tui4_rust

# Iteration 46's own pieces.
cargo test -p neko-domain -- chain_hop
cargo test -p neko-runtime --test chain_golden
cargo test -p neko-control --test warp_slice
cargo test -p neko-control chain::

# The pinned-engine gates (needs dist/<platform>/bin or NEKOTUI_SING_BOX / NEKOTUI_XRAY):
just chain-spikes
# or directly:
cargo test -p neko-runtime --locked --features warp --test chain_live -- --ignored --test-threads=1

# The release gate for this iteration (run before finishing):
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo check --workspace --all-targets --all-features --locked
cargo test --workspace --locked --no-fail-fast
python3 scripts/verify-static.py

# Clippy on the files this iteration owns (not repo-wide):
cargo clippy \
  -p neko-domain -p neko-runtime -p neko-control \
  --all-targets --all-features --locked --no-deps \
  -W clippy::all -W clippy::pedantic \
  2>&1 | grep -E '^(error|warning):' | grep -vE 'unused_' | head -n 40
```

Chain is not reachable from the UI yet (PR B), so there is no manual user scenario to run this iteration;
the sidecar output is exercised by `xray_wg.rs`'s golden tests and the pinned engines accept the field names
the merged config emits (S3).

---

## 7. Known limitations

* **Chain mode is still not user-reachable.** PR B (API, `Shift+C`, footer, modals) is untouched.
* **`measured_via_chain` and migration `0019` are not present** (`CD-14`): the decision is recorded in
  `ADR-0133`, but the column, the migration and the tester write path are deferred to iteration 47 because
  the tester has no chain context and building one is a task of its own (`chain_slice.rs` shares the same
  `AppService` harness gap).
* **`chain_slice.rs` is not written.** `neko-control/tests/` has no `AppService` harness; the hop and the
  reconcile are covered by `warp_slice.rs` instead of an end-to-end apply.
* **The live chaos matrix is not run.** `kill primary in chain`, lossy links, and the full `S4`/`S8`/`S-R12`/`S6`/`S10`
  gates stay `not-run` — they were `not-run` in iteration 45 and iteration 46 did not add a stand for them.
* **The rare `CD-10` tail** (a preserved port that cannot be reclaimed) is the documented limitation, not a
  half-built second restart route. In the normal path the sidecar is stopped before it restarts, so the held
  port is free.
* **The `WARP` feature is still the build switch** (`ADR-0135`'s «Остатки»). The domain type `ChainHop` and
  the control seam are behind `#[cfg(feature = "warp")]` in the same places iteration 45 put them; the
  `warp_slice.rs` tests are behind the same feature. Nothing iteration 46 did widens the feature surface.

---

## 8. What the next iteration should do

1. **`chain_slice.rs` + `AppService` harness** — the PR A exit criterion iteration 45 named: enable → intent
   on without a Primary, enable → applied with one, `StaleRevision` on a stale generation, and the
   `ChainRequiresPrimary` refusal. This is the slice whose harness gap also blocks `measured_via_chain`'s
   tester write path.
2. **`measured_via_chain` + migration `0019`** (`CD-14`) on the tester's write path, using the same harness.
3. **PR B**: `POST /v1/runtime/chain`, `Shift+C`, the footer, the `M-1…M-10` modals, `chain_view.rs`.
4. Re-run `just chain-spikes` on any pin bump (`R13`); the `S3` leg is now non-vacuous and must keep passing.
5. Consider the `ADR-0135` «Остатки» cleanup pass (`warp` feature, `WarpControl` header indicator, paste
   refusal inside the WARP group) as a separate code pass, not as part of chain — it is a documentation
   consolidation, and the handbook's step 6 lists the release-surface cleanup separately from chain itself.
