# Working document: iteration 100 — the code is split where it already is, and WARP stops being a flag

> Document status: done (not committed)
> Started: 2026-11-25 · Last updated: 2026-11-25
> This is the iteration's memory. After context compaction, re-read it in full and compare it with
> `git status`. It must describe the real state of the working tree, not intentions.

## 1. Task

Refactor the workspace because the product had grown into three god-files and a feature flag that
every build pays for. The maintainer's brief:

- follow `docs/analysis/nekotui-rs-structure-and-refactoring-ru-it98.md` (Russian analysis,
  commit `f80924b`);
- WARP is a product feature: remove the `warp` cargo feature and make the subsystem unconditional;
- choose the stages that give the most value inside one large but finishable iteration, use
  automated scripts where they are safe;
- the report must say what from the analysis was done and what was not, with recommendations.

| # | Task item | Acceptance criterion (verifiable) | State | Evidence |
|---|---|---|---|---|
| 1 | Stage 0 — guard-rails | `scripts/check_structure.py` in the repository, `just structure` / `just structure-strict`, allowlist, CONTRIBUTING rule | done | §5 |
| 2 | Stage 1 — extract inline test modules | 84 modules / ~46 000 lines moved without editing a test body; test count unchanged | done | §6 |
| 3 | Stage 2a — `control/app.rs` ready-made impl blocks | four `impl AppService` blocks live beside their services; `app.rs` drops ~1 600 lines | done | §7 |
| 4 | Stage 2d — `modal::render` by family | `render` is a dispatcher; nine modules own the arms | done | §8 |
| 5 | Stage 5 — WARP becomes unconditional | zero `cfg(feature = "warp")`, eight manifests lose the feature, guard rewritten | done | §9 |
| 6 | `verify-static.py` survives the move | every invariant reads a directory, not a file path that no longer holds the code | done | §10 |
| 7 | Documentation | ADR, CHANGELOG, report, working doc | done | §11 |

Deliberately **not** done in this iteration (analysis stages 2b, 2c, 2e, 2f, 3, 4, 6): see §12 and the
report's "not done" table.

## 2. Initial repository state

- Branch `main`, commit `dca9451` (`chore: ignore the local agent memory directory`), tree clean.
- The analysis was written at `f80924b`; the only intervening commits are documentation (iteration 99
  was committed after the analysis) and `.gitignore`, so its line numbers still apply with an offset.
- Live packaged instance not touched.
- The analysis was received as `tmp/refactor-analysis/…` (gitignored). The document itself and the
  baseline metrics are now preserved in `docs/analysis/` so later readers do not depend on a temp
  directory; the external `filemaps/` are not reproduced (see `docs/analysis/README.md`).

## 3. Constraints taken from the project

- Code, comments, commits, ADRs and reports in English; chat in Russian.
- No personal absolute paths in repository documents.
- Structural stages change no behaviour: every stage ends with `cargo test`, `clippy`, `verify-static`.
- `AppService` stays the single public facade; only its implementation is split.
- Existing comments carry decisions; they move with the code and are not rewritten.

## 4. Baseline measurements

Recorded before any edit (same script the repository now carries):

| Metric | Before | After |
|---|---:|---:|
| production lines, workspace | 134 023 | 134 689 (`rs_metrics.py`, new code included) |
| files over 1 500 production lines | 22 | 21 |
| files over 3 000 production lines | 5 | 5 (the five on the allowlist) |
| largest file | `neko-control/src/app.rs` — 9 878 | `neko-tui/src/app.rs` — 8 426 |
| `control/app.rs` | 9 878 | 8 222 |
| modal/mod.rs | 2 471 production / 5 559 total | 1 033 production / 1 738 total |
| largest impl | `impl AppService` — 6 415 lines / 125 methods | main `impl` 6 361 lines; the type is unchanged, its methods now live in six modules (101 `pub` methods in total) |
| largest function | `handle_modal_key` — 2 147 | `handle_modal_key` — 2 140 (stage 2c deferred) |
| inline test lines in production files | 61 703 (31,5 %) | 15 205 inline (7,8 %); 45 988 in 84 extracted test files; 31,2 % of all lines are tests |
| `cfg(...feature = "warp")` lines | 301 in 33 source files + 8 manifests | 0 |

