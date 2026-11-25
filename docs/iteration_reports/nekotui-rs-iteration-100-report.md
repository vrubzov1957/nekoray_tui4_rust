# Iteration 100 report: the code is split where it already is, and WARP stops being a flag

**Project:** NekoTUI · **Date:** 2026-11-25 · **Working document:**
`docs/working/nekotui-rs-iteration-100-working.md`

## Status

**SUCCESS (scoped to stages 0, 1, 2a, 2d and 5 of the analysis; nothing committed).** These are the
stages the analysis itself ranks best on value per effort, plus the maintainer's WARP decision. No
behaviour changed: the workspace test count is identical (1 495) and `AppService` still exposes 101
public methods. The larger structural stages (2b, 2c, 2e, 3, 4) are explicitly **not** part of this
iteration and are listed under "Not done" with a recommended order.

## What was done

The numbering follows `docs/analysis/nekotui-rs-structure-and-refactoring-ru-it98.md` §5.

1. **Stage 0 — guard-rails** — **done**. `scripts/check_structure.py` enforces the thresholds and
   runs from `just static-check`; `just structure` (warnings) and `just structure-strict` are the
   manual entry points; `scripts/rs_metrics.py` prints the before/after tables; `CONTRIBUTING.md`
   states the two rules that make the allowlist honest (no new code in an allowlisted file, a test
   module over 200 lines is its own file). Evidence: `python3 scripts/check_structure.py --root .`
   exits 0 with 50 warnings and 0 errors.
2. **Stage 1 — inline tests move out** — **done**. 84 `#[cfg(test)] mod` bodies / 46 498 lines were
   extracted into `foo/tests.rs` or `foo/<name>_tests.rs` by `scripts/extract_test_modules.py`. The
   script preserves the attribute, moves the body without edits and keeps `use super::*` pointing at
   the same parent. The two `include_str!` cases (`api/client.rs`, `runtime/zapret/carrier.rs`) were
   skipped by the script and left inline, as designed. Evidence: the workspace test count before and
   after is 1 495; `tui/state.rs` lost 3 212 test lines from its production file, `modal/mod.rs`
   3 088, `store/actor.rs` 2 548.
3. **Stage 2a — `impl AppService`'s standalone blocks** — **done**. The DNS block moved to
   `control/dns.rs`, WARP to `control/warp/app.rs`, the Primary/AUX close operations to a new
   `control/connect.rs`, and zapret to `control/zapret.rs`. `Inner::catalog`, `Inner::warp` and the
   helpers the blocks call became `pub(crate)`; no public signature changed. `control/app.rs` went
   from 9 878 to 8 222 production lines. `warp.rs` crossed 3 000 production lines after receiving its
   block, so the same iteration moved the block on to `warp/app.rs` (`mod app;`) instead of
   allowlisting the growth.
4. **Stage 2d — `modal::render` by family** — **done**. The 35 non-`Share` arms moved into
   `modal/render/{help,servers,groups,profiles,connections,warp,zapret,import,layer,confirm}.rs`.
   `modal/mod.rs` keeps a size table (`window_fraction`), the frame and the scroll write-back, and
   dispatches through a function pointer per family. 5 559 → 1 738 lines total (1 033 production);
   the largest function in the crate is no longer `render`.
5. **Stage 5 — WARP is unconditional** — **done**, choosing the analysis's option A (the maintainer
   confirmed WARP is a product feature). 301 gated lines across 33 source files: 278
   `#[cfg(feature = "warp")]` item attributes, 9 `#[cfg(not(feature = "warp"))]` fallbacks, 10
   `#[cfg(all(test, feature = "warp"))]` attributes and 4 crate-level `#![cfg(feature = "warp")]`.
   The eight `[features]` entries, the optional `p256` / `x25519-dalek` dependencies and the
   `--features warp` recipes are gone too. `verify-static.py` asserts
   the inverse now, so the flag cannot return unnoticed. `ADR-0254`.
6. **`verify-static.py` survives the move** — **done**. `read()` concatenates a module file with its
   module directory (positive assertions about test names and render arms); `read_file()` reads one
   file for absence assertions; `read_control_app()` joins the six `AppService` modules.
   `check_resync_invariants` and the LAN/carrier scans skip extracted test files, which is the
   external-file equivalent of the old `production()` cut at an inline `#[cfg(test)] mod`. The
   static verifier reports 308 passed / 0 failed.
7. **Documentation and memory** — **done**. `ADR-0254`, `ADR-0255`, `CHANGELOG.md`, this report and
   the working document; `ADR-0135` records that its "the feature is a code pass" remnant is closed.

## Changed and new files

The mechanical stage produced many new files by pattern rather than by hand. The table groups them;
`git status` is the complete list.

