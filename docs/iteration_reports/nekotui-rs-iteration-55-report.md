# nekotui-rs — iteration 55 report (the carrier is a named context, and the product can start it)

**Status: COMPLETE for everything that can be done without a fresh stand.** The defect is fixed at its
cause — the product no longer resolves its container runtime through whatever the `docker` CLI's
active context happens to be, and it can now start an installed carrier itself — and the wake is
confined to the two paths the user drives, so no read can stall on a VM start. Every test in the
workspace passes (1501 / 0 / 6). The live machine's exact symptom was reproduced before the change and
its cause was read off the machine read-only.

**A second, more dangerous defect was found by verifying, and it is fixed too.** Making the product
correctly target Colima turned `layer_slice`'s fixture from harmless into destructive: the fixture
resolved its runtime from the ambient environment, so it drove the machine's **real** daemon, and its
restore tore down the exits it did not name — it deleted the user's running `nekotui-zapret-exit-2082`.
Both causes are fixed where they live (§1.4, §3.2): the runtime is now a **parameter** rather than an
environment read, and the fixture **reserves its own port block** instead of assuming `2080`. The exit
was rebuilt from its intact bundle with the fixed binary, and the suite was re-run with it up.

`fmt`, `check`, `test` and the static verifier are **green**. Clippy is **red at `HEAD`** for
pre-existing reasons, none in this iteration's lines; §4 reports it by attribution rather than by a
pass/fail that says nothing.

**Numbering.** The task was labelled **iteration 81** by the maintainer; the repository's own counter
ends at **54** (`project.json` is stale at 30, by precedent), so the artefacts use the repository's
next number, **55**. Nothing else depends on the label.

Base: `HEAD` = `d8128c3` (a clean tree, no commits).
Working doc: `docs/working/nekotui-rs-iteration-55-working.md` — the live evidence, the root cause, the
plan with done-criteria and state, the measured facts the plan rests on, the open items, and the log.
Decision: `ADR-0150`.
Environment: macOS arm64; `rust-toolchain.toml` pins **1.98.1** (what `cargo` resolves to through
`rustup`), and the shell's `export PATH="/opt/homebrew/bin:$PATH"` puts Homebrew's **1.99.0** ahead of
it. Both were used, and §4 says which check ran on which.

---

## 1. What was done

### 1.1 The defect, in the order the machine produces it

After OrbStack was installed (in "Linux mode") on this macOS machine:

1. `/usr/local/bin/docker` became a symlink into `/Applications/OrbStack.app/…/xbin/`, and installing
   a runtime **rewrites the CLI's active docker context** — here to `orbstack`.
2. The product built its carrier with `Carrier::detect`, which on macOS fell through to the `docker` on
   `PATH` by **name**. Every subcommand — `info`, `image inspect`, `ps -a --filter label=nekotui.zapret.exit=1`
   — therefore went to OrbStack's daemon.
3. The product's exits live on **Colima** (the carrier `zapret-container-carrier-verdict.md` §8 says is
   the macOS one). So the product reported `exits none` while `docker --context colima ps -a` showed
   `nekotui-zapret-exit-2082  Up 41 hours`, and `image … (not built)` while the image was present.
   **Wrong daemon, invisibly.**
4. When the ambient context answered *nothing* (OrbStack still booting; or pinned to the dead
   `desktop-linux` context), the refusal was `the docker daemon is not answering — start it, then
   \`just zapret-ctr-setup\``. There was **no path in the product** that could start the carrier,
   although `scripts/zapret-ctr.sh::ensure_daemon` has had one since a whole incident — and the
   printed advice could not fix the one case that motivated it (a Colima "corpse": Lima reports the
   instance `Running` while the guest answers nothing, so a plain `colima start` refuses).
5. Both subsystems that build a carrier this way are hit: the zapret exit **and** the DNS resolver
   (`nekotui-dns` is a container on the same carrier, through the same `Carrier::detect`).

### 1.2 The fix: a **named** carrier, and a bounded way to start it

**Part 1 — the carrier is a docker `--context`, not the CLI's ambient one.**

