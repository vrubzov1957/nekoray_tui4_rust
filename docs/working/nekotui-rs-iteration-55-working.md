# Iteration 55 — the carrier the product talks to is Colima, and it can be started

Living document for iteration 55. Started from `HEAD` `d8128c3` (clean tree), no commits.

> **Numbering.** The task was labelled **iteration 81** by the maintainer; the repository's own
> counter ends at **54** (`project.json` is stale at 30, by precedent), so every repo artefact —
> this doc, the report, the CHANGELOG block and `ADR-0150` — uses the repository's next number,
> **55**. Nothing else in the work depends on the label.

## 1. The problem, in the user's words

After OrbStack ("orb") was installed in Linux mode on this macOS machine, the zapret group / the
container exit "became unavailable and cannot be enabled":

> «внешний процесс (orb) погасил видимо colima а наша программа не может поднять его»
> «на macos у нас используется colima если что — так как обычный доккер дестоп не работает с сетью
> как надо»

The refusal the program printed:

```
the docker daemon is not answering — start it, then `just zapret-ctr-setup`
```

and

```
the container-router subsystem is the raw tier's main path, so arming it is what this needs;
`nekotui zapret exit status` reports the same facts, and the deprecated per-platform engine is
reached by choosing a strategy, not by arming
```

## 2. The live machine, read-only (this is the defect reproduced)

| fact | command | result |
|---|---|---|
| `docker` on `PATH` | `ls -l /usr/local/bin/docker` | symlink → `/Applications/OrbStack.app/Contents/MacOS/xbin/docker-tools` (created today 18:45) |
| the CLI's active context | `docker info` | `.../\.orbstack/run/docker.sock` — OrbStack |
| the real exits | `DOCKER_CONTEXT=colima docker ps -a` | **`nekotui-zapret-exit-2082 Up 41 hours`**, `nekotui-dns Up 10 days` |
| the real image | `DOCKER_CONTEXT=colima docker image inspect nekotui-zapret-exit:latest` | present (`560df3b2…`) |
| Colima itself | `colima status` | running, `Virtualization.Framework` |
| the product | `nekotui zapret exit status` | `runtime docker · daemon answering · image … (not built)` / `exits none` |

So the product:

* cannot see the exit that is running (it lists **none**),
* calls the exit image **not built** although it is there,
* and, while OrbStack was still booting, refused with *"the daemon is not answering"* even though
  Colima answered the whole time.

The one sentence that explains all of it: **the product resolves its runtime through whatever the
`docker` CLI's active context happens to be.** That context is not the product's to own.
`zapret-container-carrier-verdict.md` §8 already decided what the owner is:

> **Colima — не «ещё одна утилита» для разработчика, а форма зависимости Р5 на macOS.** … Продукт
> **может проверять носитель и запускать его сам** — это дешевле, чем объяснять пользователю метрики
> маршрутов.

