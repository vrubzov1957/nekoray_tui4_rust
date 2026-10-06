# nekotui-rs — iteration 28 report (the pack pipeline ships both engines; WARP goes behind a flag)

**Status: COMPLETE for both halves of the request.** `just zapret-ctr-setup` now installs the 22-strategy
Flowseal-1 corpus **and** the 19-strategy zapret2 pack, so one command leaves 41 strategies across both
engine families in one virtual group — the maintainer's gap, closed and measured. The WARP subsystem is
finished and hidden behind a default-off `warp` Cargo feature (`ADR-0084`), because W-0's live measurement
says the tunnel cannot help on this network. **Every Docker path is `not-run`** (Docker is absent and colima
is down), **W-5 is `not-run`** and now moot, **`shellcheck` is not installed**, and **6 tests fail in this
environment** — characterised in §6 rather than omitted.

**Base:** `eb8109c` (iteration 27). **New ADR:** `ADR-0084` (Accepted). **Schema version:** `12`, unchanged
— this iteration writes no migration. **New dependencies:** none (`p256` was already present; it is now
*optional*, and `dep:p256` keeps it out of the default graph).

**What this iteration is actually about.** Both halves of the request turned out to be about
**composition**, not capability.

* The pack pipeline could already install both engines — `zapret pack install` worked, was idempotent, and
  shipped 19 strategies. **No recipe called it.** The virtual group showed only Flowseal 1 because
  `zapret-ctr-setup` ran `ctr import` and stopped there.
* WARP was already complete — W-1…W-4 closed it, and the W-0 measurement is what it is. What it lacked was
  an honest place in the product. A feature flag is not a hiding place for unfinished work here; it is the
  only shape that lets a **measured-negative** feature stay in the tree without being reachable, and
  `ADR-0084` says so with removal criteria rather than a date.

Neither half needed a new subsystem. The first needed one script step in the right order; the second needed
37 files to agree on where a boundary is.

---

## 1. Why this slice

Iterations 21–27 closed Z2-0…Z2-3, part of Z2-4/Z2-5, and W-0…W-4. Two things were left that the maintainer
named directly:

1. **The pack pipeline.** «*пайпалйн-рецепт получения zapret-стратегий - (zapret-ctr-рецепты) упаковывает
   пока только старые (flowseal 1) стартегии, в бд в виртуальной группе видим только их, не видим
   стратегии 2*» — and the requirement that z2 strategies must also work with the strategy tester, the AUX
   keys, and everything else.
2. **WARP.** «*warp подсистему доделать можно, проверь что в целом все готово но всю прячем за
   фича-флагом*» — finish and verify the subsystem, then hide it behind a flag.

The order matters: the pipeline was the substantive task, and the flag was the thing that had to be done
without disturbing it.

## 2. What was done

### 2.1 The pipeline gap was composition, not data

Read first, and this is the whole finding: **a zapret2 strategy is an ordinary row in the `zapret` group
with `engine_family = 'nfqws2'`.** The strategy tester, the AUX pool (`+` / `Shift+N`), Primary and
`export` all choose their target from `spec.engine` — one code path, not two (handbook §7.1; confirmed
again in iteration 27). Nothing about z2 needed to be taught to anything.

What was actually wrong was the recipe:

```
just zapret-ctr-setup = carrier + doctor + ctr build + ctr import + ctr status
```

`ctr import` runs `nekotui zapret import fixtures/zapret/bat --assets … --tag …` — **the `.bat` corpus
only**. The z2 pack is installed by a *different* command, `nekotui zapret pack install`, and no recipe
called it. `packaging/zapret-pack/README.md` said so in writing — «`zapret-ctr-setup` **does not** install
the pack» — which is how the sentence was found.

### 2.2 `pack-install` — a new script step, not a new code path

* `scripts/zapret-ctr.sh`: new `cmd_pack_install` running `in_home zapret pack install`. It installs the
  **embedded** pack, so no network and no `--file`. Wired into the dispatcher and the help text.
