# nekotui-rs — iteration 45 report (PR A, the sing-box seam: the compiler builds a chain, and building none changes nothing)

**Status: PARTIAL.**

Base: `HEAD` = `0c495a9` (iteration 44's work is committed; the tree was clean). Iteration 44 closed the
preconditions and left PR A and PR B untouched. This iteration implements the **sing-box seam of PR A**
— the domain contract, the compiler, the port, the coordinator and the control pre-flight — and proves
it: with a chain route the product now emits `chain-in` on the Primary and a `detour` + `chain-hop` on
each AUX; with no route every config is byte-for-byte what it is today.

**What did not change:** there is still no way for a *user* to switch chain on. The API endpoint and
the TUI (PR B) are untouched, so `AppService::set_chain` is reachable today only from a test. The WARP
sidecar seam, the `measured_via_chain` flag and `chain_slice.rs` are deferred with reasons below.

---

## 1. The audit the task asked for

Read against the handbook's strict order, after this iteration:

| Step | Handbook's exit | State after iteration 45 |
|---|---|---|
| Шаг 0 — gates `G0` | `S-CFG`, `S1`, `S3`, `S5` recorded | **passed.** Closed in iteration 44; re-run here after the compiler change and still green (§5). |
| Шаг 1 — `P0.4`, `P0.3` | the golden and the restart test | **passed**, unchanged from iteration 44 (the two gaps it named — a byte-golden of the un-chained WGx config and an actor-level restart test — remain iteration 46's). |
| Шаг 2 — `P0.1`, `P0.2` | both fixed | **passed**, unchanged. |
| Шаг 3 — PR A | domain, runtime, control; `chain_golden`, `chain_slice`, migration `0019`; the `§3.4` exit list | **partly.** The **sing-box path is wired end to end** (domain → compiler → coordinator → control pre-flight) and `chain_golden.rs` is green. Not done: `chain_slice.rs` (no `AppService` harness exists), migration `0019` + `measured_via_chain`, the `WGx` sidecar hop, `epoch`-keyed sidecar restart. |
| Шаг 4 — PR B | API and TUI | **not started.** |
| Шаг 5 — hardening | `§14.3` matrix | **not started.** |
| Шаг 6 — docs | ADR, `CHANGELOG` | **advanced.** ADR-0124 and ADR-0125 written for the two decisions this iteration implements. `0126` (WGx in the sidecar) and `0133` (the measurement flag) still wait for their code. |

## 2. What was done

### 2.1 The domain contract (`CD-01`, `CD-02`, `CD-05`, `CD-21`)

`ChainSession` (intent: port, `SecretString` password, generation), `ChainRoute` (the compiler's twin,
also a `SecretString`), `AppliedChain` (fact: `session_generation`, `epoch`, `primary`) and the
secret-free `ChainSnapshot` join the existing `ChainSupport` table in `neko-domain/src/chain.rs`.
`DesiredRuntime.chain` is the intent, `AppliedRuntime.chain` the fact, `RuntimeSnapshot.chain` what the
UI reads.

The persistence path forced one decision that is not obvious from the handbook: `AppService::
apply_runtime` writes the whole `DesiredRuntime` to `runtime_state.desired_json` before every apply, so
a session stored there would be written to disk with its password. The field is therefore
`#[serde(skip)]`: it lives in memory for the session's life, never reaches the store or the snapshot,
and deserialises to `None` on the next launch — exactly `S-K` ("restart ⇒ chain off").

### 2.2 The port and the session

`neko-runtime/src/chain.rs` gains `choose_chain_port` — the lowest admissible free port in
`20000…32767`, where admissible means `is_chain_port` (inside the window and outside the installation's
own Primary-and-AUX block) — and `create_chain_session`, which generates 32 bytes from the OS-seeded
CSPRNG in standard base64. The chooser is a bind probe, so a port lost to a racing process is retried
by the caller; the handbook accepts that (`§4.6`).

### 2.3 The compiler (`CD-03`, `CD-06`, `CD-08`, `R3`)

`CompileInput.chain: Option<ChainRoute>`. With a route:

* the Primary's config gains `chain_in_inbound` and its route rule is **prepended** — before the TUN
  bridge rule and every user split rule (`CD-06`), and the `chain-in` listener joins the Primary's
  `expected_listeners` so readiness covers it;
* every AUX proxy outbound gains `detour: "chain-hop"`, loses `domain_resolver` (`CD-08`), and one
  `chain-hop` SOCKS outbound is appended for the whole AUX plan (`CD-03`).

With no route, nothing changes. `tests/chain_golden.rs` proves both directions, including the strong
form: stripping the two additions from the chained Primary config yields the plain config **exactly**,
so the additions are the whole change.

### 2.4 The coordinator (`CD-02`, `CD-09`)

The actor owns a `chain_epoch` for its life. It derives the `ChainRoute` from the plan, passes it to
the compiler, and publishes `AppliedChain`/`ChainSnapshot`. `epoch` is incremented when the Primary
slot that carries `chain-in` is (re)started — detected by the semantic hash changing across
`apply_slot` — and an applied chain is cleared when the Primary or the Xray sidecar exits (`S-G`),
while the intent survives.

### 2.5 The control seam (`CD-12`, `CD-16`)

`neko_control::chain` is the pure pre-flight: `check_members` refuses the first AUX that cannot chain
(with the node's protocol named and the block's sentence, no internal term — `R15`), and
`strongest_warning` gives M-10 its input. `AppService::set_chain` toggles intent through the existing
`apply` path: enabling materialises the session once (port + password fixed for the intent's life),
disabling drops it, and a toggle that asks for the current state applies nothing. `toggle_aux` gains the
connect-side half of fail-closed: a **new** AUX is refused with `ChainRequiresPrimary` while intent is
on and no chain is applied (`R2`), because its config would have no hop and would leave directly.

## 3. Changed and new files

### Modified

| File | Change and why |
|---|---|
| `crates/neko-domain/src/chain.rs` | `ChainSession`, `ChainRoute`, `AppliedChain`, `ChainSnapshot`; two new unit tests. |
| `crates/neko-domain/src/runtime.rs` | `DesiredRuntime.chain` (`#[serde(skip)]`), `AppliedRuntime.chain`, `RuntimeSnapshot.chain`; a round-trip test proving the session is not persisted and its password is not serialised. |
| `crates/neko-runtime/src/chain.rs` | `choose_chain_port`, `create_chain_session`, `new_chain_password`; tests for the window, the reservation, the random secret and Debug redaction. |
| `crates/neko-runtime/src/singbox/compiler.rs` | `CompileInput.chain`; `single_config(..., chain)` adds `chain-in` and the first rule; `compile_aux(..., chain)` adds the `detour`, the hop and strips the resolver. |
| `crates/neko-runtime/src/coordinator.rs` | `chain_epoch`; `ChainRoute` derivation; `AppliedChain`/`ChainSnapshot` publication; chain cleared on Primary sidecar/Primary exit; `apply_failure` sets the intent. |
| `crates/neko-control/src/chain.rs` | **new** — the pure pre-flight and the M-10 warning aggregation, with unit tests. |
| `crates/neko-control/src/lib.rs` | registers `chain`. |
| `crates/neko-control/src/app.rs` | `set_chain`, `chain_preflight`, `chain_reserved_ports`; `toggle_aux`'s fail-closed guard; the two `DesiredRuntime` literals carry the session forward. |
| `crates/neko-control/src/zapret.rs`, `crates/neko-tui/src/app.rs` | test fixtures gain the new field. |
| `CHANGELOG.md` | `Unreleased — iteration 45`. |

### New

| File | Why |
|---|---|
| `crates/neko-runtime/tests/chain_golden.rs` | chain off has no chain key and is the whole plan unchanged; chain on adds only the entry, the first rule and the hop; the password never prints. |
| `docs/adr/ADR-0124-…` | intent and fact, and a session that is not persisted. |
| `docs/adr/ADR-0125-…` | the topology: a loopback entry on the Primary and a `detour` on each AUX. |
| `docs/working/nekotui-rs-iteration-45-working.md` | this iteration's working notes. |
| `docs/iteration_reports/nekotui-rs-iteration-45-report.md` | this report. |

Total: 10 modified files, 5 new, `+556 / -10` in the tracked files plus the new ones.

## 4. Architectural decisions

* **ADR-0124** — chain mode is an intent (`DesiredRuntime.chain`) and a fact (`AppliedRuntime.chain`),
  and the session is not persisted. The control layer, not the actor, materialises the session: it is
  already the only writer of `DesiredRuntime` (`CD-16`), already owns the pre-flight (§5.1) and already
  knows the ports the window must avoid. The field is `#[serde(skip)]` because the store persists the
  whole plan. Rejected: persisting the session, keeping it in the actor's own state, and a `String`
  password in the compiler's copy.
* **ADR-0125** — the topology is a loopback `chain-in` on the sing-box Primary plus a `detour` on each
  AUX, whose config never carries `epoch`. Rejected: a bridge process (`R10`), a second `chain-in` in
  the Xray sidecar, Xray's removed `proxySettings`, and letting a split rule override the chain rule.

## 5. Checks

Every command below ran in this environment (macOS arm64, Rust 1.99.0). Nothing is marked passed that
did not run.

| Command | Result | Note |
|---|---|---|
| `cargo fmt --all -- --check` | **passed** | after the last edit |
| `cargo check --workspace --all-targets --locked` | **passed** | warning-free |
| `cargo check --workspace --all-targets --all-features --locked` | **passed** | warning-free |
| `cargo test --workspace --locked --no-fail-fast` | **1195 passed, 0 failed, 6 ignored** | includes the 5 new `chain_golden` tests; the six ignored are the live/ignored suites |
| `cargo test -p neko-runtime --test chain_golden` | **passed**, 5 tests | chain off has no chain key; chain on adds only the entry, the rule and the hop; `Debug` redacts |
| `cargo test -p neko-control chain::` | **passed**, 3 tests | the pre-flight over `chain_support` |
| `cargo test -p neko-runtime chain_live -- --ignored --test-threads=1` | **passed**, 4 tests | S-CFG, S1, S3, S5 re-run on `sing-box 1.14.3` / `Xray 26.3.27` after the compiler change |
| `python3 scripts/verify-static.py` | **191 passed, 0 failed, 1 warned** | the warning is the in-tree `dist/`/`target/` hygiene notice |
| `cargo clippy --workspace --all-targets --all-features --no-deps` | repo-wide red (pre-existing debt); **0 in the files this iteration owns** | the three warnings the new code introduced (two doc backticks, one `int_plus_one`) were fixed |

## 6. Exact commands to build, run and verify

```sh
export PATH="/opt/homebrew/bin:$PATH"
cd /Users/user/Dev/nekoray_tui4_rust

# The chain configs.
cargo test -p neko-runtime --test chain_golden
cargo test -p neko-control chain::

# The pinned-engine gates (needs dist/<platform>/bin or NEKOTUI_SING_BOX / NEKOTUI_XRAY):
just chain-spikes
# or directly:
cargo test -p neko-runtime --locked --features warp --test chain_live -- --ignored --test-threads=1

# The rest of the gate set.
python3 scripts/verify-static.py
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo check --workspace --all-targets --all-features --locked
cargo test --workspace --locked --no-fail-fast
```

Chain is not reachable from the UI yet, so there is no manual user scenario to run this iteration; the
compiler's output is exercised by `chain_golden.rs` and the pinned engines accept the field names it
emits (S-CFG/S1).

## 7. Known limitations

* **Chain mode is still not user-reachable.** `AppService::set_chain` exists and is tested at the
  module level, but the API endpoint, `Shift+C`, the footer and the modals are PR B.
* **The WARP sidecar hop is not wired.** `ensure_dialer_proxy`/`chain_hop_xray` are written and tested
  from iteration 44, but no production path calls them yet: a `WGx` AUX is still `Supported` by the
  table without a hop, so this is the clearest remaining gap before `WGx` in chain works. The
  `epoch`-keyed sidecar restart (`CD-09`) has no consumer until then.
* **`measured_via_chain` and migration `0019` are not present** (`CD-14`): the tester is not chained
  yet, so there is nothing to flag.
* **`chain_slice.rs` is not written.** `neko-control/tests/` has no `AppService` harness — the two
  existing slices drive `WarpAcquire` and `ZapretService` — and building one is a task of its own. The
  pre-flight and the connect guard are covered by `neko_control::chain`'s unit tests instead of an
  end-to-end apply.
* **The actor path is verified by compilation and the pure pieces**, not by an end-to-end test that
  drives `set_chain` through a real coordinator: `chain_golden.rs` proves the compiler, the domain
  tests prove the contract, but "the coordinator passes the route it received" is not yet asserted by
  a test that runs the actor.
* **`compile_plan`'s output is not literally fed to `sing-box check`**; S-CFG checks the builders the
  compiler calls. The structural golden plus the builder gate are the evidence today.
* The daily-outage symptom (a live sidecar with a dead tunnel) and the >10 s TUN-password wait from
  iteration 43/44 are untouched.

## 8. What the next iteration should do

1. **Wire the `WGx` sidecar hop** (`CD-04`, `CD-24`, `CD-09`): thread the chain context into
  `warp.rs`/`xray_wg.rs`, include the hop port and password in the sidecar `spec_hash`, and restart
  the sidecar when `epoch` changes. This is the last piece of the runtime that the `WGx` row of the
  4.5 table promises.
2. **Add `chain_slice.rs`** with a minimal `AppService` harness: `enable → intent on` without a
   Primary, `enable → applied` with one, `StaleRevision` on a stale generation, and the
   `ChainRequiresPrimary` refusal. This is PR A's own exit criterion.
3. **`measured_via_chain` + migration `0019`** (`CD-14`) on the tester's write path, with the tester's
   chain context.
4. **PR B**: `POST /v1/runtime/chain`, `Shift+C`, the footer and the M-1…M-10 modals.
5. Re-run `just chain-spikes` on any pin bump (`R13`).