```rust
pub struct Carrier {
    cli: String,
    program: String,
    image: String,
    context: Option<String>,   // NEW
    wsl: Option<WslCarrier>,
}
```

`Carrier::invocation` writes `--context <name>` **before** the subcommand, beside where the WSL
transport writes `-H`:

```
docker --context colima ps -a
wsl -d Ubuntu -u root -- docker -H unix:///run/nekotui-docker/docker.sock ps   # unchanged
```

On macOS, `Carrier::detect` pins `colima` when Colima is **installed** (`colima_carrier`), unless
`NEKOTUI_CTR_RUNTIME` names another runtime — the escape hatch, unchanged. Installing Colima and
starting its VM are different questions: detection answers the first, `ensure_daemon` the second. So a
machine with Colima **stopped** still gets the Colima carrier (which the product can start), rather
than the answering-but-wrong ambient daemon.

`--context` is used and **never** `docker context use`: the latter rewrites the user's global
configuration, a side effect of asking a question. And `--context` is measured to win over a hostile
`DOCKER_HOST`, which a bare socket path would not — which is also why a context, not `colima status
--json`'s `docker_socket`, is what the pin names (no extra spawn at detection time).

**Part 2 — `Carrier::ensure_daemon`, the product-side twin of the script's recovery.**

```
daemon_answers()                       # one `docker info`; the ordinary case
  └─ macOS? colima & limactl installed? lima home present?
       ├─ limactl list  → first <name> <status>
       ├─ limactl shell <name> -- true          # does the guest answer at all?
       └─ recovery_plan(instance, status, guest_answers)
            Nothing  → leave the machine alone
            Start    → colima start
            Restart  → limactl stop -f <name>; colima start
       └─ daemon_answers()
```

Every step that can reach a dead guest is bounded (`CARRIER_STEP_TIMEOUT`, 10 s), because the measured
fault does **not** fail — it *waits* (over seven minutes, against a live forwarder with nothing behind
it). `colima start` is bounded at `CARRIER_START_TIMEOUT` (120 s). The plan is a pure function
(`recovery_plan`), so the corpse/stopped/answering/no-instance tree is asserted without a machine.

**Part 3 — recovery is only on the paths the user drives.**

