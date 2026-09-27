# neko-zapret — Bootstrap Z3 record (Linux raw-tier: argv compiler, supervised `nfqws`, pinned acquisition, fifth runtime plane, live path)

**Status:** implemented; the **live path is now complete** (§15), the exit criterion is **not executed** (§1).
**Date:** 2026-09-26 (initial slice), 2026-09-26 (completion slice, §15).
**Scope:** `docs/architecture/zaprs-implementation-foundation-handbook-v1.md` §4 «Bootstrap Z3 — Linux raw-tier
(первый живой движок)», items 1–5. Item 6 (the flag-gated integration test) is not implemented and is carried
into Z4's ledger; §1 explains why it cannot be discharged on this host at all.

This document is the audit trail for Z3. It records the one §4 item that was implemented as a *deviation*
(item 5 — fetch instead of build), the two handbook contradictions the slice had to resolve to be writable at
all, the one place where the persisted status enum is narrower than the runtime's, and the two things Z3
deliberately left for later so that "not done yet" is a recorded decision rather than an omission (§10.1 and
§10.2 were two such things and are now resolved by §15; §10.3 and §10.4 remain). The code is the source of
truth; this file records *why* it is shaped the way it is.

**Reading order for the second half.** §1–§9 and §11–§14 were written when the fifth plane landed and the two
prerequisites §10 named were still missing. §10.1 and §10.2 are now **resolved**, and §15 records the
completion slice that resolved them, the four decisions it had to take, and the re-verification. Where §1 and
§15 disagree about what exists, §15 is current.

---

## 1. Exit criterion — what is met, and what is not

> **Выходной критерий Z3:** на Linux CI-раннере активация IR-стратегии реально поднимает `nfqws`, тестер (Z5)
> подтверждает connectivity к локальному TLS-эндпойнту, деактивация останавливает процесс и снимает nft-правило.

**Still not executed, and no longer for want of code.** Every clause now has an implementation behind it; what
is missing is a host that can run one. This is the honest state: "implemented and unit-tested" and
"demonstrated on a runner" are different claims, and only the first is being made.

| Clause | State |
|---|---|
| «активация IR-стратегии реально поднимает `nfqws`» | Complete end to end (§2, §15): the strategy is staged, the queue is fed, the process is spawned. **Never executed against a real engine** — there is no Linux runner with `CAP_NET_ADMIN` on this host (§10.3). |
| «тестер (Z5) подтверждает connectivity» | The tester is Z5. It does not exist. |
| «деактивация останавливает процесс» | Implemented and unit-tested (§7, §15): `ZapretStop`, `stop_all` ordering, the `nfqws` `stop` path, and the journal reap. Not exercised against a live process. |
| «снимает nft-правило» | Implemented (§15.1). The rule is created by `capture::CaptureRule::install` and removed by `CaptureRule::remove`, which `NfqwsEngine::stop` calls on every stop. Not exercised against a live kernel. |

### 1.1 The handbook is wrong about who builds the nft rule (the caller now exists)

§1 п.11's rationale column says the interface-aware alternative was skipped because
«`winws`/`nfqws` принимают `--wf-tcp`/`--wf-udp`, а не exclude-by-interface напрямую». For `winws` that is true.
For `nfqws` it is **false**, and this is load-bearing for the exit criterion.

Measured in `nfq/nfqws.c` at the pinned tag `v72.13`:

- `--wf-tcp`, `--wf-udp`, `--wf-l3`, `--wf-raw`, `--wf-iface` are declared inside `#ifdef __CYGWIN__`
  (`nfq/nfqws.c:2268-2275`), i.e. they are `winws` options that the Cygwin build of the same binary accepts.
- The Linux branch of `exithelp()` (`nfq/nfqws.c:1767-1769`) offers `--qnum=<nfqueue_number>` and nothing else
  of that kind. `params.qnum` defaults to `-1` (`:2328`) and `main` refuses to run without it
  (`:3449`, `"Need queue number (--qnum)"`).
- The only thing the engine does with `--qnum` is `nfq_create_queue` (`:237`) — bind a socket to a queue.
  It never touches nftables or iptables; the binary does not link `libnftnl`.

So on Linux the capture window is a **firewall rule we must create**, of the form
`... queue num $QNUM bypass`, and `nfqws` will simply sit bound to a queue that nothing feeds. Z3's compiler
already knows this and refuses to pretend otherwise: `CompiledArgv`'s doc comment states that the window
"changed hands" rather than being dropped, and that the caller must build the rule from the same
`ZapretStrategySpec::window` the compiler read. At the time of writing that caller did not exist — nothing in
Z3 built the rule, so nothing removed it either, and the exit criterion's last clause was unsatisfiable as
written. **The caller now exists: `crates/neko-runtime/src/zapret/capture.rs`, see §15.1.**

The handbook gap (`11-1-nfqws-wf-flags`, §11) stands: the handbook still does not say who builds the rule.