* `scripts/zapret-ctr.ps1`: the mirror, `Invoke-PackInstall`, same dispatcher and help shape, so the
  Windows path gets the same one-command setup.
* `justfile`: `zapret-ctr-setup` now runs `import` and then `pack-install`; new
  `zapret-ctr-pack-install home="package"` for a manual or repeat install.
* `packaging/zapret-pack/README.md`: the false sentence removed rather than left to rot.

### 2.3 Measured end to end, on a clean home

`NEKOTUI_HOME=/tmp/neko-i28`:

| Step | Result |
|---|---|
| `zapret import fixtures/zapret/bat --assets fixtures/zapret/assets --tag 1.10.3` | 22 strategies |
| `zapret pack install` (first run) | `добавлено 19, заменено 0, без изменений 0` (49 assets) |
| `zapret pack install` (second run) | nothing added, nothing replaced, 19 unchanged |
| `zapret list` | `catalog 41 strategies in 1 group`; `engines 22 nfqws (zapret 1) + 19 nfqws2 (zapret2)` |
| SQLite, by family | `nfqws1\|22`, `nfqws2\|19` |

41 = 22 + 19, and both families now sit in the same virtual group. The maintainer's report — «*в бд в
виртуальной группе видим только их, не видим стратегии 2*» — is answered by the `engines` line itself.

### 2.4 The flag: what it gates, and what it deliberately does not

The rule this iteration settled on, and the reason it is a rule rather than a list: **the flag gates the
subsystem; it does not gate the inert plumbing that unconditional code depends on.**

Gated (per crate):

| Crate | What the `warp` feature removes |
|---|---|
| `neko-domain` | `pub mod warp`; `Event::WarpStateChanged`; 4 WARP `ErrorCode`s; 3 WARP `OperationKind`s |
| `neko-store` | `mod warp` and its re-export; 5 `DbMsg` variants, 5 `DbHandle` methods, 5 apply/dispatch arms |
| `neko-runtime` | `pub mod warp`; the one §22.15 line in `coordinator.rs`; `tests/warp_live.rs` |
| `neko-control` | `pub mod warp` and its re-exports; `warp_resolver` on the config; the `warp` field on `Inner`; the actor spawn and its event bridge; the eight-method `impl AppService` block; `impl PrimarySwitch for AppService` |
| `neko-api` | the eight `WARP_*_PATH` consts, `WarpSetupRequest`, `WarpUpRequest`, the eight routes and the eight handlers, the eight client methods |
| `neko-tui` | `Action::WarpToggle`/`WarpWindow`; the two key rows; `ModalState::Warp`; the `warp` snapshot field and its three accessors; the header indicator; `warp_notice`/`warp_window_body`; the `Event::WarpStateChanged` arm |
| `nekotui` | the `Warp` clap variant, `mod warp`, the doctor line's WARP half, the resolver |
| `nekotuid` | the resolver |

**Not gated, on purpose:**

* `neko_platform::paths`' warp paths — inert strings.
* `ports::warp_port(base)` and `MAX_BASE_PORT` — gating the port would make the **size of the AUX port
  block depend on a build feature**, which is a worse property than carrying an unused constant. The
  verifier asserts `ports.rs` contains no `#[cfg(feature = "warp")]` while still having `warp_port`.
* Migration `0012` — gating it would **fork the schema across three binaries that share one database**.

### 2.5 `dep:p256`, and the 16 crates it buys

`crates/neko-runtime/Cargo.toml` declares:

```toml
[features]
default = []
warp = ["neko-domain/warp", "dep:p256"]
```

with `p256 = { workspace = true, optional = true }`. The `dep:` form is load-bearing twice: it keeps `p256`
out of the default graph, **and** it stops cargo from inventing an implicit `p256` feature that a caller
could enable on its own. Measured with `cargo metadata`: `neko-runtime` declares exactly `default` and
`warp`, and its unique-crate count is **156 default against 172 with `--features warp`** — 16 crates.

