# nekotui-rs — iteration 43 report (chain groundwork, WARP sidecar supervision, P0 fixes)

**Status: PARTIAL.** Base `nekotui_v42` (iteration 42, commit `4fff482`). The chain feature itself is
**not** delivered: this iteration builds the pure parts of PR A and the four P0 fixes the handbook
requires before PR A. The WARP lifecycle defect that causes the daily internet loss is fixed by a
supervisor. The 10-second TUN-password delay is **diagnosed and not fixed**.

**The build was not compiled and no `cargo` command was run.** The container has no network and no
Rust toolchain. The only executed check is `scripts/verify-static.py`: **192 passed, 0 failed**
(189 before the iteration, plus the three chain invariant checks added here). Everything in Rust
below must be compiled and tested on the maintainer's machine before it is trusted.

## 1. What was done

1. **A WARP sidecar that exits while the applied plan uses it is restarted within seconds** (the
   daily-outage symptom). Root cause: the sidecar's process was checked only on the next connect, so
   a sidecar that died mid-session left its node's traffic dead while the plan still showed as
   applied. Fix: an application supervisor asks the WARP actor every two seconds which sidecars of
   the applied plan have exited, and re-applies the plan once, with a 15-second cooldown per node
   (ADR-0134). The apply restarts the dead sidecar through the existing path.
2. **A changed WARP spec restarts its sidecar** (P0.3, ADR-0128). Before, the actor reused a live
   process for the same node id regardless of its secrets, decoy or endpoint.
3. **Connecting a Primary no longer drops an AUX channel when the plan has no Primary** (P0.1).
   `with_primary` removed the entry at index 0; it now removes the old Primary by its role flag.
4. **The TUN bridge no longer collides with an AUX channel** (P0.2, ADR-0132). The literal
   `2208` was inside the AUX block for bases 2193…2208. The bridge is now `base+16` for those bases
   and stays `2208` for every other base.
5. **Chain protocol policy as one table** (ADR-0127). `chain_support(aux, primary)` answers which
   protocols may run through a chain, derived from the backend each node already requires. Mu and
   Xray-required nodes are refused, Hysteria2 and TUIC are warned, everything else is allowed.
6. **Pure chain configuration builders** (P0.4 and CD-03/04/08): `chain-in` inbound and rule,
   `chain-hop` SOCKS outbound, `detour` setter, `domain_resolver` removal, and the `dialerProxy`
   merge into Xray outbounds that preserves `finalmask` and other `sockopt` keys.
7. **Invariant checks in `verify-static.py`**: the literal `2208` and the name `TUN_BRIDGE_PORT` appear
   only in the port module; `CHAIN_USER` is defined once; `chain_support` is defined once. A planted
   violation makes the check fail (tested).
8. **Chain spike record** (`docs/architecture/chain-spike-results-v1.md`): every live gate is marked
   `not-run` with its reason. None is marked passed.
9. The handbook and research are copied into the repository, as the handbook's own tree requires.

## 2. What was NOT done, and why

- **Chain mode itself** (session state, pre-flight in `neko-control`, `POST /v1/runtime/chain`, TUI,
  migration 0019, the `Shift+C` key, modals). This is PR A's remaining work and PR B. The handbook
  estimates four to five weeks for two people. The pieces built here are not called by any runtime
  path yet.