---

## 2. What Z3 added

`git diff HEAD --stat` over the slice, plus the two new files:

| File | Lines | Responsibility |
|---|---|---|
| `crates/neko-runtime/src/zapret/compiler.rs` | 3142 (committed at `ab5d26d`, unchanged here) | `compile(spec, target)` → `CompiledZapretConfig::{Argv, Toml}`; the `NfqwsArgv` branch is Z3 item 1 |
| `crates/neko-runtime/src/zapret/capabilities.rs` | 994 | `ZapretEngineResolver` (§11.3); probes, never searches `PATH` |
| `crates/neko-runtime/src/zapret/engines/nfqws.rs` | 8 tests | the supervised Linux process; Z3 item 2 |
| `crates/neko-runtime/src/zapret/supervisor.rs` | 764 | the §11.4 contract, `ZapretEngineHealth`, and the §10.1 `ZapretEngineSlot<E>` owner-actor |
| `crates/neko-runtime/src/zapret/host.rs` | **188 (new)** | `HostEngine` — the one type the coordinator names on every platform |
| `crates/neko-runtime/src/zapret/proxy.rs` | 85 | the §11.6 proxy-tier placeholder |
| `crates/neko-runtime/src/coordinator.rs` | 1705 (+779) | the fifth runtime plane and the §1 п.11 exclusion |
| `crates/neko-store/migrations/0005_runtime_journal_zapret_slot.sql` | **38 (new)** | widens `runtime_journal.slot` to admit `zapret` |
| `crates/neko-platform/src/elevation.rs` | — | `CapabilityRole{Tun, ZapretEngine}`; Z3 item 3 |
| `upstream/zapret.toml`, `upstream/zapret-for-mac.toml` | — | the pinned engine releases (§3) |
| `tools/xtask/src/main.rs`, `justfile` | — | `xtask zapret-engine` and the §18 recipes; Z3 item 5 |

The workspace-visible surface added by this slice is exactly one new field and one new method family:

- `neko_domain::RuntimeSlot::Zapret` and `SlotStates::zapret` (the fifth plane, §4);
- `neko_runtime::RuntimeHandle::{subscribe_zapret, zapret_snapshot, zapret_apply, zapret_stop}`.

Everything else is private to the runtime. `RuntimeManager::spawn` gained a fourth parameter
(`zapret_engines: ZapretEngineResolver`), which is the only signature change outside `neko-runtime`; both
binaries pass `ZapretEngineResolver { install_root, release_mode: false }` and the resolver's search stays
lazy until the first `ZapretApply`.

---

## 3. §4 item 5 was implemented as a deviation: the engine is fetched, not built

§4 item 5 says «`xtask::Command::ZapretEngine{target: Linux}` — сборка `nfqws` из исходников зафиксированного
тега `zapret1`». Two things about that sentence are wrong, and both were measured rather than assumed:

1. **There is no tag `zapret1`.** Upstream tags are `v72.13`-style; `v72.13` is the newest release.
2. **A source build is not turnkey**, which the standing instruction for this track makes disqualifying.
   `nfq/Makefile` links `-lz -lnetfilter_queue -lnfnetlink -lmnl` and uses GCC-only `-flto=auto`, so building
   would require gcc, make, zlib and three sets of `-dev` headers on the user's machine. Upstream's own
   `install_prereq.sh` cannot be delegated to: it needs root, sources eight helpers from `common/`, and runs an
   interactive firewall dialog.

