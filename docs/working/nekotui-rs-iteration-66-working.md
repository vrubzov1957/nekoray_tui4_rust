# Working document: iteration 66 — a restore raises the TUN it saved, and finds the carrier the machine actually uses

> Document status: **partial** · Opened 2026-10-31, closed 2026-10-31
> This document describes the tree as it stands. Item 2 is done and measured; item 1 is **half done**:
> the silent skip now names the command, but no password is raised, because the restore transaction
> lives in the daemon where `Prompt::Never` is the rule.

## 1. Task

| # | Task item | Acceptance criterion | State | Evidence |
|---|---|---|---|---|
| 1a | A restore that dropped the TUN must say what to do | The skip names the command that authorises the helper, in the confirmation and in the outcome line | **done** | `SkipReason::NotAuthorized` sentence in `neko-tui/src/layer_view.rs`; `remedy()` + `; fix:` clause in `neko-control/src/layer.rs`; ADR-0176 |
| 1b | A password must be asked for the TUN | An interactive restore raises an elevation prompt before the transaction, instead of skipping | **not done** — the daemon cannot prompt (`Prompt::Never`), and the window's elevation flow for a restore is not wired. The command the reader must run is named instead (§7) |
| 2a | A restore must find the container runtime after a reboot in daemon mode | Colima is detected from a registered context, without requiring the `colima` binary on a launchd `PATH` | **done** | `colima_context_registered`/`colima_context_registered_in`/`docker_context_name` in `neko-runtime/src/zapret/carrier.rs`; 24 carrier tests; ADR-0175 |
| 2b | When it cannot be found, the message names concrete steps | The restore line names the carrier command, not just the failure | **done** | `remedy()` (`colima start`, `docker context ls`, `just zapret-ctr-doctor`), `remedy_tests` |
| 3 | The zapret container's egress through the TUN must not change | Raise order and the TUN's saved exit port stay as they are | **kept** | `run_restore` T6 `apply_runtime` → T8 exits; `build_target`'s `tun_aux_port` untouched |

## 2. Initial repository state

- Branch `main` at `4fc7733`, `git status` clean.
- `project.json`'s `"iteration": 30` is stale metadata; the CHANGELOG and `docs/working/` carry 61–65, and
  this brief names 66, so the documents say 66.

## 3. Code map

| File | Responsibility | What changed |
|---|---|---|
| `crates/neko-runtime/src/zapret/carrier.rs` | container carrier detection and repair | `colima_carrier` no longer requires `find_program("colima")`; the context is read from the CLI's configuration (`DOCKER_CONFIG`/`$HOME/.docker` → `contexts/meta/*/meta.json`), with `docker_context_name` a one-field reader. `ensure_daemon` still needs `colima`/`limactl`, unchanged |
| `crates/neko-control/src/layer.rs` | the restore transaction | `remedy(skipped)` — the actionable sentence for `NotAuthorized` and `ContainerMissing`, appended by `restore_outcome` as `; fix: …` after the skipped list |
| `crates/neko-tui/src/layer_view.rs` | the restore confirmation | `reason_sentence` names the command for `NotAuthorized` and `ContainerMissing`; the partial-restore test asserts the new sentence |
| `docs/adr/ADR-0175-…`, `ADR-0176-…` | the two decisions | new |

## 4. Hypotheses and checks

| # | Hypothesis | Check | Outcome |
|---|---|---|---|
| H1 | The TUN is skipped, not failing | `restore_facts` sets `tun_ready: tun_ready()`; `plan_restore` pushes `Skipped::Tun { NotAuthorized }` when false; the daemon paths pass `Prompt::Never` | **confirmed** — a daemon cannot ask, so the skip was silent by construction |
| H2 | The exits are skipped because `container_runtime` is false | `restore_facts` derives it from `zapret_exits()`; `plan_restore` pushes `ContainerMissing` per exit | **confirmed** — the reader's line names the exit, not a start failure |
| H3 | The runtime was not found because detection required the `colima` binary | `colima_carrier` began with `find_program(COLIMA_PROGRAM)?`, and `RUNTIME_DIRS` exists precisely because launchd has no login `PATH` | **confirmed** — and `verify-static.py`'s guard forbids the obvious shortcut (`docker context …`), so the config is read instead |
| H4 | Raising the container before the runtime would break its egress | `run_restore` T6 → T8 | **confirmed and untouched**: the TUN exists before the container is raised |
| H5 | The remedy belongs on the same line as the loss | `restore_outcome` builds one message; `restore_confirm_body` shows reasons before the action | **confirmed by test** — the `; fix:` clause is asserted to come after `skipped:` |

