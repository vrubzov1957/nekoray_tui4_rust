# ADR-0032: A strategy group is filled by batch import, and the layer that owns paths supplies upstream's defaults

Status: Accepted
Date: 2026-09-27

## Context

ADR-0031 named four links missing between the zapret catalog and a user: a catalog reader, `neko-control`
apply/stop, `neko-api` routes, and the header control. Building them exposed a fifth that the list did
not contain, because it is not a link in a chain but a property of the *data*: **a freshly-unpacked
upstream release cannot be imported at all.**

The evidence, measured rather than reasoned:

* Every one of the 22 strategies in the pinned Flowseal `1.10.3` corpus references
  `list-general-user.txt`, `list-exclude-user.txt` and `ipset-exclude-user.txt`.
* The upstream release does **not** ship them. `service.bat`'s `load_user_lists` creates them when the
  service first starts, because they hold the lists the *user* is meant to edit.
* The importer refuses a `.bat` whose referenced asset it cannot resolve — deliberately, so that a
  missing list is reported by name rather than silently dropped (handbook §14.1).

So the first import of the shipped corpus failed **22 times for the same three names**, and produced
nothing. That is not a bug in any component; it is a gap between what the release contains and what the
converter requires, and someone has to close it. `neko-import`'s own test support already closes it for
tests (`golden_assets` inserts the three names as empty blobs), which is evidence the gap was known and
that no product-side answer had been chosen.

Two smaller questions arrived with it, and all three are the same question: **which layer is allowed to
know about the user's filesystem layout, and what may it do about it?**

## Decision 1 — the control layer supplies upstream's defaults; the importer stays strict

`neko_control::ZapretService` materialises the three list files before it converts anything, into
`AppPaths::zapret_user_lists_dir()` (`<catalog>/user-lists/`), and appends that directory to the asset
search path.

The alternative — teaching the importer to treat an unresolved `*-user.txt` as empty — was rejected.
`neko-import` is a pure `bytes -> IR` transform with no `AppPaths` and no filesystem policy, and an
importer that invents asset bytes for *some* missing names would be one rule away from inventing them
for all of them, which is exactly the silent loss §14.1 refuses. The control layer owns paths, owns the
catalog directory, and is the layer §14.1 already assigns to "the control layer" — the files belong
there.

Four properties make the substitution honest rather than a fabrication:

* **The names are upstream's, and so is the moment.** `service.bat load_user_lists` creates the same
  three files at service start. This is the same behaviour at the same point in the pipeline, not an
  invention of ours.
* **They are created empty.** Upstream seeds them with placeholder text (`203.0.113.113/32`, a
  `# Never leave this file empty` comment and `domain.example.abc`), but the content is the user's to
  choose and an empty list is the least presumptuous default. This also matches
  `neko-import`'s `golden_assets`, so the product and the golden tests agree on the bytes.
* **They are never overwritten.** An existing file — the user's own edit — is left alone.
* **They are announced.** The import reports how many it created and where, so a user who finds three
  files they did not create learns it from the import that made them. Silence here would be the failure
  mode the whole module is written to avoid.

The names live in `neko_import::zapret::USER_LIST_NAMES`, public, so the golden tests and the product
cannot drift about which three files are meant.

### Why `--assets` appends rather than prepends

`nekotui zapret import --assets DIR` extends the search path, and the extra directory is searched
**after** the `.bat`'s own directory and its `lists/` and `bin/` subdirectories, and after nothing else.
A caller-supplied directory is a fallback for assets the source's own neighbourhood does not hold;
letting it win would let a stale copy shadow the one that shipped beside the script. The seeded user
lists are appended last of all, so a user's own `lists/list-general-user.txt` beats our default.

This is what makes the committed fixture corpus importable offline. The corpus keeps scripts and
payloads apart on purpose — `fixtures/zapret/bat/` and `fixtures/zapret/assets/` — so that one copy of
each payload serves every strategy that names it, and no search path derived from the script's location
can find them. A real upstream checkout needs no `--assets` at all, because it ships `lists/` and `bin/`
beside the scripts; the flag exists for the corpus and for a user whose unzip landed somewhere unusual.

## Decision 2 — a directory is imported as a batch, and a partial batch is a failure

`nekotui zapret import DIR` imports every `.bat` in the directory into one group, in sorted order, and
reports per file. One file that cannot be converted is recorded and the batch continues; the command
exits **non-zero** if any file failed.