Measured against the release: `zapret-v72.13.tar.gz` already contains `binaries/linux-x86_64/nfqws` and
`binaries/linux-arm64/nfqws`, both **statically linked** (`file`: "ELF 64-bit LSB executable, … statically
linked"), with per-file digests published in a `sha256sum.txt` asset shipped separately from the archive. A
static binary needs no libc match and no runtime package, so `just zapret-engine-linux` is a download and a
digest check — nothing installed.

Z3 therefore fetches. `upstream/zapret.toml` pins the archive digest **and** each member's digest, so the file
that will later run with `CAP_NET_ADMIN` is pinned by content rather than by position. The accepted costs are
recorded, not hidden: the Linux binaries are UPX-packed, so the code that runs as root is not inspectable, and
the packer stub is one more layer to trust. `x86_64-apple-darwin` has no engine at all, because upstream
publishes only arm64 — that is `available: false`, not "broken", which is exactly the distinction §9.3 step 4
needs in order to refuse a `RawRequired` strategy and merely warn for a `RawSupported` one. Full decision:
`docs/adr/ADR-0028-zapret-engine-acquisition.md`.

---

## 4. The fifth plane (§11.1): a plane that owns no port

§11.1 inserts a fifth row into the Base Handbook §25 rule 13 table:

```
Primary | privileged TUN sidecar | AUX | System proxy | Zapret raw-tier   ← НОВОЕ
```

The reason it is a *plane* and not a mode of the AUX plane is that it shares no resource with any of them. It
owns no socket and no port, because `WinDivert`, `NFQUEUE` and `pf` operate below the layer at which "a proxy
port" exists. That has three concrete consequences in the code, each of which is a place where a naive
implementation would have reused the wrong mechanism:

1. **A separate watch channel.** `RuntimeHandle` gained `zapret_rx: watch::Receiver<ZapretEngineSnapshot>`
   rather than a field on `RuntimeSnapshot`, because `RuntimeSnapshot`'s slot array is about *ports* and this
   plane contributes none. A `ZapretEngineSnapshot` also carries `generation`, `pid` and `status` that the
   port-shaped slots do not.
2. **No port allocation.** `preserve_role_ports`/`assign_missing_ports`/`validate_requested_ports` are
   untouched: the plane never enters the port bookkeeping, and a test asserts that a running engine
   contributes no `ObservedSlot` port.
3. **Its own journal slot.** `RuntimeSlot::Zapret` is persisted in the same `runtime_journal` table, which
   required a migration (§9).

The one thing the plane *does* share is a refusal: it cannot be active at the same time as TUN on Windows and
Linux. That coupling is deliberately **not** expressed in `RuntimeSlot` — the type names the slot, not the
conflict — and lives in the coordinator as one predicate (§5).

---

## 5. §1 п.11 vs §9.6: which error code the exclusion returns

The handbook contradicts itself, and the slice had to pick one code to return:

- **§1 п.11**: «Windows/Linux: явный запрет … UI/API возвращают `ErrorCode::RuntimeConflict`».
- **§9.6**: `ZapretMutualExclusionTun,  // попытка включить raw-tier при активном TUN на Windows/Linux (§1 п.11)`
  — a dedicated variant whose own comment points back at §1 п.11 as its justification.

**Decision: `ZapretMutualExclusionTun` wins.** §9.6 is the *error contract* — the section whose entire purpose
is to enumerate the codes — and its description matches this situation verbatim, whereas §1 п.11 mentions
`RuntimeConflict` in passing inside a rationale column. Returning the general code would also leave the specific
variant permanently unused, which makes it dead weight in a public enum that other platforms will serialise.
The predicate is one function, `mutual_exclusion_error(exclusive, tun_live, raw_live)`, so the choice is made in
one place and asserted by `the_exclusion_reports_the_specific_zapret_code`.

Three further properties of the implementation are worth stating because they are what make the rule testable
from a single host:

- **The platform policy is a parameter, not a `cfg`.** `tun_and_raw_tier_are_mutually_exclusive()` is
  `cfg!(any(target_os = "linux", windows))`, but `mutual_exclusion_error` takes the policy as a `bool`. Both
  platforms' behaviour is therefore exercised by unit tests on macOS.
- **It is enforced in both directions.** On the zapret side, `zapret_apply` refuses to start the engine while
  TUN is live. On the TUN side, `apply` gained an explicit check after `normalize` that refuses a TUN enable
  while the engine is alive. A one-directional check would let the conflict in through whichever door the user
  used second.
- **`Degraded` counts as alive.** `ZapretEngineHealth::is_alive()` is `Running | Degraded`; `is_ready()` is
  `Running` alone. A degraded engine has lost its capture rule but still holds the queue, so it must still
  block TUN — but it must **not** be reported as ready (§7).

macOS was the opposite policy and was handled by *absence*: `tun_and_raw_tier_are_mutually_exclusive()` was
`false` there, because §1 п.11 makes the macOS daemon interface-aware (`--exclude-if`) and both planes may run.
That was a policy statement in the same predicate, not a special case elsewhere.

> **Corrected by ADR-0030 (2026-09-27).** The premise is false: the pinned upstream has no `--exclude-if`
> flag at all, and its real gate — "a tunnel interface holds the IPv4 default route" — is tripped by our own
> TUN profile, which compiles `auto_route: true`. The predicate now returns `true` on every platform. The
> Z3 note above about §1 п.11's *rationale* being wrong about `--wf-tcp`/`--wf-udp` is a separate finding and
> still stands.

---

## 6. The supervisor contract: §11.4's three methods, plus two

§11.4 specifies three methods and leaves the trait-object-vs-macro choice to the implementer:

```rust
async fn start(&mut self, config: CompiledZapretConfig) -> Result<(), PublicError>;
async fn stop(&mut self)  -> Result<(), PublicError>;
async fn health(&mut self) -> ZapretEngineHealth;
```

Z3 implements those three as a native `async fn` trait (`pub trait ZapretEngineSupervisor: Send`) and adds two:

```rust
fn pid(&self) -> Option<u32>;
fn privileged(&self) -> bool;
```

Both are additions, and both are load-bearing rather than convenience:

- `pid` is what `ZapretEngineSlot::journal_record` writes into `runtime_journal.pid`, and recovery only reaps a
  process after `ProcessIdentity::inspect` matches the recorded `process_start_id` against a live PID. Without
  `pid` there is no journal record, and without a journal record an orphaned root-owned NFQUEUE holder survives
  a crash — the exact failure the journal exists to prevent.
- `privileged` is what `RuntimeJournalRecord.privileged` records, and recovery uses it to choose between an
  unelevated kill and a privileged one. Getting it wrong means a recovery that silently cannot reap the
  process.

`ZapretEngineHealth` is transcribed verbatim from §11.4 (`Running`, `Degraded { reason }`, `Stopped`,
`Failed { error }`) with two `const fn` predicates added (`is_ready`, `is_alive`). Those predicates exist so
that the "alive but not doing its job" distinction is expressed once, in the type, instead of as an ad-hoc
`matches!` at each of the three call sites that need it (the TUN exclusion, the observed-slot projection, and
the health tick).

---

## 7. The slot's state machine (§10.1) and why it is generic

§10.1 requires one owner-actor per raw-tier engine slot. `ZapretEngineSlot<E>` is that actor, and it is generic
over the engine on purpose: the real engine exists only on Linux, but the state machine — the part with the
rollback, the generation counter and the plan-hash comparison — must be exercisable on the developer's machine.
The tests drive a `ScriptedEngine` that fails on the *n*-th `start` call, which is what makes the rollback path
reachable at all: the same configuration has to succeed the first time and fail the second.

The rules the machine enforces, each with its own test:

| Situation | Behaviour |
|---|---|
| start, engine confirms | record strategy + generation + plan hash |
| start, engine fails | leave **no** active strategy; the failure is the state |
| same config requested again | do **not** restart (plan-hash comparison) |
| different config requested | stop, then start; on failure, `restore` the previous config |
| replacement fails *and* rollback fails | say so in the message rather than claim success |
| stop | clear strategy/plan/config, **keep** the generation |
| `Degraded` | still reports the reason |
| `Failed` | keeps the error detail |

The generation is deliberately not reset by `stop`. It is the counter the journal and the events use to
distinguish "the same plan, applied again" from "a new application", and resetting it would make two different
applications look identical to recovery.

The plan hash is a SHA-256 over the compiled configuration, length-prefixed and target-tagged
(`w`/`n`/`t` for `WinwsArgv`/`NfqwsArgv`/`ZapretdToml`). Length-prefixing is what stops a concatenation
ambiguity — two different argv vectors whose naive join collides must not compare equal — and the target tag is
what stops the same strategy compiled for two platforms from being considered the same plan. Both are asserted
by `the_plan_hash_separates_configurations_that_a_join_would_merge`.

---

## 8. `Degraded` has no home in the persisted status enum

`neko_domain::ZapretEngineStatus` is `{ Idle, Starting, Running, Stopping, Failed }` — transcribed from §6, and
it has **no** `Degraded`. `ZapretEngineHealth` does. The projection is therefore lossy in one direction, and Z3
resolves it explicitly rather than by accident:

- `Degraded` maps to `ZapretEngineStatus::Running` **with the reason written into `last_error`**. Marking it
  `Failed` would be wrong (the process is up and will recover when the rule returns), and dropping the reason
  would lose the only signal the user has.
- `Stopping` maps to `RuntimeStatus::Stopped`, because the coordinator's apply and stop are single round-trips —
  no caller can ever observe the intermediate state, and inventing a `RuntimeStatus::Stopping` variant to hold a
  value nobody reads would be new enum surface with no consumer.

The mapping is total and asserted by `the_status_mapping_is_total`, so adding a variant to either enum later is
a compile error rather than a silent fall-through.

---

## 9. The journal widening (migration 0005)

`runtime_journal.slot` was `CHECK(slot IN ('primary','tun','aux'))` (`0001_initial.sql:114`), so persisting a
zapret record required widening it. SQLite cannot alter a `CHECK` in place, so `0005` rebuilds the table with the
documented create/copy/drop/rename sequence.

It differs from `0004_zapret.sql` in two ways that made it much simpler, and both are asserted:

- **No `PRAGMA foreign_keys` dance is needed.** `0004` had to disable enforcement because `DROP TABLE groups`
  cascades into `servers`/`subscriptions`. Nothing references `runtime_journal` and it references nothing, so
  the implicit `DELETE FROM runtime_journal` that `DROP TABLE` performs cannot cascade anywhere. `migrate()`
  therefore runs `0005` inside a plain transaction.
- **Nothing to recreate.** `runtime_journal` carries no index beyond its `PRIMARY KEY`, so unlike `0004` there
  is no index to rebuild after the drop.

The regression test seeds a populated v4 journal (`primary`/`tun`/`aux` with PIDs and a `config_path`),
migrates, and asserts that all three rows survive with their values intact, that `'zapret'` is now admissible,
that a bogus slot is still rejected, and — the one that matters most — that a **second** `migrate()` is a no-op
rather than a second rebuild. A re-run rebuild would silently truncate the journal and disable crash recovery
for every live slot, which is a failure mode that no single-pass test would catch.

`neko-store`'s actor maps the slot both ways and orders it last in `load_runtime_journal`, with an explicit
`ELSE 99` fallback so a future slot cannot be silently reordered.

---

## 10. What Z3 deliberately did not do

### 10.1 Asset materialisation — **RESOLVED in §15.2**

`HostEngine::new` does **not** create the engine's run directory. `nfqws` resolves the asset names in its argv
(fakes, hostlists, ipsets) against its **working directory** — it never reads `EXEDIR` — and materialising those
assets from the catalog was a separate slice. Creating an empty directory would let the engine start and then
fail to open every hostlist it was handed, which is a worse failure than refusing up front: the process would
look alive while doing nothing.

Resolved by `crates/neko-runtime/src/zapret/assets.rs` plus the `CompiledArgv::assets` handover that feeds it;
the staging step is what now creates the run directory. See §15.2.

### 10.2 The packet-steering rule — **RESOLVED in §15.1**

See §1.1. Nothing created the `queue num $QNUM` rule, so nothing removed it. The compiler already recorded the
handover; the consumer was missing. Resolved by `crates/neko-runtime/src/zapret/capture.rs`. See §15.1.

### 10.3 The §19 flag-gated integration test

§4 item 6 asks for a test that starts a real `nfqws` against a local TLS server on a `CAP_NET_ADMIN` runner.
It is not written, because it cannot be run here: this host is macOS, and `neko-runtime`'s Linux path cannot even
be *cross-checked* locally — `reqwest`'s `rustls` feature pulls in `aws-lc-sys`, whose build script needs cmake
and a Linux C toolchain. The working substitute used throughout Z3 was to relax the platform gate temporarily
and run clippy and the tests on macOS, then restore it. A test that can never execute is worse than a recorded
gap, so the gap is recorded.

The substitute is not a Linux run and is not recorded as one, but it is not ceremony either: it found **two
genuine defects** that `cargo clippy --workspace` on macOS can never see, because the arm containing them is
`cfg`-ed away (§12.2, §15.3). One was a hard `E0061` — `tun_command` still calling
`linux_capabilities_ready(&tun_binary)` with one argument after the signature gained a `role` parameter. The
other was a `needless_return` that only becomes a finding once the sibling arm is gone. Both are fixed. The
procedure that caught them — relax, verify, restore, then re-relax and confirm the restored text is
byte-identical to the verified text — is the honest maximum available on this host, and it is recorded in
`project.json` as such.

### 10.4 `zapret-golden-refresh` (§18)

Deferred to Z4. It is a pin-bump tool whose own acceptance test is that refreshing from the current pins is a
byte-for-byte no-op; it has nothing to do with the raw-tier engine. `fixtures/zapret/README.md` records the
deferral.

---

## 11. Handbook gaps found by Z3

Two new entries, both added to `project.json`'s `handbookGapsFound`:

1. **`11-1-nfqws-wf-flags`** — §1 п.11's rationale column states that `nfqws` accepts `--wf-tcp`/`--wf-udp`.
   It does not; those options are `#ifdef __CYGWIN__` in `nfq/nfqws.c` and are `winws`-only. On Linux the
   capture window is a firewall rule the caller must build, and the handbook never says who that caller is,
   which is why the Z3 exit criterion's «снимает nft-правило» clause has no owner. Measured evidence in §1.1.
2. **`10.2-zapret-apply-strategy-id`** — §10.2's `Command::ZapretApply` sketch carries only
   `{ config, reply }`, but the snapshot the command produces has an `active_strategy_id` field, and
   `zapret_set_active` has to persist *which* strategy is live. The variant implemented here is
   `ZapretApply { strategy_id, config, reply }`; the extra field is required by the persisted schema the same
   handbook defines in §6.

---

## 12. Verification

Run on 2026-09-26 on macOS 26.6.2 arm64, `cargo 1.98.1`, with `export PATH="/opt/homebrew/bin:$PATH"`.

### 12.1 The fifth-plane slice (initial)

The table below and the counts in this subsection describe the *initial* slice only; §12.2 is the current
state of the whole step.

| Command | Result |
|---|---|
| `cargo fmt --all -- --check` | clean (after `cargo fmt --all`) |
| `cargo check --workspace --all-targets --all-features` | clean, except the 2 pre-existing `unused Result` warnings in `singbox/compiler.rs` |
| `cargo clippy -p <crate> --all-targets --all-features --no-deps` | no findings in any file added by this slice; see the deviation note below |
| `cargo test --workspace --locked --no-fail-fast` | 20 targets ok; **one** target fails: `neko-tui --lib`, 2 tests in `traffic.rs`, both pre-existing and reproduced with this slice's changes absent |
| `scripts/verify-static.py` | 79 passed, 1 failed — the always-failing "no generated build caches" check, pre-existing |

New tests added by this slice: **24** (13 in `zapret/supervisor.rs`, 10 in `coordinator.rs`, 1 in
`neko-store/src/migrations.rs`). All 172 zapret tests in the workspace pass.

**Clippy deviation, recorded rather than hidden.** Three findings in `coordinator.rs` are attributable to this
slice and were left in place because they are the file's own pervasive, pre-existing pattern rather than a
choice made here: `must_use_candidate` on the two new `RuntimeHandle` getters (five pre-existing siblings in the
same `impl` block carry the same finding), `ref_option` on `refresh_zapret`/`zapret_apply` (four pre-existing
sibling helpers take `&Option<RunningSlot>`; diverging would make one call site pass two different shapes), and
`result_large_err` on `zapret_apply`'s `ZapretFailure` (the pre-existing `apply` returns `ApplyFailure`, the same
shape, 352 bytes against 248). Fixing them means either touching pre-existing code outside this slice's scope or
making the new helpers inconsistent with their neighbours. The three findings that were genuinely new and
self-contained — `unused_async_trait_impl` on the two `match *self {}` impls, and
`field_reassign_with_default` in a test — were fixed, with the lint silenced by a scoped `#[allow]` and a
comment where the trait's `async fn` contract makes the lint a true-but-unavoidable observation.