### 2.6 The one join point that needed real care

`neko-tui`'s help overlay, input registry and header all iterate the key table. An attribute on an
array-literal element is **not accepted** by rustc, so the two WARP rows could not simply be `cfg`'d in
place. They moved into their own constant:

```rust
#[cfg(feature = "warp")]
const WARP_BINDINGS: &[Binding] = &[ /* w, W */ ];
#[cfg(not(feature = "warp"))]
const WARP_BINDINGS: &[Binding] = &[];

pub fn bindings() -> impl Iterator<Item = &'static Binding> {
    BINDINGS.iter().chain(WARP_BINDINGS.iter())
}
```

`bindings()` became the single join point, and the three registry reads were switched to it. Leaving the
rows in place would have advertised two keys a default build cannot dispatch — a help screen that lies.

### 2.7 Four rustc facts this iteration verified by hitting them

Not assumptions; each one shaped the code above.

| Construct | `#[cfg]` accepted? | What was done instead |
|---|---|---|
| A nested `use`-tree item | **no** (`expected identifier, found '#'`) | hoisted the gated `use` into its own statement (8 sites) |
| A method-call chain link | **no** | the eight `.route(…)` links came out of the chain into one appended gated statement |
| One alternative of an or-pattern | **no** | the two WARP `is_backend_action` alternatives became a gated early `return true` |
| An array-literal element | **no** | `WARP_BINDINGS` (§2.6) |
| A function-call argument | **yes** | used for the gated `warp.as_ref()` / `usque` spawn arguments |

## 3. Measured, not assumed

### 3.1 The flag is behaviour-preserving, not merely compiling

This is the check that matters most in this iteration, because "it compiles both ways" is a much weaker
claim than "it behaves the same both ways".

| Run | passed | failed | ignored |
|---|---|---|---|
| HEAD `eb8109c`, default | 987 | 6 | 2 |
| **iteration 28, default** (warp off) | **884** | **2** | **1** |
| **iteration 28, `--features warp`** | **987** | **6** | **2** |

`--features warp` reproduces HEAD's default test surface **test for test and count for count**. The default
build loses exactly the 103 passing, 4 failing and 1 ignored WARP tests — which is precisely what the flag
is for. No test changed behaviour; some tests stopped existing, by construction.

### 3.2 The 6 failures are environmental — and this was proved, not asserted

All 6 trace to one cause: **the sandbox refuses `/bin/ps`**, and `neko_platform::ProcessIdentity` answers
through `ps` on macOS.

```
$ ps -p $$            → (eval):1: operation not permitted: ps
$ /bin/ps -p 1 …      → (eval):1: operation not permitted: /bin/ps
```

* 2 in `neko-platform::identity` — the pre-existing baseline (`a_pid_no_process_can_hold_is_gone`,
  `the_running_process_has_a_creation_time_identity`), panicking on `ps failed`.
* 4 in `warp::engine` — three panic on `ps failed`; the fourth,
  `a_fake_engine_that_binds_the_port_reaches_ready`, panics on `assert!(run_pid.is_file())`. That one is
  worth stating precisely, because it looks like a startup failure and is not: `engine.rs:207` writes the
  pid file **only** when `ProcessIdentity::current()` succeeds (`if let Some(identity) = … .ok()`), so with
  `ps` denied the engine starts correctly and only its pid *record* is absent.

**Confirmed pre-existing.** `git stash push` over the 37 modified files, then:

```
$ cargo test -p neko-runtime --lib --locked warp::engine::tests
test result: FAILED. 6 passed; 4 failed; … 
$ cargo test --workspace --locked --no-fail-fast      # at eb8109c
HEAD default: passed=987 failed=6 ignored=2
```

The same 4 tests fail with the same messages at the base commit, and the workspace totals at `eb8109c` are
987/6/2 — identical to iteration 28 with `--features warp`. So the flag introduces **zero** new failures,
and the environmental ones are not this iteration's.

