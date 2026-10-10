# nekotui-rs — iteration 44 working doc

**Status on the day:** everything below is compiled, formatted and run. The gate set is in
`docs/iteration_reports/nekotui-rs-iteration-44-report.md` §5; this file is the working notes behind
it — what was found, what was decided, and what was deliberately left.

**Base:** `HEAD` = `f4abb70` plus the uncommitted iteration-43 delta. Iteration 43 was written in a
container with no Rust toolchain and no network, so its work had never been compiled.

**Environment:** macOS arm64, Rust 1.99.0 (Homebrew), pinned engines present at
`dist/darwin-arm64/bin/{sing-box,xray}` (`sing-box 1.14.3`, `Xray 26.3.27` — both the pins in
`upstream/`), network reachable, `curl` present.

---

## 1. What iteration 43 left, and what it cost

Iteration 43's own report is explicit that nothing was compiled. Bringing it up found **one real
defect and no compile errors**:

* The Rust compiled first time in both feature configurations. The four "likely first compile
  errors" its report predicted (`GroupId`/`ProfileId`/`ServerId`/`RuntimeConnection` in `app.rs`'s
  test module, the `serde::Serialize` bound, the `BoxFuture` signature, `CHAIN_USER`) did not occur.
* `cargo fmt` was **not** clean — the report predicted this. Applying it reflowed six assertions in
  three test modules.
* `verify-static.py` was **189 checks in the container and 189 here**, but with a different split:
  the container had no `dist/`, `target/` or `.git`, so the archive-hygiene check passed there and
  warns here. The chain checks were present and passing in both.

## 2. The defect: `up_spec` abandoned a live sidecar

Found by reading `up_spec` against `RunningWarp`'s `Drop`, which says in as many words that it does
not kill the child. `up_spec` removed the `running` record whenever the spec differed and then let
`up_inner` call `stop_running` — by which point the record was gone, so `stop_running` found nothing.
The process kept running and kept its port, and the next start-up sweep could not find it because the
drop had already removed the pid file.

Fixed by giving the record three dispositions. `Gone` (the process is already reaped) still drops the
record without calling `stop()`, deliberately: `stop()` polls `try_wait` first and returns an error if
that fails, which would turn a "cannot poll" into a failed restart that used to succeed.

## 3. The gates: what the pins actually said

Run with `cargo test -p neko-runtime --features warp --test chain_live -- --ignored --test-threads=1`.

| Gate | Result | The control that makes it mean something |
|---|---|---|
| S-CFG | pass | `users` → `userz` is refused with `json: unknown field` |
| S1 (config) | pass | the same config **with** `domain_resolver` is also accepted |
| S3 (config) | pass | the plain sidecar config is checked before the merged one |
| S5 | pass | a `chain-in` whose `proxy` is a working `direct` outbound succeeds, and a plain SOCKS inbound routed to `direct` succeeds in each leg |

Two things worth carrying forward:

* **S3 was the risk that mattered.** `finalmask` + `sockopt.dialerProxy` coexisting was the single
  condition that could have forced `WGx` to `Unsupported(WgDisabled)`. It coexists on the pin.
* **S5 was the release blocker.** `sing-box 1.14.3` does not fall back to `direct`. The handbook's
  fear — a chained request leaving from the local interface the moment the chain broke — is not the
  engine's behaviour. That is a property of the pin, so it is re-measured on every bump.

## 4. Deliberate omissions

* **No actor-level `P0.3` test.** The handbook's Шаг 1 exit asks for a test that shows the sidecar
  restarts when the decoy changes. `spec_key_tests` proves the digest follows the spec and that
  `reusable` refuses a mismatch; the actor-level half needs a fake engine binary and a
  `WarpEngineContext`, which `neko-control`'s tests do not build today. Named as a gap rather than
  faked with a test that asserts the predicate again.
* **No byte-golden of the un-chained WireGuard sidecar.** Same reason: it belongs with PR A's
  `chain_golden.rs`, where the compiler gains the parameter that makes the comparison meaningful.
* **`ADR-0124`, `0125`, `0126`, `0133` not written.** They describe intent/applied, topology, WGx in
  the sidecar and the measurement flag — all PR A behaviour. Writing them now would document
  something that does not exist.
* **No attempt at PR A.** Its own exit criteria require `chain_live` runs, and a half-wired runtime is
  worse than an unwired one: it would change the behaviour of a working product while being
  unverifiable in this environment.

## 5. The private-file consolidation

Three `0600` writers and three `0700` directory helpers had grown in `warp/account.rs`,
`warp/engine.rs`, `tester.rs` and `xray/mod.rs`. The handbook names two of them; the other four were
found by grepping for the mode rather than for the name.

The one that mattered: `tester.rs`'s copy used `std::fs::write` and then `set_permissions`, which
leaves the file at the process umask between the two calls. The shared helper does both — the mode as
part of the creation, and a re-apply afterwards so a file left by an older version is corrected.

The three atomic writers (`account.rs`'s store, `profile_store.rs`'s store, `engine.rs`'s pid file)
keep their temp-file-plus-rename logic, which is a different concern, and delegate the mode.

## 6. Journal

- Read the handbook and the research; audited the tree against §2.1's file list and §3's step order.
- Compiled iteration 43's work; `cargo fmt` reflowed three test modules; `verify-static` green.
- Probed S-CFG by hand against `dist/darwin-arm64/bin/sing-box`, including a negative control, before
  writing any harness. Found and fixed a legacy DNS-server format in the first S1 fixture — the
  pinned 1.14.3 removed the `address` form, which is worth remembering for PR A's compiler.
- Wrote `chain_live.rs`; S5 was rewritten once, because its first shape could have passed on a
  rejected password rather than on a refusal to go direct.
- Added the two static invariants and proved both non-vacuous by planting a violation and restoring.
- Fixed the clippy warnings this iteration introduced; verified by attribution that the chain files
  contribute none.
- Consolidated the private-file helpers.
- Ran the full suite: **1173 passed, 6 failed, 6 ignored**; the six are the sandbox's `ps` refusals.