### 12.2 The whole of Z3, after the completion slice

| Command | Result |
|---|---|
| `cargo fmt --all -- --check` | clean |
| `cargo check --workspace --all-targets --all-features` | clean, except the 2 pre-existing `unused Result` warnings in `singbox/compiler.rs` |
| `cargo clippy -p neko-runtime --all-targets --all-features --no-deps` | **no findings in `src/zapret/**`** |
| `cargo clippy -p neko-domain … --no-deps` | no findings in `src/zapret.rs` |
| `cargo clippy -p neko-platform … --no-deps` | no findings attributable to this slice (2 pre-existing findings on `tun_command`, unchanged line count) |
| `cargo test --workspace --locked --no-fail-fast` | 21 targets ok; **one** target fails: `neko-tui --lib`, 2 tests in `traffic.rs`, both pre-existing |
| `cargo test -p neko-runtime --locked` | 138 lib tests + 7 golden-parity tests, all pass |
| `cargo test -p neko-domain -p neko-import -p neko-platform --locked` | 24 / 120 / 11, all pass |
| `scripts/verify-static.py` | 79 passed, 1 failed — the always-failing "no generated build caches" check, pre-existing |

Test count went from 127 to **138** in `neko-runtime`'s lib target. The 11 that appeared are not new
assertions alone: `engines/mod.rs` previously gated `nfqws` to `target_os = "linux"`, so its whole test module
was **not compiled on macOS at all**. That gate is gone (§15.3), which is why the pre-existing `nfqws` tests
also started running on this host.