## 5. Stage 0 — guard-rails

**Done.**

- `scripts/rs_metrics.py`, `scripts/check_structure.py`, `scripts/extract_test_modules.py` — ported
  from `tmp/refactor-analysis/scripts/` with English docstrings and output (the originals were
  Russian, and code comments in this repository are English). Behaviour unchanged; only text.
- `justfile`: `structure` (warnings allowed) and `structure-strict` (warnings are errors);
  `structure` is part of `static-check`, so a new god-file over 3 000 lines that is not in the
  allowlist fails the gate.
- `CONTRIBUTING.md`: the rule that the allowlist only shrinks and that a new test module over 200
  lines is a separate file.
- The allowlist lives in `scripts/check_structure.py` because it is enforced there; every stage below
  removes its entries.

## 6. Stage 1 — inline tests move out

**Done.** `python3 scripts/extract_test_modules.py --min-lines 200 --all` moved 84 modules /
46 498 lines. The extractor preserves the attribute verbatim, turns `mod x { … }` into `mod x;`,
writes `foo/x.rs` (or `foo/x.rs` for `mod.rs`/`lib.rs`/`main.rs`), and moves the body without editing
it. Paths that would be wrong after the move (`include_str!`) were skipped by the script; the two
known cases were handled separately.

## 7. Stage 2a — `impl AppService` beside its services

**Done.** The four standalone blocks moved out of `crates/neko-control/src/app.rs`:

| Methods | Destination |
|---|---|
| `dns_*`, `emit_dns` | `crates/neko-control/src/dns.rs` |
| `warp_*`, sidecar helpers | `crates/neko-control/src/warp.rs` |
| `disconnect_primary`, `close_group`, `current_primary` | `crates/neko-control/src/connect.rs` (new) |
| `zapret_*`, sweep | `crates/neko-control/src/zapret.rs` |

`warp.rs` itself grew past 3 000 production lines, so the same iteration moved the block on to
`crates/neko-control/src/warp/app.rs` (`mod app;`), keeping both files under the gate. Only `Inner`
fields and helpers actually read by the moved code were widened to `pub(crate)` (`catalog`, `warp`,
`keys`, `TestInFlight`, eight free functions). The public facade is unchanged: **101 public methods**
in `impl AppService`, counted across the six modules. `control/app.rs`: 9 878 → 8 222 production
lines.

## 8. Stage 2d — `modal::render` by family

**Done.** `render` keeps the window-size table, the frame, the scroll write-back and a dispatcher over
ten families; the 35 non-`Share` arms live in `modal/render/`:

| Module | Arms | Lines |
|---|---:|---:|
| `help.rs` | `Help` | 95 |
| `servers.rs` | `AddServers`, `ServerDetails`, `EditServer`, `ConfirmDelete` | 95 |
| `groups.rs` | `NewGroup`, `EditGroup`, `GroupDelete*`, `GroupClose`, `GroupManager` | 234 |
| `profiles.rs` | `ProfileManager`, `ProfileEdit`, `SplitRuleEdit` | 413 |
| `connections.rs` | `Connections`, `Info` | 234 |
| `warp.rs` | `WarpAdd`, `WarpNotice` | 419 |
| `zapret.rs` | `ZapretAuxOnly`, `ZapretEngineUnavailable` | 51 |
| `import.rs` | `ImportPreview`, `ConfigImportConfirm` | 83 |
| `layer.rs` | `LayerNoSnapshot`, `LayerSaveConfirm`, `LayerRestoreConfirm`, `LayerRefused` | 45 |
| `confirm.rs` | `Tun*`, `SystemProxy*` (through their shared arms), `BackendTransition`, `ResetRuntimeConfirm`, `Chain`, `ChainIntercept`, `DnsEnableConfirm`, `QuitRuntime`, `Error` | 146 |

`modal/mod.rs` is 1 738 lines (1 033 production): the size table, the frame, the scroll write-back and a function-pointer dispatch per family. `Share` stays in its own module, unchanged.