and §8's carrier matrix: on macOS only Colima (with `--vm-type vz --network-address
--network-preferred-route`) forwards at L3; Docker Desktop and podman-machine do not. OrbStack is not
in the table at all — it is another userspace-forwarding VM, and it is not the carrier.

## 3. Root cause

`neko_runtime::zapret::Carrier::detect` (`crates/neko-runtime/src/zapret/carrier.rs`):

1. `NEKOTUI_CTR_RUNTIME` wins when set;
2. else, on Windows, a native WSL2 `dockerd`;
3. else `docker`, then `podman`, by **CLI name** on `PATH` (`runtime_candidates`).

Nothing in that chain models *which daemon* the CLI will talk to. The CLI's daemon is chosen by its
active **context** (`~/.docker/contexts`), and installing another runtime rewrites it. Consequences:

* **Wrong daemon, invisibly.** `docker ps` answers from OrbStack, so the product's exits — which live
  on Colima — do not exist as far as it can tell. `image inspect` follows.
* **Refusal instead of recovery.** When that foreign context answers nothing, `exit_up_with` /
  `arm` refuse; there is no path in the product that can start the carrier, although the ecosystem
  script (`scripts/zapret-ctr.sh::ensure_daemon`) has had one for a whole incident.

Two independent subsystems are hit: the zapret exit **and** the DNS resolver (`nekotui-dns` is a
container on the same carrier, `crates/neko-control/src/dns.rs`), because both build their runtime
through the same `Carrier::detect`.

## 4. What the fix must and must not be

Must:

* make the product talk to the carrier that can actually serve (Colima on macOS), regardless of the
  ambient docker context;
* be able to bring that carrier **up** when the machine can be made to serve — the product-side twin
  of the script's `ensure_daemon`, including the Colima "corpse" case (Lima reports `Running`, the
  guest answers nothing, `colima start` refuses until the instance is killed);
* never start a VM from a path that only reads (the TUI's 5s router probe, `exit status`, `doctor`);
* keep `NEKOTUI_CTR_RUNTIME` as the escape hatch and keep Linux/Windows exactly as they are.

Must not:

* run `docker context use …` (that rewrites the user's global config);
* stop processes that are not ours (the only stop is the corpse stop of Colima's *own* instance, and
  only when its guest answers nothing);
* change the wire shape of `ZapretExitStatus`.

## 5. Plan

| # | task | done ⇒ | state |
|---|---|---|---|
| 1 | `Carrier` carries an optional docker **context**; `invocation` pins every subcommand with `--context <name>` | a unit test asserts the argv carries the context and that a context-less carrier's argv does not | **done** — `a_pinned_context_is_written_before_the_subcommand_and_an_unpinned_one_is_not` |
| 2 | `Carrier::detect` prefers **Colima** on macOS when `NEKOTUI_CTR_RUNTIME` is unset | the rule is in the module, documented, and the escape hatch is named | **done** — `colima_carrier`, gated on Colima being *installed*; `NEKOTUI_CTR_RUNTIME` still wins |
| 3 | `Carrier::ensure_daemon` — bounded recovery mirroring the script | pure `recovery_plan` truth table + `parse_lima_instance` tests; every executed step bounded | **done** — `CarrierRecovery::{Nothing,Start,Restart}`, `find_program`/`lima_home_dir`/`run_program`, all bounded |
| 4 | recovery on the **start** paths only: `exit_up_with` and the user's `zapret_arm` | a read path (`exit_status`, `zapret_exits`, `doctor`) cannot start a VM | **done** — `exit_up_with` calls `ensure_daemon`; `AppService::zapret_arm` calls `ZapretService::ensure_carrier`; `arm`/`exit_status` do not |
| 5 | daemon advice names a fix the product's user can run | its test updated | **done** — `… start it (macOS: \`colima start\`), retry`; the test asserts `colima start` and no `just `. The short form is forced by the footer bound (`every_advice_line_fits_the_footer`, ≤80 chars): the spelled-out form is 84 with the longest runtime name and would be clipped |
| 6 | static guard: no `docker context use`, no unbounded carrier start | `scripts/verify-static.py` | **done** — `check_carrier_invariants`: no `docker context` subcommand, `--context` spelled once, `NEKOTUI_CTR_RUNTIME` read once, the wake named only in the two modules the user drives, `colima start` bounded by `CARRIER_START_TIMEOUT`, and every `AppServiceConfig` pinning its runtime |
| 7 | ADR-0150, CHANGELOG, report, this doc | the gate, run and recorded | **done** — `ADR-0150`, the iteration-55 CHANGELOG block, the report, this doc |
| 8 | **found while verifying (`§9`)**: the suite must not drive the developer's live daemon, and the layer fixture must not assume the machine's ports | the fixture pins its runtime and reserves its own block | **done** — `Carrier::detect_with` + `runtime_from_env` + `NO_RUNTIME`, `AppServiceConfig::zapret_runtime`, `ZapretService::carrier_runtime`, `TempRoot::reserve_block` |

**The wake rule, written down because it is the whole of task 4:** `ensure_daemon` starts a VM and is
called **only** from `exit_up_with` (the `+` gesture, `exit up`, `exit_share`) and
`AppService::zapret_arm` (the `z` gesture, through `ZapretService::ensure_carrier`). Every read —
`exit_status`, `AppService::zapret_exits`, the TUI's 5 s router probe, `exit_down`, `list`,
`image_present`, the doctor — calls `daemon_answers` and returns at the first `docker info`. It is
deliberately **not** inside `ZapretService::arm`, because `layer.rs`'s restore (`T10`) re-arms a saved
tier inside a transaction and a `colima start` there would stall it; and a read that woke would turn a
stopped carrier into a possible 120 s wait on a keystroke-independent timer.

## 6. Verified facts the plan rests on (measured, read-only)

* `docker --context colima info` answers through the **OrbStack shim** (`29.5.2 | Ubuntu 24.04.4
  LTS`), and `--context` wins over a hostile `DOCKER_HOST`. So a pinned context needs no socket path
  and no second spawn at detection time.
* `docker --context bogus info` fails (`context "bogus": context not found`) — so a missing context
  is a clean "daemon does not answer", which is exactly what recovery is for.
* `colima status --json` reports `docker_socket: unix:///Users/user/.colima/default/docker.sock` and
  `docker context inspect colima` reports the same host — the context exists and names Colima.
* `colima` is `/opt/homebrew/bin/colima` (0.10.3); `colima status` says running.
* `limactl list --format '{{.Name}} {{.Status}}'` and `limactl shell <name> -- true`,
  `limactl stop -f <name>` are what `ensure_daemon` drives with `LIMA_HOME=~/.colima/_lima`.

## 7. Open items (named, not silently dropped)

* **DNS `enable` recovery.** `crates/neko-control/src/dns.rs::runtime_ready` is shared between the
  mutating `enable` preflight and the read-only `doctor`, so the recovery is *not* put there; Part 1
  (context selection) still fixes DNS **visibility** on this machine. Deferred to keep recovery off
  read paths.
* The `just`-recipe advice for the **unbuilt image** is unchanged: building the exit image genuinely
  is an ecosystem step with no product command.
* `NEKOTUI_CTR_RUNTIME=docker` on a macOS machine with Colima installed pins the ambient context
  again; documented as the escape hatch.
* **The clippy gate is red at `HEAD`, and this iteration did not make it worse.** Measured on the
  pinned toolchain (`rust-toolchain.toml` = 1.98.1, which `rustup toolchain list` has active): the
  workspace reports findings under `all` + `pedantic` at `-D warnings` in files this iteration never
  touched — 21 in `neko-domain` (`doc_markdown` on `WireGuard`/`IPv4`/`IPv6`, `match_same_arms`,
  `manual_is_multiple_of`, `cast_possible_truncation`), 134 in `neko-runtime` alone before it stops
  the run, dominated by `doc_markdown` (56) and `single_char_add_str` (23). 1.97.1 and 1.98.0 report the
  same `neko-domain` set, so it is not a patch-release drift. The Homebrew toolchain on this machine
  (1.99.0, which `export PATH="/opt/homebrew/bin:$PATH"` selects over rustup's) is red *more* widely.
  **Attribution, which is the load-bearing figure:** mapping every `--> path:line` against the added
  lines of `git diff` leaves the added set **empty** — none of the files this iteration changed
  contributes a finding. The gate therefore reads: fmt, check, test and the static verifier green;
  clippy red for reasons that predate the branch, and measured rather than assumed.

## 8. Results

| What | Where |
|---|---|
| `Carrier.context` + `--context` in `invocation` | `crates/neko-runtime/src/zapret/carrier.rs` |
| `colima_carrier` (the macOS prefer-Colima rule) | same file |
| `ensure_daemon` + `CarrierRecovery`/`recovery_plan`/`parse_lima_instance`/`find_program`/`find_in`/`lima_home_dir`/`run_program` | same file |
| wake on the start paths | `crates/neko-control/src/zapret.rs` (`ensure_carrier`, `exit_up_with`), `crates/neko-control/src/app.rs` (`zapret_arm`) |
| advice + its test | `crates/neko-control/src/zapret.rs` (`ZapretExitStatus::advice`, `the_advice_names_the_state_the_machine_is_actually_in`) |
| tests | 8 new unit tests: 4 in `carrier.rs` (argv, recovery truth table, Lima parse, `find_in`), the pinned/unpinned `detect_with` pair, and the fixture reservations; 1 updated in `zapret.rs` |
| the runtime is a **parameter**, not the ambient environment | `Carrier::detect_with` + `runtime_from_env`/`NO_RUNTIME` (`crates/neko-runtime/src/zapret/carrier.rs`, re-exported by `zapret/mod.rs`), carried by `AppServiceConfig::zapret_runtime` and `ZapretService::carrier_runtime`, filled at the binaries' edge |
| the fixtures cannot reach the live daemon | `crates/neko-control/tests/{chain,layer,lan,zapret}_slice.rs` and `crates/neko-tui/src/app.rs` pass `NO_RUNTIME` |
| the layer fixture owns its ports | `TempRoot::reserve_block` + `port_is_free` (`crates/neko-control/tests/layer_slice.rs`) |
| the structural guard | `check_carrier_invariants` in `scripts/verify-static.py` |
| two verification corrections | `invocation`'s parameter renamed `subcommand` (0 clippy findings on added lines); `temp_dir()` given an atomic counter (a same-microsecond path collision made a parallel test flaky) |
| documents | `ADR-0150`, this doc, the CHANGELOG block, the report, the handbook §2.4 note |

## 9. Log

* `d8128c3` — start; reconnaissance (§§1–3), live evidence read-only (§2), plan (§5).
* implementation — `context` + `colima_carrier` + `ensure_daemon` and the control/app wiring; unit
  tests written; `cargo fmt` applied.
* verification — `cargo fmt --check` clean; `cargo check --workspace --all-targets --all-features`
  clean; `cargo test --workspace --locked --no-fail-fast` **1501 passed / 0 failed / 6 ignored**;
  `python3 scripts/verify-static.py` **228 passed / 0 failed / 1 warned** (228 then — the guard below is
  the six that took it to 234); clippy judged by **attribution** — **0 findings on added lines** on a
  tree that is red at `HEAD` for pre-existing reasons (§7 has the measured numbers).
  Two corrections fell out of verification: `invocation`'s parameter is `subcommand` (removing the new
  `argv`/`args` `similar_names` warning, and the sibling's too), and the module's `temp_dir()` test
  helper gained an atomic counter — its name could collide inside one microsecond, and a parallel test's
  `remove_dir_all` then broke another's `fs::write` (found once, fixed, run five times clean).
* documents — `ADR-0150`, the CHANGELOG block, the handbook note, this doc, the report.
* re-verification — after gating `COLIMA_CONTEXT` behind `#[cfg(target_os = "macos")]` (its only
  non-test reader, `colima_carrier`, is macOS-only, so a Linux or Windows build would otherwise carry
  it as dead code): `cargo fmt --all -- --check` clean and `cargo check --workspace --all-targets
  --all-features --locked` clean; `neko-runtime` carrier tests **23 passed / 0 failed** (the four new
  ones among them) and the `neko-control` advice tests **3 passed / 0 failed**.
* **verification, and the incident it produced.** Running the suite after the pin made the product
  correctly target Colima — and that turned `layer_slice`'s fixture from harmless into **destructive**:
  it drives a real `AppService`, whose restore tears down the exits it does not name, so the run
  removed the user's `nekotui-zapret-exit-2082` (`docker --context colima ps -a` came back without it;
  `nekotui-dns` survived). Two causes, both in the fixture, both fixed at the cause rather than by
  weakening a test:
  1. the fixture resolved its runtime from the ambient environment, so the machine's daemon *was* its
     runtime. `Carrier::detect_with` now takes the runtime as a parameter, `runtime_from_env` is the one
     reader of `NEKOTUI_CTR_RUNTIME`, and the value is carried from the binary's edge through
     `AppServiceConfig::zapret_runtime` to `ZapretService::carrier_runtime` — so the interface and the
     daemon cannot read one variable at two instants and disagree, and `NO_RUNTIME` (`nekotui-none`) is
     what a fixture, and a user, sets to see the machine without a carrier;
  2. the fixture assumed `DEFAULT_BASE_PORT + slot` was free. This product publishes an exit on exactly
     `2082`, so `TempRoot` now **reserves a block** whose whole `base..=base + AUX_SLOTS` is free,
     candidates one block apart so two tests running in one binary cannot pin the same port.
  The exit was then rebuilt from its intact bundle with the fixed binary
  (`./target/debug/nekotui zapret exit up "general ALT9 [flowseal]" --port 2082`), and the full suite was
  re-run with it up: it stays `Up`, publishing `127.0.0.1:2082->1080/tcp`. That is the check that the
  fix is real rather than a test that happens to pass.
* static guard taken — `check_carrier_invariants` in `scripts/verify-static.py`, six assertions, all
  green; the verifier reads **234 passed / 0 failed / 1 warned**. §7 records what clippy reads on this
  machine (red at `HEAD`, zero findings attributable to this iteration's lines).