**Local verification of the Linux-only paths.** The new platform code — `CapabilityRole::ZapretCapture`,
`elevation::zapret_capture_command`, and `capture`'s applier — is `#[cfg(target_os = "linux")]`, so it does not
compile on this host by default. It was verified by temporarily rewriting the gates
(`target_os = "linux"` → `unix`, and the `macos`/`windows` arms → `any()`), running clippy and the tests with
the Linux branch active, and restoring the files. That pass found **two genuine defects** that would otherwise
have reached CI unverified:

1. `tun_command` still called `linux_capabilities_ready(&tun_binary)` with one argument after the signature
   gained a `role` parameter — a hard `E0061` on Linux.
2. `CaptureRule::install` used an explicit `return` for its Linux arm, which `needless_return` rejects once the
   other arm is `cfg`-ed away.

Both are fixed, and the relaxation was re-run against the restored files to confirm the verified text and the
committed text are the same. The evidence for the Linux-only paths on this host is therefore "compiles and its
tests pass under a relaxed gate", not "ran on Linux" — the same standard §10.3 records for the rest of Z3.

---

## 13. Commit state

`HEAD` is `ce1d0ae` («feat(zapret): implement full raw-tier engine subsystem support»), which contains §4 items
1–3 and 5. The fifth plane and this completion slice are **uncommitted** at the time of writing. The workspace
compiles and its tests pass with the delta applied, so the tree is self-consistent at either revision.

