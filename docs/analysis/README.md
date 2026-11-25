# Structural analysis of nekotui-rs

This directory preserves the analysis that iteration 100 was planned from. It is an **input
document**, not a decision: where it and an ADR disagree, the ADR wins.

| File | What it is |
|---|---|
| `nekotui-rs-structure-and-refactoring-ru-it98.md` | The full analysis (Russian, as the maintainer wrote it): measurements, diagnosis, target structure, stages 0–6, file-split maps and risks. Written at commit `f80924b`. |
| `structure-metrics-baseline.md` | `/tmp`-generated baseline table (`scripts/rs_metrics.py` equivalent) used for the before/after comparison in the iteration 100 report. |

The analysis also referenced `filemaps/*.md` — 17 AST maps produced by an external `rust-file-map`
tool that is not part of this repository. They were used for the exact method ranges during the
split and are not reproduced here; the ranges that mattered are quoted in the working documents
(`docs/working/nekotui-rs-iteration-100-working.md`) and in the analysis itself (§5, §6).

The scripts the analysis proposed are part of the repository now:

| Script | Purpose |
|---|---|
| `scripts/rs_metrics.py` | production/test line counts and the largest files |
| `scripts/check_structure.py` | the structural gate (`just structure`) |
| `scripts/extract_test_modules.py` | behaviour-neutral extraction of inline `#[cfg(test)] mod` blocks |

Status of the plan: stages **0, 1, 2a, 2d and 5** were done in iteration 100 (`ADR-0254`,
`ADR-0255`, `docs/iteration_reports/nekotui-rs-iteration-100-report.md`); stages 2b, 2c, 2e, 2f, 3,
4 and 6 are still open, with the recommended order in the report.