| Path | Starts a VM? |
| --- | --- |
| `exit_up_with` (`+`, `exit up`, `exit_share`) | **yes** — `ensure_daemon` |
| `AppService::zapret_arm` (`z`, the interface's path) | **yes** — `ZapretService::ensure_carrier` |
| `exit_status` (CLI `exit status`, the TUI 5 s probe, `zapret_exits`) | no — `daemon_answers` |
| `exit_down`, `list`, `image_present`, the doctor | no |
| `ZapretService::arm` itself (the gate the restore calls) | no — it reads the status it is given |

The last row is why the wake is **not** inside `arm()`: `layer.rs`'s restore (`T10`) re-arms a saved
tier inside a transaction, and a `colima start` there would stall the transaction. The user's arm is a
different act, and its interface path (`AppService::zapret_arm`) calls `ensure_carrier` before the
gate — so a merely-stopped carrier is a state `z` **repairs** instead of refusing with advice the user
cannot run.

**Part 4 — the daemon advice names a fix the product's user can run.**

```
the {runtime} daemon is not answering — start it (macOS: `colima start`), retry
```

The concise parenthetical and the single `retry` clause are not a style choice: every arm of `advice`
has to fit the TUI footer's one clipped row, and `every_advice_line_fits_the_footer` asserts ≤80
characters. The spelled-out form (`(on macOS, …), then retry`) is 84 characters with the longest runtime
name this product prints, so it would be cut — and a footer that cuts the instruction is exactly the
failure this arm exists to fix. `ADR-0150` records the same trade.

The ecosystem's `just zapret-ctr-setup` needs a repository an installed product's user does not have;
`just zapret-ctr-doctor` is still the discovery command and is where the guidance block points when
there is no runtime at all. `ZapretExitStatus`'s wire shape is **unchanged** — the context is a
property of the carrier, not a field the interface reads, and a new serialized field would have to be
backward-compatible with every older daemon for no message a user sees.

### 1.3 What was deliberately not done

| Rejected | Reason |
| --- | --- |
| `docker context use colima` | rewrites the user's global config as a side effect of asking a question |
| Resolve Colima by socket path | `colima status --json` is the same endpoint, but costs a spawn at every detection and loses to a `DOCKER_HOST`; `--context` wins and costs nothing |
| Ask `daemon_answers` **before** preferring Colima | that is the old behaviour in disguise: with Colima stopped it would talk to the ambient daemon rather than name a carrier it can start |
| Wake from `exit_status` / the router probe | a read would become a possible 120 s wait, on the TUI's 5 s timer |
| Wake inside `ZapretService::arm` | `arm` is also the restore's `T10`; a VM start inside a layer transaction stalls it |
| Auto-install a runtime | handbook §2.4 defers it; starting an *already installed* carrier on a keystroke is a different act |
| Add `context` to `ZapretExitStatus` | changes the wire shape for a fact no surface needs to read |
| Put a wake in `dns.rs::runtime_ready` | it is shared with the read-only doctor; the pin fixes DNS **visibility** and the wake stays off the read path (named, not dropped) |

The static guard the plan listed (task 6) **was taken**, once the second defect below made the shape it
has to protect concrete. See §1.5.

### 1.4 The second defect: the fixture drove the developer's live daemon

Found while verifying Part 1, and it is the more dangerous of the two, because it **does** something.

`layer_slice`'s fixture builds a real `AppService` over a private application root — but a private root
is not a private *machine*. A restore tears down the exits it does not name (`exit_down` over the
`prev_exits` a capture read off `exit_status`), and the fixture resolved its carrier from the ambient
environment, exactly as the product used to. While the ambient context was an empty OrbStack that read
was harmless: there were no exits on it, so there were none to remove. The moment the product correctly
targeted Colima, the same run found `nekotui-zapret-exit-2082` **and deleted it**; `nekotui-dns`
survived only because a DNS container carries a different label.

A suite that can destroy the state the developer is using is not a suite; it is a hazard that happens to
be green. Two causes, both fixed at the cause:

1. **The runtime is a parameter, not the ambient environment.** `Carrier::detect_with` takes the runtime
   as an argument, and `neko_runtime::zapret::runtime_from_env` is the **one** reader of
   `NEKOTUI_CTR_RUNTIME`; the binaries resolve it once and carry it in
   `AppServiceConfig::zapret_runtime` through to `ZapretService::carrier_runtime`. The interface and the
   daemon are separate processes, and one variable read at two instants is how they would come to
   disagree about which daemon holds the exits. `NO_RUNTIME` (`nekotui-none`) is the name a fixture — and
   a user — sets to see the machine without a carrier, and all five fixtures pass it. This is the shape
   `neko_runtime::warp`'s `UsqueResolver::resolve_with_env` already uses, and it is the only shape
   available here: the workspace sets `unsafe_code = "forbid"`, so a test cannot `set_var`.
2. **The fixture reserves its own ports.** `TempRoot` asks for a base whose whole block
   `base..=base + AUX_SLOTS` is free and claims it in a process-local registry, with candidates one block
   apart so two tests in one binary cannot pin the same port. This machine legitimately holds `2082` —
   that is the port a running exit publishes (`ADR-0047`) — so the two tests that pin an AUX slot assert
   against a block they own instead of against the developer's machine. Nothing is bound: the product
   under test may legitimately want the Primary itself (an empty restore's apply binds it), so the claim
   is explicit and process-local, and only the kernel probe answers whether a *foreign* process is in
   the way.

The exit was then rebuilt from its intact bundle — `layer_slice` recorded `strategy "general ALT9
[flowseal]"`, `name_hint nekotui-zapret-exit-2082`, `slot 2`, `saved_base_port 2080` — with the fixed
binary: `./target/debug/nekotui zapret exit up "general ALT9 [flowseal]" --port 2082`. It is `Up`,
publishing `127.0.0.1:2082->1080/tcp`, and the **full suite was re-run with it up and left it up**. That
is the check that the fix is real rather than a test that happens to pass.

### 1.5 The guard

`check_carrier_invariants` in `scripts/verify-static.py`: six assertions, one per way the fix could be
quietly undone.

| Assertion | Why it is the one that matters |
| --- | --- |
| no `"context"` string literal under `crates/`/`bins/` | `context` as a *subcommand* is `docker context use`, which rewrites the user's global configuration |
| `"--context"` spelled in exactly one file | the pin is total only while every subcommand goes through `invocation` |
| `"NEKOTUI_CTR_RUNTIME"` read in exactly one file | one reader is what keeps two components from disagreeing about which daemon holds the exits |
| `ensure_daemon`/`ensure_carrier` named only in `carrier.rs`, `zapret.rs`, `app.rs` | a wake in `layer.rs` would stall a restore's transaction on a `colima start` |
| the `["start"]` argv and `CARRIER_START_TIMEOUT` on one line | the bound is what keeps a hung wake from becoming a keystroke-independent wait |
| every `AppServiceConfig` names `zapret_runtime` | the regression that deleted the user's container, as a structural rule |

---

## 2. The live evidence, read-only

Read off the machine before anything was changed; nothing was stopped, nothing was written.

| Fact | Command | Result |
| --- | --- | --- |
| what `docker` is | `ls -l /usr/local/bin/docker` | symlink → `/Applications/OrbStack.app/Contents/MacOS/xbin/` |
| the CLI's active context | `docker context ls` | `orbstack *` active; `colima`, `default`, `desktop-linux` (dead) |
| **the carrier that serves** | `docker --context colima info` | answers, `Ubuntu 24.04.4 LTS` |
| the real exits | `docker --context colima ps -a` | `nekotui-zapret-exit-2082  Up 41 hours`, `nekotui-dns  Up 10 days` |
| the real image | `docker --context colima image inspect …` | present |
| Colima itself | `colima status` | running (`vz`, aarch64) |
| **the product** | `nekotui zapret exit status` | `daemon answering · image … (not built)` / `exits none` |

And, against a context that answered nothing, the exact reported refusal:

```
$ DOCKER_CONTEXT=desktop-linux NEKOTUI_HOME=target/ctr-home ./target/release/nekotui zapret exit status
runtime  docker · daemon not answering · image nekotui-zapret-exit:latest (not built)
advice   the docker daemon is not answering — start it, then 'just zapret-ctr-setup'
```

**So: the store and the machine were consistent — the product was asking the wrong daemon.**
`docker --context bogus info` fails cleanly (`context "bogus": context not found`), so a missing or dead
context is a clean "daemon does not answer", which is exactly what recovery is for.

### 2.1 Facts the implementation rests on (measured)

- `docker --context colima info` answers **through the OrbStack shim** (`29.5.2 | Ubuntu 24.04.4 LTS`),
  and `--context` wins over a hostile `DOCKER_HOST` — so a pinned context needs no socket path.
- `colima status --json` reports `docker_socket: unix:///Users/user/.colima/default/docker.sock`, and
  `docker context inspect colima` names the same host — the context exists and names Colima.
- `colima` is `/opt/homebrew/bin/colima` (0.10.3); `limactl list --format '{{.Name}} {{.Status}}'`,
  `limactl shell <name> -- true`, `limactl stop -f <name>` with `LIMA_HOME=~/.colima/_lima` are what the
  script's `ensure_daemon` drives, and what `ensure_daemon` reproduces.

---

## 3. The tests

Four new unit tests, all runtime-free, plus one updated. There is also a class of change that adds no
attribute and matters more than any of them: what the fixtures are allowed to touch (§3.2).

| Test | What it holds |
| --- | --- |
| `carrier::tests::a_pinned_context_is_written_before_the_subcommand_and_an_unpinned_one_is_not` | the pinned argv is `docker --context colima ps -a` and `--context colima --version` (the subcommand detection runs); a `context: None` carrier's argv is unchanged |
| `carrier::tests::the_recovery_starts_a_stopped_vm_and_restarts_a_corpse_but_touches_nothing_else` | the `recovery_plan` truth table: `Running`+silent ⇒ `Restart`; `Stopped`+silent and unknown+silent ⇒ `Start`; answering guest ⇒ `Nothing`; no instance ⇒ `Nothing` |
| `carrier::tests::a_lima_instance_is_read_from_the_first_listed_line` | the first list line, split on the first space; empty/blank/name-only are `None`, not a half-answer |
| `carrier::runtime_resolution_tests::a_program_is_found_only_where_it_could_be_executed` | `find_in`: a non-executable file is not found; an executable in a later dir is; the first dir wins once both hold one |
| `zapret::tests::the_advice_names_the_state_the_machine_is_actually_in` (updated) | the stopped-daemon advice names `colima start` and contains no `just ` |

`#[test]` attributes against `git diff -U0`: **4 added, 0 removed** — the figure that cannot drift.

### 3.1 A flake the verification found, and fixed

The new `find_in` test reuses the module's existing `temp_dir()` helper, and under the full parallel
suite it failed once at `std::fs::write(…).expect("write")`. The cause is in the helper, not the test:
`temp_dir()` names its directory from the process id and `SystemTime::as_nanos()`, and on macOS that
clock has microsecond resolution — so two calls in the same microsecond (two tests in parallel, or
`first`/`second` inside one test) produce **the same path**, and one test's `remove_dir_all` then pulls
the directory out from under the other. A process-local `AtomicU64` counter makes the name unique by
construction; the four carrier tests were then run five times consecutively with no failure. The
existing `a_path_that_could_not_be_executed_is_not_a_candidate` test shares the helper and is fixed by
the same change.

### 3.2 The fixtures: what the suite is allowed to touch

The incident in §1.4 changed two things that no `#[test]` attribute records, so they are listed here.

**The runtime is passed, not read.** `AppServiceConfig::zapret_runtime` and
`ZapretService::carrier_runtime` carry the value `runtime_from_env()` resolved once at the binary's edge,
and every fixture that builds an `AppServiceConfig` now passes `NO_RUNTIME` (`nekotui-none`):
`chain_slice`, `layer_slice`, `lan_slice`, `zapret_slice` and `neko-tui`'s own unit fixture. The
production binaries pass `runtime_from_env()`, so production behaviour is unchanged — the fixture now
*states* the machine it is asserting about instead of inheriting the developer's. `check_carrier_invariants`
makes the rule structural: a new `AppServiceConfig` that forgets the field fails the static verifier.

**The layer fixture reserves a port block.** `TempRoot` gained `base`, filled by `reserve_block`:
the first base whose whole `base..=base + AUX_SLOTS` the kernel report is free and which this process has
not already claimed, with candidates one block apart. `base_config(base)` uses it, and the two
preview tests that pin an AUX slot (`preview_keeps_the_aux_and_the_chain_for_a_chain_layer`,
`preview_skips_a_member_whose_pinned_port_is_taken`) read their port from `root.base` — so both assert
against a block the fixture owns. On this machine the answer is not `2080`: the developer's own exit
holds `2082`, which is exactly why the old assumption failed the moment the product started telling the
truth about which daemon it talks to.

This is deliberately *not* done by binding the ports. A reservation that held a listener would make the
fixture fail the very code it exercises — `restore_of_an_empty_snapshot_reaches_a_terminal_state` applies
a plan whose Primary **is** `base`, and the apply binds it.

---

## 4. Checks

Run in the project's order, after the last edit.

| Check | Command | Result |
| --- | --- | --- |
| formatting | `cargo fmt --all -- --check` | **clean** |
| check, all features | `cargo check --workspace --all-targets --all-features --locked` | **clean** |
| tests | `cargo test --workspace --locked --no-fail-fast` | **1501 passed / 0 failed / 6 ignored** |
| clippy | `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings` | **red at `HEAD`** — attributed below, nothing on this iteration's lines |
| static verifier | `python3 scripts/verify-static.py` | **234 passed / 0 failed / 1 warned** |

**Which compiler, because there are two on this machine.** `rust-toolchain.toml` pins **1.98.1**, and
that is the toolchain the four green rows were run on, in one pass. The shell's
`export PATH="/opt/homebrew/bin:$PATH"` puts Homebrew's **1.99.0** ahead of rustup, so the intermediate
runs used that; it reports a *larger* clippy set than 1.98.1 does, so nothing below passes only because
of a lenient compiler. `rustup toolchain list` has 1.98.1 active.

**The clippy attribution, measured.** The tree is red at `HEAD` for findings this iteration did not
write, so a pass/fail says nothing and the figures are the report. On **1.98.1**,
`neko-domain` fails with 21 findings (`doc_markdown` on `WireGuard`/`IPv4`/`IPv6`, `match_same_arms`,
`manual_is_multiple_of`, `cast_possible_truncation`) and stops a `--workspace` run before the crates
above it are linted; `neko-runtime` alone reports 134 before it too, dominated by `doc_markdown` (56) and
`single_char_add_str` (23). **1.97.1 and 1.98.0 report the same `neko-domain` set**, so this is not a
patch-release drift. The pinned files were checked against `HEAD` directly: `server.rs`, `warp.rs` and
`warp_node.rs` are byte-identical to `HEAD` and the iteration's diff touches `crates/neko-domain/` not
at all. And the positive half, which is the one that matters: **every file this iteration changed reports
zero findings** — `cargo clippy -p neko-runtime -p neko-control -p neko-tui -p nekotui -p nekotuid
--all-targets --all-features --no-deps -- -D warnings` produces 136 findings and none of them point into
`carrier.rs`, `zapret.rs`, `app.rs`, the touched tests, or the binaries' constructors. The new
`invocation` branch *would* have added a `similar_names` finding (the `argv` local beside the `args`
parameter — the same warning the WSL branch beside it already carried), and `invocation`'s parameter was
renamed `subcommand`, which removes it for both branches and makes the name say what it is.

**The static verifier** reports **234 / 0 / 1** — 228 as at iteration 54 plus this iteration's six
`check_carrier_invariants` assertions. The one warning is the expected `dist`/`target`/`.git` hygiene
notice a working tree always trips.

**Baselines.** Iteration 54's final figures were 1491 / 6 / 6 (the 6 environmental `ps failed:
Operation not permitted` failures) and 228 / 0 / 1 for the static verifier. This run is 1501 / 0 / 6 —
the same 6 ignored (`chain_live` 4, `warp_live` 1, one more) and **no** failures this time, so the
environmental `ps` tests happened to be permitted on this run. The `#[test]` attribute count, not the
total, is the load-bearing figure: `git diff -U0` adds **4** and removes **0** — the four tests above.
The remaining +10 against iteration 54's total is the drift iteration 54's own §4 documents, and the
static verifier's +6 is this iteration's guard, exactly.

---

## 5. Exact commands to build, run and verify

```sh
# `rust-toolchain.toml` pins 1.98.1; use it explicitly, because this shell's PATH has Homebrew's
# cargo first (1.99.0) and that is a *different* clippy.
export PATH="$HOME/.rustup/toolchains/1.98.1-aarch64-apple-darwin/bin:$PATH"

cargo fmt --all -- --check
cargo check --workspace --all-targets --all-features --locked
cargo test --workspace --locked --no-fail-fast
python3 scripts/verify-static.py

# This iteration's own tests.
cargo test -p neko-runtime --locked zapret::carrier
cargo test -p neko-control --locked the_advice_names_the_state_the_machine_is_actually_in
cargo test -p neko-control --locked --test layer_slice

# What the product does on a machine whose ambient context belongs to another runtime.
# On the reported machine the ambient context was `orbstack *` (`docker context ls`). Do **not**
# reproduce that with `docker context use` — that rewrites the global configuration, which is exactly
# the side effect ADR-0150 forbids the product to have; the per-command override below is read-only.
# Before the fix: `daemon not answering` / `image … (not built)` / `exits none`.
# After the fix:  the Colima exits are listed, and `z`/`+` can start a stopped carrier.
DOCKER_CONTEXT=desktop-linux nekotui zapret exit status

# The suite must not touch a live daemon. With an exit up, this removes nothing:
docker --context colima ps --format '{{.Names}}'   # before and after `cargo test --workspace`
```

---

## 6. Known limitations

- **No fresh stand was run** for the recovery path: `ensure_daemon` is asserted by its pure
  `recovery_plan` tree and by `parse_lima_instance`, and its shape is the ecosystem script's
  (`scripts/test-colima-recovery.sh` already drives the script's own copy against fakes, and it was
  read line by line). The *recovery itself* — actually killing and restarting this machine's Colima
  corpse — was **not** performed: it would take the user's `nekotui-zapret-exit-2082` down, and the
  point of this iteration is that the product may start a carrier, not that this machine should be
  wrecked to prove it. The visibility half (the pin) **was** verified against the live machine, and the
  exit **was** rebuilt from its bundle after §1.4 and is `Up`.
- **The DNS resolver's recovery is not wired.** `dns.rs::runtime_ready` is shared with the read-only
  doctor, so the wake was kept off it; the pin fixes DNS visibility. Named in the working doc §7 and in
  `ADR-0150`'s consequences. This remains the largest deliberate gap.
- **A fixture can still damage the machine in ways neither fix covers.** The runtime is now a parameter
  and the layer fixture owns its port block, which closes the two holes that were actually present; but
  `zapret_slice` and the DNS tests still exercise code whose *output* names containers, and the guard
  protects only the `AppServiceConfig` shape. A future fixture that reaches the daemon some other way is
  again the developer's problem, and the rule to keep is the one §1.4 records: a fixture states the
  machine it asserts about.
- **`NEKOTUI_CTR_RUNTIME=docker` on a machine with Colima installed restores the old ambient-context
  behaviour.** Deliberate; documented as the escape hatch.
- **Clippy is red at `HEAD`.** Pre-existing, in files this iteration did not touch, and attributed in
  §4; the four other checks are green.

---

## 7. Overall readiness

### 7.1 By the items of this iteration

| # | Item | State |
| --- | --- | --- |
| 1 | make the product talk to the carrier that serves, whatever the ambient context | done — `Carrier.context`, `--context` in `invocation`, `colima_carrier` on macOS |
| 2 | bring an installed carrier up, including the Colima corpse | done — `ensure_daemon` + the pure `recovery_plan`, all steps bounded |
| 3 | never start a VM from a read | done — the wake is on `exit_up_with` and `AppService::zapret_arm` only; `arm`/`exit_status` do not |
| 4 | keep `NEKOTUI_CTR_RUNTIME` and Linux/Windows exactly as they were | done — the variable still wins; `ensure_daemon` returns at the daemon probe off macOS; the WSL spelling is untouched |
| 5 | the refusal names a fix the product's user can run | done — the advice arm, with its test updated (short form, forced by the footer bound) |
| 6 | a static guard so the rule cannot be forgotten | done — `check_carrier_invariants`, six assertions (§1.5) |
| 7 | ADR, CHANGELOG, report, working doc | done — `ADR-0150`, an `Unreleased — iteration 55` block, this file, `docs/working/nekotui-rs-iteration-55-working.md` |
| 8 | **the defect verification found** (§1.4): the suite must not drive a live daemon, and the layer fixture must not assume the machine's ports | done — the runtime is a parameter (`NO_RUNTIME`), `TempRoot` reserves a block, and the guard makes the shape structural; the destroyed exit was rebuilt and the suite re-run with it up |

### 7.2 What the next iteration should take, in the order it should be taken

1. **The `exit_down` gap** (iteration 54's §7.2). The store row and the machine can disagree in both
   directions; the interface now sees the carrier more reliably, which makes the remaining direction
   ("says on over an exit that is not there") more visible, not less.
2. **The container placement reporting itself** (iteration 54's §8.2). Unchanged by this iteration, but
   it is the same gap this defect lives in the neighbourhood of: every client is only as fresh as its
   last read.
3. **DNS recovery**, if a path that is *not* the read-only doctor can be found for it; this is the
   largest deliberate gap left by this iteration.
4. **Clippy's pre-existing set**, as its own change with its own report. It is not iteration 55's, it is
   not one commit's worth of review, and it should be measured rather than swept up.
5. **`layer_slice`'s hermeticity** (iteration 54's §7.1) is **closed by this iteration** — the fixture
   pins its runtime and owns its port block, and the static verifier keeps an `AppServiceConfig` from
   being added without one.