---

## 14. Where Z3 leaves the track

Z0, Z1, Z2 and Z3 items 1–5 are done, and the live path is no longer missing anything except a runner.
The immediate consequences for Z4:

- The **macOS** engine (`zapretd`) still has no supervisor: `HostEngine` is an uninhabited, refusing type there,
  so `ZapretApply` on macOS returns `ZapretEngineUnavailable` naming Z4. That is the correct behaviour for a
  build whose backend is a later step, and it is tested.
- `CaptureRule::install` refuses on macOS with the same code and names Z4 (§15.3), so a macOS Z4 slice inherits
  a *typed* refusal rather than a silent no-op.
- **`WindowSpec` has no direction field** (§15.5). A strategy that needs inbound desync is not merely
  unimplemented — it is unrepresentable in the IR. Z4's `pf` anchor and Z5's WinDivert window both have a
  direction, so this is the first IR gap the next slice will hit.
- `zapret-golden-refresh` (§10.4) was deferred out of Z3 into Z4's ledger.
- The §19 flag-gated integration test (§10.3) is still the only way to demonstrate §1, and still needs a
  `CAP_NET_ADMIN` runner.

---

## 15. Completion slice — the live path

Written 2026-09-26, after §1–§14. This slice closed the two items §10 named as prerequisites for any live
engine. It added no new engine and no new platform: it made the existing one able to do what its own
documentation already claimed.