## 5. Plan and progress

1. Read the restore path, the plan's skip reasons and the carrier detection. **Done.**
2. Item 2: registered-context detection + tests. **Done.**
3. Item 1b: an interactive elevation prompt for a restore. **Not started** — see §7.
4. Remedy on the line + in the confirmation. **Done.**
5. Gates. **Done** (§8).

## 6. Decisions, risks, must-not-break

- **The product never runs a `docker context` subcommand** (`ADR-0150`, enforced by
  `verify-static.py`). Detection reads the CLI's configuration; it does not ask the CLI to rewrite or
  report its own context.
- **A registered context with a stopped VM is still the carrier.** Starting it is `ensure_daemon`'s job;
  reporting it as "no runtime" would tell a reader to install what they have.
- **The daemon does not prompt, and this iteration does not make it.** A remedy line is not a prompt;
  §7 states the difference and what remains.
- **A remedy does not make a restore complete.** `restore_outcome` still returns `complete: false` when
  anything was skipped (`ADR-0149`'s distinction between a warning and a loss stands).
- **T6 → T8 order and `tun_aux_port` are untouched.** The container egresses through the TUN; raising it
  first would point it at a port nothing serves.
- **`NEKOTUI_CTR_RUNTIME` is still read in one place.** The remedy text names it only as "the runtime
  variable documented in the runbook", because `verify-static.py` counts the literal.

## 7. The remaining half of item 1

The reader asked for a password prompt. What blocks it is architectural, not incidental: the restore
runs as a background operation in the daemon, and every daemon path passes
`neko_platform::elevation::Prompt::Never` on purpose (a reconcile tick must never open a dialog).

The shape that would work, for the next iteration:

1. The TUI, at the moment it starts a restore, asks `neko_platform::elevation::tun_ready()`. When the
   saved layer has `tun: true` and the helper is not authorized, it runs the same install the
   `nekotui helper install` CLI runs (`helper_install_commands`) with a real password prompt, then
   starts the restore — the key press is the user action that makes a prompt correct.
2. In the daemon (auto-restore after boot) there is nobody to ask, so the remedy line is the answer,
   and the restore stays partial.

Nothing of that is implemented here, and the report says so.

## 8. Verification log

| Command | Result |
|---|---|
| `cargo fmt --all -- --check` | clean |
| `cargo test -p neko-runtime --lib carrier --locked` | 24 passed, 0 failed |
| `cargo test -p neko-control --lib layer --locked` | 28 passed, 0 failed |
| `cargo test -p neko-tui --lib layer_view --locked` | 8 passed, 0 failed |
| `cargo check --workspace --all-targets --locked` | clean |
| `python3 scripts/verify-static.py` | 238 passed, 0 failed, 1 warned (pre-existing: generated build caches present) |

The one failure seen during the iteration was a stale expectation in
`the_restore_prompt_splits_complete_from_partial` (it asserted the old TUN sentence); the expectation
was updated to the new one, not the sentence reverted. `verify-static.py` also caught a real violation:
the first draft ran `docker context inspect`, which `ADR-0150` forbids — the implementation was changed
to read the configuration instead.

## 9. Manual verification (not run here)

1. On the reader's Mac, with the daemon running and Colima's VM stopped: `f` → the line must name
   `colima start`, not `docker ps failed`.
2. Start Colima (`colima start`), then `f` again, with no terminal `PATH` fix: the zapret exit must be
   raised and the line must report it, because detection now reads `~/.docker/contexts/meta`.
3. Restore a snapshot with TUN enabled and the helper **not** installed: the confirmation must name
   `nekotui helper install`, and the outcome line must repeat it. Installing the helper and restoring
   again must raise the TUN (this is the half this iteration did not wire — expect the skip to remain
   until 1b lands).