- **Live spikes S-CFG, S1, S3, S5** (and the others in the handbook's table). They need a network and
  the pinned binaries. Their `chain_live` harness does not exist yet, so `just chain-spikes` cannot
  run. Until S-CFG passes, the field names in `chain.rs` are unconfirmed on the pinned sing-box.
- **The 10-second wait before the TUN password prompt (diagnosed, not fixed).** `connect_primary` and
  `toggle_aux` run the WARP sidecar bring-up (up to 40 s, 8 s per dead variant) before `apply_runtime`,
  which is where the TUN authorisation happens. The sidecar's port is needed by the compiler, so the
  probe cannot simply move after the TUN step. Changing the order of TUN authorisation touches
  ADR-0014 and ADR-0056 and needs its own decision.
- **"Xray hangs after a day with the process alive"** is not confirmed. The supervisor detects process
  exit, not a dead tunnel behind a live process. The Xray source in the archive is a development
  snapshot (26.9.30), not the pinned 26.3.27, so it was not used to explain the hang.

## 3. Changed and new files

| File | Change and why |
|---|---|
| `crates/neko-control/src/app.rs` | `with_primary` removes the old Primary by role (P0.1), plus two tests. `spawn_sidecar_supervisor` / `supervise_sidecars` restart applied sidecars that exited (ADR-0134), wired next to the connection observer. Two constants (`SIDECAR_SUPERVISOR_TICK`, `SIDECAR_HEAL_COOLDOWN`) |
| `crates/neko-control/src/warp.rs` | `Live.spec` records the digest of the spec a process started from. `spec_digest` and `reusable` (P0.3). `up_spec` restarts on a changed spec. New `Command::Exited`, `Actor::exited`, `WarpEngineHandle::exited` for the supervisor. Tests in `spec_key_tests`. The old "no health tick" doc is replaced by a pointer to the supervisor |
| `crates/neko-domain/src/ports.rs` | `TUN_BRIDGE_DEFAULT_PORT` and `tun_bridge_port(base)` (P0.2). Tests: default base, the collision range, the edges, a property over all usable bases, overflow at the largest base |
| `crates/neko-domain/src/chain.rs` | **new.** `CHAIN_USER`, `ChainWarning`, `ChainBlock`, `ChainSupport`, `chain_support`, and the table `chain_support_for`. Tests per row |
| `crates/neko-domain/src/lib.rs` | registers and re-exports the chain module |
| `crates/neko-runtime/src/singbox/compiler.rs` | removes `pub const TUN_BRIDGE_PORT`; `compile_plan` derives the bridge from the base; eight test references now name `ports::TUN_BRIDGE_DEFAULT_PORT` |
| `crates/neko-runtime/src/chain.rs` | **new.** Pure builders (`chain_in_inbound`, `chain_in_rule`, `chain_hop_socks`, `set_detour`, `strip_domain_resolver`, `ensure_dialer_proxy`). Tests for field names and the merge rules |
| `crates/neko-runtime/src/lib.rs` | registers the runtime chain module, with a note that it has no call sites yet |
| `scripts/verify-static.py` | `check_chain_invariants()` with three checks, called from `main()` |
| `CHANGELOG.md` | section `Unreleased — iteration 43` |
| `docs/adr/ADR-0127-…`, `ADR-0128-…`, `ADR-0132-…`, `ADR-0134-…` | the four decisions implemented here (see section 4) |
| `docs/architecture/chain-spike-results-v1.md` | gate status record; all live gates `not-run` |
| `docs/architecture/nekotui-implementation-chain-handbook-v1.md` | copy of the handbook (constitution) |
| `docs/research/nekotui-chain-research-v3.md` | copy of the research (reference) |
| `docs/working/nekotui-rs-iteration-43-working.md` | working doc: causes, progress per file, open questions, commands |
| `docs/iteration_reports/nekotui-rs-iteration-43-report.md` | this report |

Total: 8 modified files (CHANGELOG, `app.rs`, `warp.rs`, two `lib.rs`, `ports.rs`, `compiler.rs`, `verify-static.py`) and 10 new ones (two `chain.rs`, four ADRs, the spike record, two document copies, the working doc), listed by `diff -rq` against the baseline, plus this report.

## 4. Architectural decisions

- **ADR-0127** — the chain protocol policy is one table over facts the node already carries
  (`required_backend`), and the default is "allowed". Rejected: a per-protocol flag (spreads the
  policy) and a default-deny allow-list (every new protocol becomes unusable until someone edits it).
- **ADR-0128** — a live sidecar is reused only for the spec it was started from. The port is not part
  of the identity (ADR-0118). Rejected: field-by-field comparison (a second list to maintain) and
  restarting on every connect (drops a working tunnel on every Enter).
- **ADR-0132** — the TUN bridge port is a function of the block base. Rejected: refusing dangerous bases
  (breaks existing configurations) and a fixed bridge range (changes every installation's TUN config).
- **ADR-0134** — the application supervises the sidecars of the applied plan. The supervisor reads the
  applied plan, not the desired one, so it does not revive a runtime that already failed. It re-applies
  with `generation = applied + 1`, because the coordinator rejects an equal or lower generation. Rejected:
  supervision inside the coordinator (it does not own WARP sidecars), restarting inside the actor (cannot
  rebuild the primary's config), and probing the tunnel every tick (each probe is real traffic).
- **Numbering:** the handbook reserves ADR-0124…0133 for chain decisions. The supervisor takes 0134 so the
  reserve keeps its meaning. ADR-0129–0131 and 0133 remain for the chain PR.

## 5. Checks

| Command | Result | Note |
|---|---|---|
| `python3 scripts/verify-static.py` (baseline, before changes) | **passed**, 189 passed, 0 failed | run on the unmodified repository |
| `python3 scripts/verify-static.py` (final) | **passed**, 192 passed, 0 failed | includes the Rust gross delimiter scan and the three new chain checks |
| Negative test of the chain check (planted `2208` in `neko-runtime/src/chain.rs`) | **passed** (check failed as intended) | shows the check is not vacuous |
| Manual read of the full Rust diff against the baseline | done | found and fixed two misplaced doc comments and one duplicated function; see the working doc |
| `cargo fmt --all -- --check` | **not-run** | no `cargo` in the container. Comments and log strings over 100 columns were left as rustfmt leaves them; the `exited` signature was wrapped by hand |
| `cargo check --workspace --all-targets --locked` | **not-run** | no `cargo` and no network |
| `cargo test --workspace --locked --no-fail-fast` | **not-run** | no `cargo` and no network. New tests: `tun_bridge_tests` (5), `chain` in domain (4), `chain` in runtime (9), `with_primary` (2), `spec_key_tests` (2) |
| `cargo clippy --workspace --all-targets --all-features --no-deps -- -D warnings` | **not-run** | no `cargo` |
| `chain_live` (S-CFG, S1, S3, S5) | **not-run** | no network, no pinned binaries, harness not yet written |

Nothing in this table is marked passed unless the command ran. The Rust changes are unverified until the
`cargo` commands below pass.

## 6. Exact commands to build, run and verify

```sh
export PATH="/opt/homebrew/bin:$PATH"          # macOS; Linux: normal rustup PATH
cd nekotui-rs
python3 scripts/verify-static.py               # expect: 192 passed, 0 failed
cargo fmt --all -- --check                     # may need a formatting pass (see section 5)
cargo check --workspace --all-targets --locked
cargo test -p neko-domain --locked             # tun_bridge_tests, chain
cargo test -p neko-runtime --locked            # chain, singbox compiler
cargo test -p neko-control --locked            # with_primary, spec_key_tests
cargo test --workspace --locked --no-fail-fast
cargo clippy --workspace --all-targets --all-features --no-deps -- -D warnings
just dev                                       # manual: WGx node in the plan, then `kill -9` the xray child
                                               # expect in the log within ~4 s:
                                               # "a WARP sidecar exited; restarting the connections that use it"
```

Likely first compile errors, if any: `ServerId`, `GroupId`, `ProfileId` and `RuntimeConnection` in the
`app.rs` test module; the `serde::Serialize` bound on `spec_digest`; the `BoxFuture` signature of
`WarpEngineHandle::exited`; `neko_domain::CHAIN_USER` in `neko-runtime/src/chain.rs`.

## 7. Known limitations

- **The TUN-password delay on WGx connects is not fixed** (section 2). Connects to a cold WGx node still
  wait for the sidecar bring-up before the TUN authorisation.
- **A sidecar whose process is alive but whose tunnel is dead is not detected.** The supervisor sees
  process exit only.
- **If a sidecar cannot restart,** the supervisor retries the apply every 15 seconds and logs an error
  each time. There is no loop, but the log will repeat.
- **The chain policy and builders are not called** by any runtime path, so they have no user-visible
  effect yet.
- **The TUN bridge port is not stable across bases 2193…2208.** Nothing outside the compiler reads it
  by number.
- **Not compiled.** Every Rust change is unverified until the commands in section 6 pass.

## 8. What the next iteration should do

1. **Compile and test this iteration** on the maintainer's machine (section 6). Fix whatever the compiler
   reports, then run the manual supervisor check on a live WGx node.
2. **Decide the TUN-password order (R2)** with an ADR. Options: pre-authorise TUN before the sidecar
   starts, or start the sidecar in parallel with one password request. Measure first on the stand.
3. **Decide whether to detect a dead tunnel behind a live process.** If the stand reproduces it, a
   bounded probe on a long-idle sidecar is the candidate, and it needs an ADR because each probe is real traffic.
4. **Run the spikes** S-CFG, S1, S3, S5 on the pinned binaries once there is a network. Write `chain_live.rs`
   and the `just chain-spikes` recipe as part of PR A. Record the results in `chain-spike-results-v1.md`.
5. **Start PR A's remaining work:** `ChainSession` and `AppliedChain`, the pre-flight in `neko-control` that
   calls `chain_support`, the golden tests for chain-off (byte-identical configurations), and migration 0019.
6. Carry forward: `project.json` still says iteration 30; the `plan_test_route` reuse across
   `NEKOTUI_HOME`s from iteration 30 remains open.

## 9. Archive contents

- `docs/iteration_reports/nekotui-rs-iteration-43-report.md` (this file)
- `docs/working/nekotui-rs-iteration-43-working.md`
- `nekotui-rs-iteration-43-result.zip` — the full repository, without build outputs or caches
- `nekotui-rs-iteration-43.patch` — unified diff against `nekotui_v42`, for review without unpacking