### 15.1 The capture rule (`zapret/capture.rs`, new)

A new module owns the rule that feeds the queue `nfqws` binds. Its shape is taken from zapret's own Linux
implementation (`common/nft.sh`), not invented:

- **Table.** `inet nekotui-zapret`, created and destroyed as a unit. Deliberately *not* named `zapret`:
  zapret's installer owns that name, and an activation beginning with `delete table inet zapret` would
  silently dismantle a working zapret installation on the same host. Removal is `delete table`, not a replay
  of the creation script in reverse — §12.2 records that MVP keeps no per-rule nft manifest and relies on
  removing what it owns wholesale, and a table is the only granularity at which that is provably complete,
  because a rule shape added in a later version cannot be left behind by a teardown that never names rules.
- **Hook.** `type filter hook postrouting priority 99`, matching zapret's `postrouting_hook` priority, so a
  host that also runs zapret's scripts steers the same packets in the same order.
- **Match.** One rule per transport: `tcp dport { … } queue num N bypass` and `udp dport { … } queue num N
  bypass`. The port set is the `WindowSpec` the compiler handed over, rendered as an nft anonymous set, so the
  two spellings `PortSpec` accepts (`443`, `50000-50100`) need no translation.
- **`bypass` is load-bearing**, and `every_rule_bypasses_the_queue` asserts it word by word. Without it, a
  packet arriving while no process holds the queue is **dropped by the kernel** — and the queue is held by a
  child this crate starts, restarts and kills, so that window is every activation and every stop. With
  `bypass` it is "the strategy is not filtering yet"; without it, it is "the network is down".
- **Privileges.** `nft` is run through a third `CapabilityRole`, `.zapret-capture-capability/nft`, granted
  `cap_net_admin=ep` **only** — the rule is written over `NETLINK_NETFILTER`, which is checked against
  `CAP_NET_ADMIN`, and nothing here sends or rewrites a packet, so `cap_net_raw` would be authority the role
  has no use for. This is the ADR-0014 mechanism reused rather than a second privilege story: authorization is
  requested once per `nft` source change, not once per activation. `pkexec`/`sudo` remain the fallback, exactly
  as for the other two roles. The batch travels over stdin (`nft -f -`), so no user-controlled text is ever a
  file name and no temporary ruleset file exists.
- **Removal on every stop.** `NfqwsEngine::stop` drops the rule *whether or not* a process was running,
  because `health` can reap a dead child without going through `stop` at all. A rule surviving a crash is
  cleaned by the next `install`, whose first batch is a best-effort teardown.

The applier shells out; the *renderer* is pure and is where the tests live. `ruleset(queue, window) ->
Option<String>` returns `None` for an empty window rather than an empty table, so a caller cannot install a
configuration that looks configured and steers nothing.

### 15.2 Asset staging (`zapret/assets.rs`, new) and the `assets` handover

`materialise(assets, assets_dir, run_dir)` copies each referenced asset from the content-addressed store
(`<catalog>/assets/<hex(sha256)>`) into the run directory **under the name the configuration refers to**,
verifying the digest on the way. It also creates the run directory, which is what the engine's working
directory now is.

The list it is given comes from a new `CompiledArgv::assets` field rather than from the spec, for a reason that
matters to the rollback path: `ZapretEngineSlot::restore` re-starts the **previous** configuration without
consulting the caller, so staging has to be a function of *the configuration being launched*, not of the
strategy the user just chose. Both staging and steering therefore live inside `NfqwsEngine::start`, in the
order stage → steer → spawn, and every failure path after the rule is installed removes it again.

`referenced_assets(spec)` is one function rather than a scan per call site because an `AssetRef` can hide in
four filter fields, seven fake-payload lists, and behind `seqovl_pattern` on two techniques; missing one means
the engine starts and then fails to open a file, which only shows up on a live host. It is deliberately not
filtered by `CompiledArgv::dropped`; the trade-off is recorded in `CompiledZapretConfig::assets`'s own doc.