Both halves are deliberate. Continuing is right because the corpus is 22 scripts of varying vintage and
a user importing the folder wants the ones that work plus a list of the ones that do not, rather than
nothing. Exiting non-zero is right for the same reason a failed probe is: a script that imports a folder
and checks the status must not read a half-done job as done. The `0 imported, 0 failed` case is an error
rather than an empty success, because it reads like the import worked.

The batch is one `ZapretImportRequest` per file through the same `import` a single file takes. A batch
that converted by some other route would be a second converter to keep in agreement with the first, and
that is the failure this module's doc comment already names for the TUI/HTTP/CLI split.

`--name` is **refused** for a directory rather than ignored: silently dropping it would import 22
strategies under names the caller did not choose and never say so.

## Decision 3 — the probe rate-limit is persisted, and the tester owns it

Handbook §9.4 requires a minimum interval between probes of the same strategy. A TUI holds that in
memory for free; a one-shot command does not, and `nekotui zapret test` is exactly the shape that would
probe every time it was called.

`ZapretStrategySummary` therefore gained `last_test_at_ms`, additive and present exactly when
`last_test` is, and `ZapretService::test` seeds the tester from the row before it probes. The column is
the only place the observation *time* survives a process boundary, which is why the timestamp is a
separate field rather than being inferred: an observation without a time cannot enforce an interval.

The tester owns the window, not the service. A service that decided when to probe would be a second
place the rule lives, and the two would eventually disagree about a strategy probed by both a CLI and a
running TUI.

`--refresh` bypasses the window explicitly. It does not clear the row — the row is the record of what
was observed, and a refresh adds a newer observation rather than erasing the older one.

## Decision 4 — capture is reported, never switched

There is no separate capture toggle on any platform, and `ZapretCaptureReport` exists to say so rather
than to offer one. On macOS `zapretd` loads its own pf anchor and reads from a divert socket; on Linux
the engine's supervisor installs the nftables rule as part of `start` and deletes it on every stop; on
Windows `winws.exe` opens the WinDivert driver with the strategy's window.

A second switch would have to be kept in sync with the first, and every state it could be in that the
engine is not is a lie the UI tells. The report names the mechanism, who owns it, where it lives and
whether it is active — which is what a UI needs in order to be honest about capture — and
`separate_switch: false` is asserted by a test, so that adding a toggle means deleting that test.

This extends ADR-0031 decision 2's reasoning (one mechanism beats two that are each locally
justifiable) from delivery to control.

## Decision 5 — the CLI is the delivery vehicle for this slice, and the TUI follows

The TUI surface in §15 is not built here. `nekotui zapret …` gives the same `ZapretService` calls a UI
will make, so the slice is testable **now** without spending the header-control and `neko-api` work
first — and testable on a real machine, which is the thing this slice exists to make possible.

What that defers is recorded rather than implied: `neko-api` has no `/v1/zapret/*` routes, the header
control does not exist, and the TUI cannot yet reach the raw tier. Both are `remaining` in
`project.json`.

The consequence worth stating: **`enable` on macOS installs a system launchd job.** A CLI that does
that behind one authorization prompt is a smaller thing to get wrong than a TUI button that does it,
and the runbook (`docs/zapret-dev-runbook.md`) is where that boundary is written down.

## Consequences

* A freshly-unpacked upstream release imports out of the box, which it did not before, and the corpus
  test asserts all 22 strategies convert rather than "at least one".
* `nekotui zapret import` grows two flags and a directory mode; the service grows
  `import_directory`, `ZapretImportDefaults` and `ZapretBatchOutcome`.
* `ZapretStrategySummary` gains a field, so every literal in the workspace had to name it. That is the
  intended cost of an additive field on a widely-constructed type.
* The owner-lock failure in the CLI is no longer attributed to "another runtime" unless it *is* one; a
  probe that cannot run says so instead.
* `AppPaths` gains `zapret_user_lists_dir()`, and `neko-import` gains a public constant. Neither is
  used by the runtime, so the engine path is unaffected.

## References

* Handbook §9.4 (probe set and rate-limit), §14.1 (the control layer), §14.3 / §20.1 (the catalog
  directory), §15 (the TUI surface, deferred).
* `docs/architecture/zapret-bootstrap-z5.md` §8 — the slice record and its evidence.
* `docs/zapret-dev-runbook.md` — the procedure these decisions exist to make runnable.
* ADR-0028 (engine acquisition), ADR-0029 (the macOS daemon), ADR-0030 (the TUN exclusion),
  ADR-0031 (delivery and the header control).
