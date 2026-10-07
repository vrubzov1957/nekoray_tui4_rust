# ADR-0091 — A z1 profile is read the way `nfqws` reads it, and a knob the engine tolerates is passed through, not refused

**Status:** Accepted
**Date:** 2026-10-07
**Introduced by:** iteration 31, finishing pass — the complete `ZapretGUI` z1 corpus is installed into
the container exit's catalog, and 14 of its 149 files were being rejected by rules the engine does not
have.
**Rules invoked:** §2.1 Z4 (a fact about the source is not a fact about our IR), §10.3 G8 (an
allowlist may not silently lose a record).

---

## Context

Iteration 31 vendored the complete ZapretGUI installer corpus: 149 `winws1` profiles, 107 `winws2`
profiles, 222 assets. `import-suppliers` walked the 149 z1 files **one process per file** and 22 were
refused. Measured on the maintainer's machine, the walk took minutes and read as a hang, and the 22
refusals meant those strategies simply did not exist in the catalog.

The refusals fell into five classes, and every one of them was a rule **this converter** had and the
engine does not:

| Class | Files | The converter's rule | What `nfqws` does |
|---|---:|---|---|
| wrapped value | 5 | "a line that is not a flag is an error" | `config_from_file` joins every line with a space and word-expands it, so a value written across lines is one argument list |
| value on its own line | 2 | same | same — `--wssize` + `1:6` is `--wssize 1:6` |
| single-dash long option | 1 | "a line that is not a flag is an error" | `getopt_long_only` accepts `-dpi-desync-fake-tls=` for `--dpi-desync-fake-tls=` |
| `--hostlist=<file>,<domains>` | 4 | one asset name, which then fails to resolve | opens the whole value as one file and **exits**, because a failed hostlist load is fatal |
| knob no op reads | 8 | refused as `UnconsumedKnob` (the "no silent loss" rule) | parses the whole profile before anything asks which op reads which knob, so the strategy runs |

Plus one missing capability rather than a rule: `Fooling::HopByHop2` (`nfqws`' `FOOL_HOPBYHOP2`, used
by `alt6_181.txt`/`alt6_182.txt` 20 times) was not in the IR.

## The finding

The "no silent loss" rule was read one notch too strictly. Its purpose is that a knob must not be
**dropped**; refusing the whole profile was a stronger action than the rule required, and it was
justified by the belief that the knobs were corpus defects. They are not: they are things the engine
accepts, so refusing them made the converter stricter than the only component that decides what runs.

The fourth row is the one case where the corpus really is wrong — `--hostlist=<file>,<domains>` cannot
work as written — and it is also the one case where the **engine's own spelling for the intent already
exists**: `--hostlist` for the file, `--hostlist-domains` for the list. Adapting is therefore a
translation, not a guess.

## Decision

**A z1 profile is read the way `nfqws` reads it, and a knob the engine tolerates is passed through to
the engine rather than refused.**

1. **`tokenize_profile` gains the engine's continuation rule.** A line that starts with neither `--`
   nor `-` continues the previous token's value: appended after `=` when the token already had one
   (`--ipset-exclude-ip=1.1.1.1,` + `1.0.0.1,` → one comma list, which `parse_ip_list` splits), or
   supplying the value when it did not (`--wssize` + `1:6` → `--wssize=1:6`). A line that starts with
   a single `-` is the same long option and is canonicalised to `--`. A continuation with no token to
   continue is still an error.
2. **`--hostlist=<file>,<domains>` is split.** The one path-shaped token (contains `/` or `\`, or ends
   in `.txt`/`.gz`/`.list`) becomes the hostlist asset; the rest become `--hostlist-domains`. When the
   shape does not apply — no comma, no path-shaped token, or more than one — the value is left exactly
   as written and the asset resolver reports it by name.
3. **`UnconsumedKnob` stops being an error.** A knob present but claimed by no op is emitted as the
   raw engine option it is, and the conversion carries a `ConvertWarningCode::UnconsumedKnob`
   warning naming it and the modes that do not read it. Nothing is dropped, and the emitted argv is
   identical to upstream's.
4. **`Fooling::HopByHop2` is added** to the IR, the serde table and the wire-spelling test.
5. **A corpus whose files have two authors imports in one batch.** `ZapretImportDefaults` gains
   `source_prefixes` (`--supplier-prefix PREFIX=SUPPLIER`), so `import-suppliers` makes one call over
   the whole directory instead of one per file. A single-strategy source refuses the flag rather than
   ignoring it.

## Measured result

- `import-suppliers`'s corpus walk: **149 of 149 convert, exit 0**, in one process — ~13 s on the
  maintainer's machine against minutes for 149 spawns.
- Suppliers are per file: the nine `original_bolvan*` rows are `[bolvan]`, the other 140 `[zapretgui]`.
- The compiled container argv was checked file by file for the five classes:
  `--ipset-exclude-ip=1.1.1.1,1.0.0.1,212.109.195.93,83.220.169.155,141.105.71.21`,
  `--wssize=1:6`, `--hostlist=discord-updates.txt` beside
  `--hostlist-domains=stable.dl2.discordapp.net,animego.online,...`,
  `--dpi-desync-fooling=badseq,hopbyhop2`, and `--dpi-desync-fooling=badseq` passed through where
  `--dpi-desync=syndata` does not read it.
- Guard tests: `neko-import`'s `the_whole_installer_corpus_converts` (all 149), `neko-control`'s
  `a_corpus_of_two_authors_imports_in_one_batch` (149 rows, per-file supplier), plus unit tests for the
  continuation rule, the hostlist split and the passthrough.

## Alternatives considered

**Leave the refusals and report the 22 as "unsupported".** This is what the iteration-31 report
originally said, and it is honest about the converter but false about the engine: all 22 run. A user
reading the catalog sees a strategy missing and no way to know it was available.

**Keep `UnconsumedKnob` as an error and fix only the reader.** Rejected: the reader fixes cover 7 of the
22, and the remaining 15 are exactly the class where the converter was stricter than the engine.

**Silently drop the unclaimed knob.** Rejected — that is the failure the rule exists to prevent, and it
is the one alternative that could make a strategy *behave* differently from its source.

**Reorganise the corpus into per-supplier directories at vendor time** instead of adding
`--supplier-prefix`. Rejected: the raw corpus is a faithful copy of the installer's flat
`presets/winws1_builtin/` tree, and the working doc's rule is that a directory *is* a supplier.
Rewriting the tree to encode a naming convention would make the vendored copy no longer a copy.

## Consequences

- **A profile that runs is a profile that installs.** The compatibility report is now "0 of 149
  rejected"; a regeneration that changes that number fails a test rather than appearing in a log.
- **Warnings carry the old signal.** A profile whose knob nothing reads still says so — as a
  `unconsumed_knob` warning rather than as a refusal. The batch printer does not print per-file
  warnings; the outcome carries them, so a caller that wants them can read them.
- **The `--supplier-prefix` rule is a prefix match on the file name**, so it is a convention rather
  than data. ADR-0090's finding stands: making the supplier provenance data is still the prerequisite
  for banding the catalog by supplier, and this does not do it.
- **The iteration-31 measurement gate is unchanged.** All 149 rows are imported, testable catalog
  entries; none is promoted to a shipped or default strategy, and ADR-0089's per-service tunnel sweep
  is still what decides that.
