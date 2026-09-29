# nekotui-rs — iteration 12 report

**Status: RECONSTRUCTED (TODO)**  
**Date:** 2026-09-27 (commit date; see `git show 2c33b2a`)  
**Project id:** `nekotui-rs`  
**Commit:** `2c33b2a` — `feat(zapret): build the container exit, and make it the raw tier's main path`

> **TODO — reconstruct from commits and documents.** The `docs/iteration_reports` series stops at 11;
> iterations 12 and 13 landed across the zip → git transition and their reports were never written.
> Everything below is recovered from the commit, `CHANGELOG.md` (`## Unreleased — iteration 12`) and the
> ADRs the commit names. It is a skeleton with the load-bearing facts, not the report iteration 12 would
> have carried.

## 1. What the iteration did

- **Built the zapret container exit** (`neko-runtime::zapret::exit` + `carrier`, handbook §3–§5,
  `docs/architecture/zapret-ctr-checklist.md`). The host half renders a strategy into exactly what the
  container mounts — `argv.txt` (one token per line, `--qnum` first), `rule.nft`
  (`capture::ruleset`), `singbox.json` (DoT resolver) and the materialised assets — and `exit_target()`
  is spelled out as `NfqwsArgv` rather than derived, because on macOS `CompileTarget::host()` is a
  `zapretd` document a Linux container can run nothing from.
- **Made the container the raw tier's main path and demoted the per-platform engines to a labelled
  deprecated fallback.** `ZapretService::enable` resolves the exit first (`enable_exit` → `exit_up`) and
  only falls back to the host engine when the container tier cannot serve; the reason travels in
  `ZapretEnableOutcome::placement` (`Exit { … }` / `HostEngine { engine, reason }`). ADR-0044, narrowing
  ADR-0041 decision 2.
- **`disable` tears down both placements**, and reads `UnsupportedEnvironment` from the exit half as
  success: "there is no container runtime" is the proof that there are no exits, not a failure to stop
  them.
- **Moved the exit lifecycle out of the build tier into the product.** `just` recipes and
  `scripts/zapret-ctr.sh` now build the *ecosystem* only (runtime, image, corpus);
  `nekotui zapret exit up|down|status` owns the exit over `neko-runtime::zapret::carrier` — a thin
  adapter across the runtime's own CLI, because Р8 says there is no host↔container protocol. The
  `just` recipes lost `zapret-ctr-up`/`zapret-ctr-down` and gained three thin wrappers that fill in
  `NEKOTUI_HOME`.
- **Marked the deprecated code in the code, not only in the docs**: `host`, `capabilities`, `engines`,
  `supervisor` and `capture` carry `Deprecated (ADR-0044)` headers, and the runtime module table marks
  `exit`/`carrier` as the main path. Nothing was deleted.

## 2. Decisions the iteration records

- **ADR-0041** — the zapret engine is a Linux container exit (netns is the scope; teardown is free).
- **ADR-0042** — zapret exits are AUX-only, plural, and protocol-free.
- **ADR-0044** — the container exit is the raw tier's main path; the per-platform engines are the
  deprecated fallback (supersedes ADR-0041 decision 2's placement).

## 3. Still open after this iteration (carried into 13–14)

- Binding an AUX slot to an exit (the plan's Ф5) — an exit is still not a stored server row.
- `zapret_plane_held()` is still true while an exit runs, so TUN is still refused (handbook §7.4).
- Handbook §7.2's fork over `stop_runtime` and the containers is undecided.

## 4. TODO

- [ ] Reconstruct the full report from `git show 2c33b2a`, `CHANGELOG.md` `## Unreleased — iteration 12`
      and ADR-0041/0042/0044.
- [ ] Recover the iteration's verification numbers (workspace tests and `scripts/verify-static.py` at
      that commit) rather than leaving them unwritten.