Note the consequence for reading the numbers: **the default failure count went down from 6 to 2, and that
is not a fix.** It means four tests no longer run.

### 3.3 Clippy — the honest gate

The workspace-wide clippy gate is **already red at the base commit**: 193 findings at `eb8109c`. It is not
made green here. The gate actually used is «no new finding on a line this diff touches», measured with an
added-lines intersector: take each span from `--message-format=json` and test it against the `+` hunks of
`git diff -U0`.

```
1 finding: clippy::double_must_use at crates/neko-tui/src/action.rs:477
           (`#[must_use]` on `pub fn bindings() -> impl Iterator<…>` — `Iterator` already carries it)
→ removed, replaced with a comment saying why
0 findings after the fix
```

An aggregate `cargo clippy … | grep -c "^warning: "` is **not** a comparison: the second run reuses a warm
cache and reports fewer warnings for no reason. That mistake was made once this iteration and discarded.

## 4. Files changed

**39 modified, 2 new** — 842 insertions, 158 deletions (`git diff --numstat`).

| Group | Files |
|---|---|
| Pipeline (new step) | `scripts/zapret-ctr.sh`, `scripts/zapret-ctr.ps1`, `justfile`, `packaging/zapret-pack/README.md` |
| `neko-domain` | `Cargo.toml`, `src/{lib,event,error,operation}.rs` |
| `neko-store` | `Cargo.toml`, `src/{lib,actor}.rs` (migration `0012` deliberately untouched) |
| `neko-runtime` | `Cargo.toml` (`dep:p256`), `src/{lib,coordinator}.rs`, `tests/warp_live.rs` |
| `neko-control` | `Cargo.toml`, `src/{lib,app}.rs`, `tests/warp_slice.rs` |
| `neko-api` | `Cargo.toml`, `src/{wire,server,client}.rs` |
| `neko-tui` | `Cargo.toml`, `src/{action,input,state,app,render,modal/mod}.rs` |
| Bins | `bins/nekotui/{Cargo.toml,src/main.rs,src/zapret.rs}`, `bins/nekotuid/{Cargo.toml,src/main.rs}` |
| Verification | `scripts/verify-static.py` (+2 assertions), `justfile` (`verify-fast`, `warp-check`, `warp-live`) |
| Records | `project.json`, `CHANGELOG.md`, **new** `docs/adr/ADR-0084-….md`, **new** `docs/working/nekotui-rs-iteration-28-working.md`, this report |

## 5. Architectural decisions

**`ADR-0084` — the WARP subsystem is behind a default-off `warp` feature.** The decision is the boundary,
not the flag: gate the subsystem, never the inert plumbing (§2.4). The ADR carries what the feature gates
and does not gate, per crate; the `dep:p256` reasoning and the measured 16-crate win; five alternatives
with why not (delete it; ship it enabled; a runtime toggle; a separate binary; `cfg` on the port); and the
removal criteria — **a measured passing network, or deletion**. W-5 remains unrun, and the ADR says so
rather than implying the flag closes it.

**The pack pipeline change needs no ADR, and that is a deliberate call.** It adds a step to a recipe in an
order that was already implied — `import` then `pack install`, both idempotent, both already documented.
What it *does* need is a check, and it got one: `scripts/verify-static.py` now asserts both halves are
present in both scripts, that `zapret-ctr-pack-install` exists, that `import` is ordered before
`pack-install`, and that the false README sentence is gone. A composition defect that no test could see is
exactly what a static assertion is for.

**`bindings()` is the key table's join point** (§2.6). Chosen over three alternatives — gating the whole
`BINDINGS` constant (loses the entire key table), a runtime `if` on a `const` (impossible), or leaving the
rows in and letting the dispatcher refuse them (a help screen that advertises two dead keys).

**§20.3 was not implemented, on purpose.** Handbook §20.3 wants the pack installed automatically once on
the first run of a new version. The marker is known and needs **no** migration («a row whose
`provenance.pack_id` is `EMBEDDED_PACK.id`»), so this was not a cost decision — it is that the write would
happen during startup and its failure would have **no surface to report to**. A silent partial success is
worse than an absent feature, so it is recorded as a known limitation instead. `zapret-ctr-setup` and
`zapret-ctr-pack-install` are the two supported ways in.

No new crates. `p256` became optional; nothing else changed in the dependency graph.

## 6. Checks

| Gate | Result |
|---|---|
| `cargo fmt --all -- --check` | **clean** (rc=0), re-run after the last edit |
| `cargo check --workspace --all-targets --locked` | **Finished**, warning-free |
| `cargo check --workspace --all-targets --locked --features warp` | **Finished**, warning-free |
| per-crate `cargo check --all-targets` ±`--features warp`, 6 crates in the chain | all **Finished** |
| `cargo test --workspace --locked --no-fail-fast` | **884 passed, 2 failed, 1 ignored.** Both failures are the pre-existing environmental `neko-platform::identity` ones (§3.2) |
| `cargo test --workspace --locked --features warp --no-fail-fast` | **987 passed, 6 failed, 2 ignored** — identical to HEAD's default surface; the 4 extra failures are `warp::engine`'s, same `ps` cause, reproduced at `eb8109c` |
| clippy, added lines only | **0 findings** (1 found, `double_must_use`, fixed). Workspace-wide is red at base (193) and is not made green here |
| `python3 scripts/verify-static.py` | **172 passed, 1 failed** — the single failure is the known environmental `repository has no generated build caches`, which walks the working tree and flags `dist/`, `target/` and `.git`. All WARP assertions still pass **with the subsystem compiled out**, which is the point of the flag assertion |
| `sh -n scripts/zapret-ctr.sh` | **ok** — substituted for `shellcheck`, which is not installed |
| pipeline, clean home | **22 + 19 = 41 strategies**, one virtual group, idempotent on re-run (§2.3) |
| `cargo metadata` | `neko-runtime` declares exactly `default` and `warp` — no implicit `p256` feature; 156 vs 172 unique crates |
| `just zapret-ctr-setup` / `zapret-ctr-build` / `zapret2-lint` | **not-run** — Docker is not available and colima is down |
| `just warp-live` (live, opt-in) | **not-run** — needs the network W-0 measured as blocked |
| W-5 acceptance (§20.6) | **not-run** — and by §11 of `warp-w0-findings.md` it is not runnable here at all |

## 7. Exact commands

```
export PATH="/opt/homebrew/bin:$PATH"