| Path | Type | What changed and why |
|---|---|---|
| `scripts/check_structure.py` | new | structural gate: file/test/impl/function thresholds and the shrinking allowlist |
| `scripts/rs_metrics.py` | new | production/test line counts, test-module scanner shared with the gate |
| `scripts/extract_test_modules.py` | new | behaviour-neutral extraction of inline test modules |
| `justfile` | modified | `structure`, `structure-strict`, `structure-metrics`; `check_structure` added to `static-check`; `--features warp` removed from four recipes |
| `CONTRIBUTING.md` | modified | the allowlist rule and the 200-line test-module rule |
| `.gitignore` | modified | `__pycache__/` and `*.pyc`, so running the helper scripts leaves no untracked noise |
| `crates/**/src/**/tests.rs`, `crates/**/src/**/*_tests.rs` | new (84 modules, 83 named `*tests.rs` plus `warp/register/protocol.rs`) | test bodies moved out of production files, unchanged |
| `crates/neko-control/src/connect.rs` | new | `disconnect_primary`, `close_group`, `current_primary` moved out of `app.rs` |
| `crates/neko-control/src/warp/app.rs` | new | the WARP `impl AppService` block, moved out of `warp.rs` after stage 2a |
| `crates/neko-control/src/{app,dns,warp,zapret}.rs` | modified | implementation split; `Inner` fields/helpers widened to `pub(crate)` |
| `crates/neko-tui/src/modal/render/{mod,help,servers,groups,profiles,connections,warp,zapret,import,layer,confirm}.rs` | new | the modal body arms, one family per module |
| `crates/neko-tui/src/modal/mod.rs` | modified | size table + dispatcher instead of a 1 574-line match |
| 33 `.rs` files across `crates/` and `bins/` | modified | `cfg(feature = "warp")` removal and the comments that described the gating |
| 8 `Cargo.toml` files (6 crates, 2 bins) | modified | `[features]` entries removed; `p256`/`x25519-dalek` ordinary dependencies |
| `crates/neko-{runtime,control}/tests/warp_*.rs` | modified | crate-level feature attribute removed; the `#[ignore]` opt-in stays |
| `scripts/verify-static.py` | modified | module-aware reads; the WARP check inverted; test files excluded from production scans |
| `docs/adr/ADR-0254-warp-is-not-a-feature.md` | new | the WARP decision |
| `docs/adr/ADR-0255-structure-is-gated-and-tests-live-outside-production-files.md` | new | the structure decision |
| `docs/adr/ADR-0135-…warp-is-an-ordinary-group….md` | modified | records that iteration 100 closed the leftover flag |
| `docs/working/nekotui-rs-iteration-100-working.md` | new | iteration memory, measurements, verification log |
| `docs/iteration_reports/nekotui-rs-iteration-100-report.md` | new | this report |
| `CHANGELOG.md` | modified | iteration 100 section |

## Key decisions

- **WARP is compiled unconditionally; the cargo feature is deleted.** `ADR-0254`. The flag was on by
  default, its off-build was a no-op second run in `verify-fast`, and every reader paid for 301
  gated lines. The guard is now the inverse: reintroducing the flag fails `verify-static.py`.
- **The structure is gated at the current state, with an allowlist that only shrinks.** `ADR-0255`.
  Setting the thresholds at the target would have left CI red from day one; a red gate is a bypassed
  gate. The five files still over 3 000 production lines are named in the script and justified there.
- **Tests extracted from production files are tests for the metrics and the gate.**
  `is_test_module_file()` is shared by both scripts, so the post-extraction table stays comparable
  with the baseline instead of claiming the workspace grew by 46 000 lines.
- **`AppService` stays the single facade; only its implementation is split.** The moved blocks use
  `impl crate::app::AppService`, so the type did not change and the API/CLI/TUI keep one entry point.
  `Inner` fields were widened to `pub(crate)`, never to `pub`.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo fmt --all -- --check` | passed | — |
| `cargo test --workspace` | 1 495 passed, 4 failed | the four are the pre-existing `zapret::lan_relay` tests; test count is identical to iteration 99 |
| `cargo clippy --workspace --all-targets -- -D warnings` | failed on **pre-existing** lints | `neko-domain`: `large_enum_variant` on `RestoreVerdict` and ten test lints (`assert_is_empty`, `match_wildcard_for_single_variants`). Verified identical on a detached worktree at `dca9451`. The split's own new-file warnings were fixed; the moved code kept its lints (net `neko-tui` +6, `neko-control` −2) |
| `python3 scripts/verify-static.py` | passed | 308 passed, 0 failed, 1 environmental warning |
| `python3 scripts/check_structure.py --root .` | passed | 0 errors, 50 warnings (allowlist + deferred thresholds) |
| `cargo check --workspace` (warm) | 10.8 s | the analysis measured 13.4 s at `f80924b`; not a controlled comparison, and this iteration does not claim a build win from splitting files |
| test count before/after | 1 495 / 1 495 | the stage-1 acceptance criterion |
| `AppService` public methods | 101 / 101 | counted across `app.rs`, `connect.rs`, `dns.rs`, `warp.rs`, `warp/app.rs`, `zapret.rs` |

**Pre-existing errors** (existed before the iteration, verified on the base commit):
- `zapret::lan_relay::{tests,publisher_tests}` — four tests bind `127.0.0.2`, which this machine
  cannot assign (`os error 49`). They fail on `dca9451` for the same reason.
- `cargo clippy -- -D warnings` — the `neko-domain` lints above fail on `dca9451` in a detached
  worktree. This repository's clippy gate has been red independently of this iteration; the
  structural gate (`just static-check`) is green.

**Fixed errors and their regression tests** (introduced and removed during the iteration):
- A stage-2a move initially left `AppService`'s private helpers unreachable from the new modules;
  the compiler’s `E0624` list is what identified the exact `pub(crate)` widening set. No test was
  changed to accommodate it.

## Commands

```bash
# structure and metrics
python3 scripts/rs_metrics.py --root .
python3 scripts/check_structure.py --root .

