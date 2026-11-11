# ADR-0192 — a repeated `--dpi-desync` replaces, because the engine assigns

**Status:** Accepted (iteration 70).
**Date:** 2026-11-11
**Related:** `ADR-0191`, `ADR-0193`, `docs/zapret-z1-to-z2-adaptation.md` §4.2,
`docs/working/nekotui-rs-iteration-70-working.md`.

---

## Context

`neko-import`'s `parse_modes` **appended** every `--dpi-desync` value it saw to `ProfileFlags::modes`.
The engine does not append:

```c
case IDX_DPI_DESYNC:
{
    ...
    dp->desync_mode0 = desync_mode_from_string(mode);
    ...
    dp->desync_mode  = desync_mode_from_string(mode);
    dp->desync_mode2 = desync_mode_from_string(mode2);
```

— `nfq/nfqws.c:2594-2615`. Three slots, assigned on every occurrence. A second flag **replaces** the
first; a fourth token is fatal (`invalid desync combo`).

So a profile that spells the flag twice has exactly one effective value — the last one — and our
converter produced a two-stage combination the source never had. Measured on
`original_bolvan_v2_badsum_test`: the source's own argv runs `multisplit`, ours ran
`multidisorder,multisplit`, and the engine refused it with

```
invalid desync combo : multidisorder+multisplit
```

## Decision

**1. `parse_modes` assigns `profile.modes` instead of extending it.**

The importer reproduces what the engine would do with the **source** argv, not what the source's flags
look like they mean. Where the two disagree, the engine wins — it is the thing that runs.

**2. `none` is refused, not skipped.**

`desync_mode_from_string` (`nfq/desync.c:187-225`) has no `none` arm and returns `DESYNC_INVALID`, which
`nfqws` turns into `invalid dpi-desync mode` + `exit_clean(1)` (`nfq/nfqws.c:2611`). The old code
skipped the token, which meant `--dpi-desync=fake --dpi-desync=none` shipped `fake` — a desync the
source had explicitly switched off, in a strategy the source could not start at all. Refusing is the
honest outcome, and the diagnostic cites `desync_mode_from_string` so the next reader can check it.

**3. A value that names no mode is refused for the same reason.**

`--dpi-desync=` and `--dpi-desync=none` both leave the engine with `DESYNC_INVALID` and no strategy.
`ConvertError::BadValue` names the flag and the line.

## Consequences

* The row compiles to one mode list the engine accepts, and it is the source's own.
* Knobs that belonged to the discarded mode are no longer claimed by any op, so they surface through
  `unconsumed_knobs` — passed through and reported, which is what the engine does with them.
* A source that ends a profile with `--dpi-desync=none` is now a conversion error rather than a silently
  different strategy. Nothing in the shipped corpus does this (0 of 149 profile fixtures, 0 of 22 `.bat`
  fixtures, 0 of 186 exported bundles), so no catalog row changes verdict because of it.
* The test that asserted "`none` produces one op" was encoding the old behaviour and is replaced by one
  that asserts the refusal and names the reason.

## Alternatives rejected

* **Keep appending and let the engine refuse at runtime.** That is the defect: a strategy that reaches
  the catalog as `unusable` and looks like a broken preset.
* **Append but cap at three tokens.** Still produces a combination the source did not have; the engine's
  three slots are not a list of three modes, they are `zero-stage, first-stage, second-stage`.
* **Skip `none` but warn.** A warning on a strategy that runs the wrong desync is not enough — the
  catalogue's job is to hold strategies that do what they say.