Two name-safety rules are enforced here rather than trusted: an unsafe name is `InvalidArgument` (handbook
§23), and two *different* digests claiming one name are refused, because the compiled configuration refers to
assets by name and both cannot be satisfied — the engine would open whichever was written last for both, which
is a strategy silently running something other than what it says.

### 15.3 `nfqws` is compiled everywhere, and refuses where it cannot run

`engines/mod.rs` no longer gates `nfqws` to `target_os = "linux"`, and `capture::CaptureRule` is declared on
every platform with a refusing `install` on the others. This is **not** a loosening of ADR-0027 decision 2: the
decision is that a build selects one engine *at compile time* and never chooses between engines at run time,
which stays true — nothing can reach `NfqwsEngine` on macOS, because the only production constructor,
`HostEngine::new`, refuses there, and `CaptureRule::install` refuses independently.

What it buys is the opposite of a loosening. `NfqwsEngine`'s start/stop state machine — stage, steer, spawn,
and undo in the right order on each of four failure paths — is the most intricate logic in the raw-tier track,
and gating the module made it uncompilable and therefore untestable on the host the developer is sitting at.
11 tests now run on macOS that previously did not run anywhere except Linux CI. The gate was also a lie about
where the platform difference lives: it lives in `CaptureRule::install` and in
`elevation::zapret_engine_run_command`, both of which already refuse. A third `#[cfg]` only hid the tests.

### 15.4 An empty window is `Degraded`, not an error

`WindowSpec` is empty when the strategy declares no `--wf-tcp`/`--wf-udp` window. All 22 pinned Flowseal
strategies declare both halves, so this is a degenerate case — but a real one, and it has two bad answers and
one good one. Refusing makes a strategy unrunnable for a reason the author may not consider fatal; installing
an empty table makes the engine look configured while nothing reaches it. The engine therefore **starts** and
reports `ZapretEngineHealth::Degraded { reason }`, which is the variant §11.4 reserved for exactly "alive and
not doing its job", and which `status_and_error` already projects onto `Running` **with** the reason in
`last_error`. `supervisor.rs`'s own test double already used the string "the capture rule is absent" as its
example reason, so the shape was anticipated; this slice gave it a real producer.

`health_inner` prefers the recorded degradation while the child is alive, and clears it when the child dies, so
a crashed engine reports `Failed` rather than a stale `Degraded`.

### 15.5 Outbound only, and why that is a limitation rather than a choice

The rule hooks `postrouting` and matches `dport`: it steers the packets *this host sends*. zapret's own Linux
scripts do the same by default (`NFQWS_TCP_PKT_IN`/`NFQWS_UDP_PKT_IN` default to `0` in `config.default`),
because the desync techniques act on the client's handshake and steering inbound traffic would push every
server→client packet through a userspace process for no benefit.

This is nevertheless recorded as a **limitation**, not as parity, because `WindowSpec` has no direction field —
the Windows flags it mirrors do not distinguish one either. A strategy that needs inbound desync is not merely
unimplemented; it is unrepresentable in the IR. Z4's `pf` anchor and Z5's WinDivert window both have a
direction, so this is the first IR gap the next slice will hit, and it is cheaper to extend the IR than to
grow the capture module a second, unauthorable window.

### 15.6 `nft` is required

A host without `nft` gets `ErrorCode::NotFound` naming the tool, and the activation fails. There is no
`iptables` fallback: the capture mechanism *is* the firewall rule, so an engine started without one binds a
queue nothing feeds — the degraded case §15.4 handles, but without even a declared window to blame. zapret
itself supports both back ends; supporting the second is post-MVP work, and pretending a missing firewall tool
is a warning would be the silent degradation the handbook forbids in as many words.

### 15.7 The static verifier's role invariant was strengthened, not relaxed

`scripts/verify-static.py`'s "TUN paths are absolute and Linux authorization is isolated to private capability
copies" invariant pinned the two-role test name and the two private directories. Adding a third role therefore
broke it. It was updated to name all three roles, all three directories, all three binaries, the capture
role's narrower `cap_net_admin=ep` grant, and both new tests — a **stronger** check than before, since a
future widening of the capture role's capabilities now fails it.

### 15.8 What this slice did *not* do

- **No live execution.** §1 stands: nothing was run against a real `nfqws`, a real kernel or a real nftables.
  The §19 integration test (§10.3) remains the only way to demonstrate the exit criterion.
- **No inbound window** (§15.5), and therefore no `WindowSpec` change.
- **No `iptables` fallback** (§15.6).
- **No per-rule nft manifest**, per §12.2: removal is whole-table, and the next `install` cleans up after a
  crash.
- **No `ZapretApply` caller.** `neko-control` still does not call `RuntimeHandle::zapret_apply`; the §9.3
  step 7 database write and step 8 snapshot belong to Z5's vertical slice, and the only current callers are the
  coordinator's own tests.