# gates, both feature configurations
cargo fmt --all -- --check
cargo check --workspace --all-targets --locked
cargo check --workspace --all-targets --locked --features warp
cargo test  --workspace --locked --no-fail-fast
cargo test  --workspace --locked --features warp --no-fail-fast
python3 scripts/verify-static.py
sh -n scripts/zapret-ctr.sh

# the pipeline, end to end, with no Docker at all
export NEKOTUI_HOME=/tmp/neko-i28
cargo run -p nekotui --locked -- zapret import fixtures/zapret/bat \
    --assets fixtures/zapret/assets --tag 1.10.3
cargo run -p nekotui --locked -- zapret pack install
cargo run -p nekotui --locked -- zapret pack install      # idempotence
cargo run -p nekotui --locked -- zapret list

# the graph claim behind dep:p256
cargo metadata --format-version 1 --no-deps | python3 -c \
  'import json,sys; [print(p["name"], p["features"]) for p in json.load(sys.stdin)["packages"] if p["name"]=="neko-runtime"]'

# characterising the 6 environmental failures (this is what proved they are not ours)
git stash push -- $(git status --porcelain | awk '$1=="M" {print $2}')
cargo test -p neko-runtime --lib --locked warp::engine::tests
cargo test --workspace --locked --no-fail-fast
git stash pop