# the mechanical test extraction (dry run first)
python3 scripts/extract_test_modules.py --dry-run --min-lines 200 --all
python3 scripts/extract_test_modules.py --min-lines 200 --all

# the full gate
cargo fmt --all -- --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
python3 scripts/verify-static.py
```

**Manual verification:** none required for behaviour. The refactor is compiled and tested; the
maintainer can confirm the packaged instance still starts and the WARP group/keys behave exactly as
before, but no code path changed.

## Not done and limitations

The analysis's plan is larger than one iteration. Everything below is **deferred on purpose**, in the
order the analysis recommends.

| Analysis stage | Why not now | Recommendation |
|---|---|---|
| **2b** — the main `impl AppService` → 13 modules (6 361 lines / 68 `pub` methods remain; 125 methods planned) | After 2a it is still the largest impl; each module move is independent and reviewable on its own | Next iteration, one module per commit. Start with `app/testing.rs` and `app/supervisors.rs`; both are the most isolated |
| **2c** — `handle_modal_key` (2 140) and `perform_action` (802) | 2d has just made the modal families explicit; the key dispatcher can now mirror them | Next iteration, family by family. Keep `run_blocking` as the event loop (≤ 300 lines) |
| **2e** — `store/actor.rs` (5 050 production) | Its SQL modules (`groups.rs`, `catalog.rs`, …) already exist, so the split is matching, not design | Iteration 102; the analysis's ranges are exact |
| **2f** — `runtime/coordinator.rs` (2 921) | The analysis rates it "hygiene, not urgency"; four outgoing module edges | When `apply` next changes |
| **3** — `UiState` → 10 sub-structures (3 609 production, 53 fields) | High borrow-checker risk; the analysis says explicitly not to do it "along the way" | A dedicated iteration, starting with the isolated `zapret`/`dns` sub-structures |
| **4a/4b** — `api/client.rs` + `server.rs` by feature; narrow `neko-tui`'s public surface | Mechanical and safe, but not on the path of the current pain; 4b needs a UI-DTO decision | With 2b finished, to avoid re-splitting the same API twice |
| **6** — new crates | No measured win; the analysis itself recommends against it | Only with `cargo check --timings` evidence |
| `neko-api` `server` feature (drop `axum` from the TUI build) | Separate dependency change; needs its own CI matrix | A build-time iteration, not a file-splitting one |

Known limitations of what *was* done:

- `check_structure.py --strict` still fails: 50 warnings remain, including the five allowlisted files
  and the deliberately deferred `handle_modal_key` / `perform_action` / `impl DbHandle` /
  `impl UiState`. The non-strict gate (what `just static-check` runs) is green, which is the state
  `ADR-0255` describes.
- Test extraction moved the tests but not `test_support` fixtures that several modules share; those
  still sit in the parent files. A later stage can move them to a `#[cfg(test)] pub(crate) mod
  test_support;` as the analysis suggests.
- `control/zapret.rs` grew from 3 762 to 4 330 production lines by receiving its moved block; it is
  the next candidate after 2b, together with `warp.rs` (2 529).
- The metrics script counts `crates/*/tests/*.rs` (integration suites) as production, exactly as the
  analysis did. Changing that definition now would break comparability with the baseline tables.
- `project.json` still records iteration 30. It was already stale before this iteration and is a
  metadata snapshot, not a structural artifact; refreshing it is a separate housekeeping task.

## Notes for the next iteration

- **2b first, and one module per commit.** The facade is already split physically; the remaining work
  is moving methods, and the compiler's `E0624` list is a reliable guide to the `pub(crate)` set.
  Do not change a signature while moving: the acceptance is still 101 public methods.
- **`verify-static.py` is now module-aware, but its `sources`-based checks still treat integration
  tests as production.** When 2e splits `actor.rs`, check whether a `crates/neko-store/tests/*.rs`
  string starts satisfying a production assertion; if so, reuse `_is_test_module_file`.
- **The WARP removal touched comments, not just attributes.** A grep for "feature off", "off-build"
  and "behind the `warp` feature" was part of the change; keep that habit for the next flag removal.
- **Do not add a new crate to finish the refactor.** The analysis's rule stands: a crate needs a
  `cargo check --timings` measurement and no cycle, otherwise it is moving lines.