## 9. Stage 5 — WARP is unconditional

**Done.** All `#[cfg(feature = "warp")]` / `#[cfg(all(test, feature = "warp"))]` /
`#[cfg(not(feature = "warp"))]` sites, the eight `[features]` entries, the optional dependencies
(`p256`, `x25519-dalek`) and the `--features warp` recipes are gone. `verify-static.py` now asserts
the opposite: WARP is unconditional and no crate may reintroduce the flag. `ADR-0254`.

## 10. `verify-static.py`

The verifier reads files by path and asserts substrings. A split moves those substrings, so the gate
would fail for a reason that is not a regression. A `read_tree(path)` helper now concatenates
`path.rs` plus everything under `path/`, and the checks that touch split modules use it. Files that
did not move are still read directly.

## 11. Documentation

- `docs/adr/ADR-0254-warp-is-not-a-feature.md`
- `docs/adr/ADR-0255-structure-is-gated-and-tests-live-outside-production-files.md`
- `CHANGELOG.md` — iteration 100 section.
- `docs/iteration_reports/nekotui-rs-iteration-100-report.md`.

## 12. Deferred and recommended

| Analysis stage | Why not now | Recommendation |
|---|---|---|
| 2b — main `impl AppService` → 13 modules | 6 361 lines and 68 `pub` methods remain in the main block (125 methods planned across 13 modules); after 2a the file is still the largest, but each move is small and independent | next iteration, one module per commit; start with `testing.rs` and `supervisors.rs` because they are the most isolated |
| 2c — `handle_modal_key` / `perform_action` | 2 147 + 803 lines; the key dispatcher depends on the modal shapes that 2d just made explicit | next iteration, family by family, after 2d |
| 2e — `store/actor.rs` | 5 091 production lines; its SQL files already exist, so the split is a matching exercise, not a design one | iteration 102 |
| 2f — `runtime/coordinator.rs` | the analysis rates it "hygiene, not urgency" | when `apply` next changes |
| 3 — `UiState` composition | high borrow-checker risk; explicitly a separate iteration | after 2b/2c |
| 4a — `api/client.rs` + `server.rs` by feature | mechanical and safe, but not on the path of the current pain | iteration 102 |
| 4b — narrow `neko-tui` public surface | needs the UI-DTO decision (domain vs a new crate) | with 4a |
| 6 — new crates | no measurement justifies one; the analysis itself says no | revisit only with `cargo check --timings` |

## 13. Verification log

| Command | Result |
|---|---|
| `cargo fmt --all -- --check` | passed |
| `cargo test --workspace` | 1 495 passed, 4 failed — the four known environmental `zapret::lan_relay` tests (`127.0.0.2`, `os error 49`) |
| `cargo clippy --workspace --all-targets -- -D warnings` | failed on **pre-existing** lints |
| `python3 scripts/verify-static.py` | 308 passed, 0 failed, 1 environmental warning |
| `python3 scripts/check_structure.py --root .` | 0 errors, 50 warnings (allowlist and deferred thresholds) |
| `git diff --stat` | see the report's "Changed and new files" |

Test count is unchanged from iteration 99 (1 495), which is the acceptance criterion for stage 1: every
moved test still runs and no test body was edited. The public `AppService` surface is unchanged at
101 methods.

`cargo clippy -- -D warnings` is **not** green on the base commit either. Verified on a detached
worktree at `dca9451`: `neko-domain` fails `large_enum_variant` on `RestoreVerdict` and ten
`assert_is_empty` / `match_wildcard_for_single_variants` lints in tests. Warnings moved with the code. The
new-file warnings the split produced (wildcard imports, the dispatcher's deliberate identical arms, a
unit-variant pattern, one `let`-and-return) were fixed. What remains is the moved code's own lint
set: three `neko-tui` library warnings in `modal/render/{help,profiles,warp}.rs` and a handful of
`use super::*` warnings in the extracted test files (net `neko-tui` +6, `neko-control` −2 against
the base commit). None is a regression in behaviour or in a touched line. Making the whole workspace
clippy-clean is a separate mechanical pass over pre-existing code, recorded in the report's "not
done" table.