# the containers (NOT RUN HERE — Docker absent, colima down)
just zapret-ctr-setup
just zapret2-lint
```

## 8. Known limitations

1. **Every Docker path is unverified here.** `just zapret-ctr-setup`, `zapret-ctr-build` and
   `zapret2-lint` are `not-run`. `zapret2-lint` is the only check that actually **starts** the engine, and
   its not having run is why iteration 27's asset defect survived a full iteration. The pipeline change in
   this iteration was verified without Docker — but only its database half; the container half is untested
   here.
2. **W-5 is still not run**, and by `warp-w0-findings.md` §11 it is not runnable on this network at all.
   With the subsystem now behind a default-off flag this is no longer a debt against the default product;
   the flag's removal criteria are a measured passing network and deletion.
3. **§20.3's automatic first-run `pack install` is not implemented** (see §5 for why it is a decision
   rather than an omission).
4. **6 tests fail in this environment, in both configurations and at the base commit** (§3.2). They are
   reported with the measurement that establishes their cause. Note the reading trap: the default build now
   shows **2** failures instead of 6 because the 4 `warp::engine` ones are behind the feature — fewer
   failures means fewer tests ran.
5. **The default build no longer runs the WARP tests.** A regression in that subsystem is invisible to a
   bare `cargo test --workspace` and only `--features warp` (or CI's `--all-features`) sees it.
   `just verify-fast` now runs both, but anyone typing the bare cargo command gets the narrower signal.
6. **The release archive still carries `bin/usque` regardless of the Rust feature.** A build without
   `--features warp` ships an engine nothing in that binary can start. Recorded in `ADR-0084`'s
   consequences and tied to its removal criteria rather than patched here, because the archive layout
   belongs to `xtask` and changing it touches the packaging smoke tests.
7. **The workspace-wide clippy gate remains red** (193 findings at base) and is not made green. Worth
   stating plainly, because it is easy to misread as this iteration's doing: `.github/workflows/ci.yml:64`
   runs `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`, and at 193
   pre-existing findings that step **cannot pass on any commit in this range** — including the base one.
   This iteration's contribution is that its own diff adds none.
8. **`shellcheck` is not installed**, so `scripts/zapret-ctr.sh` and `.ps1` were checked with `sh -n`
   only — which validates syntax and nothing else.
9. **Unchanged from iteration 27, and still open:** the `W` window's `s`/`t`/`u`/`d`/`x` actions and the
   five WARP phase snapshots (Z2-4); `doctor` not reporting `nfqws2`/`lua_compat` (Z2-4); the `engine:`
   search filter (no query tokenizer exists; §14.3 allows the badge alone); `zapret_assets` having no
   production caller; and the `free_port()` test flake.
10. **The pack-build completeness gate does not exist.** Iteration 27 fixed the one walk that was
    incomplete; nothing yet refuses at `pack build` a strategy whose argv names a file the pack does not
    ship. The class of defect is still discoverable only by reading.

## 9. What matters next

* **Put `zapret2-lint` in CI, and run it.** It is the only check that starts the engine, and it has never
  run. Until it does, every zapret2 claim in this repository rests on reading source rather than running
  it — and that gap has already cost one full iteration.
* **Add the completeness invariant as a build-time gate** in the pack builder, so a strategy whose argv
  names a file the pack does not ship is rejected at `pack build` rather than at container start.
* **Finish Z2-4/Z2-5 on top of a pipeline that now ships both engines.** The `engine:` filter is now worth
  more than it was: 41 strategies in one group is the *normal* state, not a mixed one, so the badge alone
  stops being enough — which is exactly what §14.3 said would happen.
* **Leave the WARP flag alone until a network is measured where the tunnel works.** That is a criterion,
  not a task; no work should be scheduled against it. If a passing network is never measured, the honest
  end state is deletion, which `ADR-0084` also names.
