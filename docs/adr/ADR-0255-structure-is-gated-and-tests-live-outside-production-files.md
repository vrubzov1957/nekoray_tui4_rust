# ADR-0255 — Structure is gated, and a test module is not production code
-it98
**Status:** Accepted (iteration 100).
**Date:** 2026-11-25
**Related:** `docs/analysis/nekotui-rs-structure-and-refactoring-ru-it98.md` (the analysis this
implements), `CONTRIBUTING.md`, `scripts/check_structure.py`, `scripts/rs_metrics.py`,
`scripts/extract_test_modules.py`, `scripts/verify-static.py`.

---

## Context

By iteration 99 the workspace had 212 Rust files and ~196 000 lines. Its crate boundaries were sound,
but 59 % of production code lived in 32 files of 1 000 lines or more, and three files
(`neko-control/src/app.rs`, `neko-tui/src/app.rs`, `neko-store/src/actor.rs`) held 17.5 % of all
production lines between them. Thirty-one percent of the code was tests, and most of it lived inside
the production files it tested: `tui/state.rs` was 47 % test lines, `modal/mod.rs` 56 %.

The pattern was not "large files" as such; it was a **god-impl and a god-match**:

- `impl AppService` — 6 415 lines and 125 methods in one module;
- `handle_modal_key` — 2 147 lines and 344 branches;
- `modal::render` — 1 590 lines and 171 branches;
- `impl UiState` — 1 959 lines and 101 methods.

A large file that changes rarely is a reading problem. These changed constantly: 38 % of all commits
touched `tui/app.rs` and the same share touched `control/app.rs`. Every feature added a line to the
same impl, and every merge conflicted in the same place.

The analysis also measured the build: a warm `cargo check --workspace` is 13.4 s. Splitting files does
**not** make it faster, because rustc compiles a crate at a time. The wins are navigation, merge
conflicts and the ability to see one subsystem at a time; build time is a separate lever
(dependencies, features) and was addressed for WARP by `ADR-0254`.

## Decision

**The structure is enforced by a gate, and tests are files of their own.**

1. **`scripts/check_structure.py` is part of `just static-check`.** It fails on a new file over 3 000
   production lines that is not in its allowlist, and warns on a file over 1 500, a test module over
   800, an `impl` over 1 200 lines or 60 methods, and a function over 250 lines.
2. **The allowlist may only shrink, and no new code goes into a file on it.** The list is in the
   script so the gate and the exception cannot drift apart. Every stage that fixes an entry removes
   it in the same change. (At the end of iteration 100 it holds the files whose *production* lines
   are still over 3 000: `control/app.rs`, `control/zapret.rs`, `store/actor.rs`, `tui/app.rs`,
   `tui/state.rs`. Test extraction does not reduce production lines, so those entries stay until
   stages 2b/2c/2e/3 split the implementations.)
3. **A test module is not production code.** Every `#[cfg(test)] mod` over 200 lines lives in
   `foo/tests.rs` or `foo/<name>_tests.rs`, produced by `scripts/extract_test_modules.py`. The script
   is mechanical: it preserves the attribute, turns the block into `mod x;`, and moves the body
   without editing it, so `use super::*` still names the same parent. The metrics and the gate treat
   those files as tests (`is_test_module_file`), which is what keeps the two tables comparable.
4. **`scripts/verify-static.py` reads a module, not one file.** Its positive assertions about test
   names and render arms use `read()`, which concatenates the file and its module directory;
   absence assertions use `read_file()` so an extracted test cannot satisfy or defeat them.
5. **`AppService` remains the single public facade.** Only its implementation is split: the four
   standalone `impl AppService` blocks moved beside their services (`dns.rs`, `warp/app.rs`,
   `connect.rs`, `zapret.rs`), and the modal render arms moved into `modal/render/<family>.rs`.
   The public method count stays 101. New service modules are `pub(crate)`; nothing outside the crate
   gains a new entry point.

## Consequences

- A new god-file fails CI instead of being discovered a year later. The thresholds are deliberately
  set where today's tree already sits, so the gate is green on the day it lands and only new growth
  trips it.
- Refactoring stages are reviewable one commit at a time: a move has no behaviour change, and the
  number of tests and the public method count are the evidence.
- The average file is smaller but the number of files grows (212 → 309 across the workspace, most of
  them test modules). That is the intended trade: one reason to change per file.
- The split does **not** reduce build time, and this ADR does not claim it does. `ADR-0254` is the
  build-time change in this iteration; the remaining lever is `neko-api`'s `server` feature, deferred
  with stage 4a.

## Alternatives considered

- **New crates (`neko-zapret`, `neko-view`, `neko-wire`).** Rejected for now: the analysis found no
  measured `cargo check --timings` win, and a crate split on top of unsplit internals moves lines
  without creating a boundary (analysis §5.7).
- **Thresholds at the target instead of the current state (file ≤ 1 500, no allowlist).** Rejected:
  it would leave CI red from the first day, and a gate that is red is a gate people bypass. The
  allowlist is the honest record of what is left.
- **Move tests into `crates/*/tests/` integration suites.** Rejected: those test the public contract
  from outside, while these modules need `use super::*` and private helpers. A sibling module keeps
  the same parent and the same visibility.
