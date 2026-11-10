# ADR-0184 — the version number counts finished iterations

**Status:** Accepted (iteration 68), temporary by its own terms.
**Date:** 2026-11-10
**Related:** `docs/release.md` (the release workflow takes the version as an input), `ADR-0183`
(the same iteration's carrier fix), `CHANGELOG.md`.

---

## Context

The workspace sat at `0.1.2` for sixty-five iterations. The number is not decorative: it is what a
built binary reports about itself, and it was the only thing on a running machine that could not say
which iteration produced it. A developer running `nekotui --version` after a rebuild, or reading the
daemon's own startup line, got `0.1.2` whether the tree was iteration 3 or iteration 68.

The maintainer asked for the version to follow the iteration: `v0.1.68` for iteration 68, as a
*last* version while the project is still counted in iterations ("последняя версия будет итераций").
Two constraints came with it, and both matter more than the number itself:

- **One place.** The number must be written once and reach every binary through the build, not be
  copied into installers, scripts or manifests where it can drift.
- **Do not touch what is not the version.** Test fixtures and test-only scripts spell arbitrary
  version strings on purpose; rewriting them would turn a mechanism test into an assertion about
  today's value.

## Decision

1. **`[workspace.package] version` in the root `Cargo.toml` is the single source.** Every member
   declares `version.workspace = true`, and the three places that report a version to the outside
   world embed it at compile time through `env!("CARGO_PKG_VERSION")`: `bins/nekotui` (`--version`,
   the connection's `app_version`), `bins/nekotuid` (the service's `app_version`) and
   `crates/neko-domain/src/build_meta.rs`. No crate, packaging script, installer or CI job spells the
   number again — the release workflow already accepts it as an input (`-f version=…`) and checks it
   against the manifest.
2. **While the convention is in force, the version is `0.1.<iteration>`.** Major and minor stay at
   `0.1`; the patch component is the iteration that finished. Iteration 68 is `0.1.68`. Bumping is
   one edit plus a rebuild (`cargo` rewrites the member versions in `Cargo.lock` itself); nothing
   downstream is touched.
3. **`project.json`'s `workspaceVersion` mirrors the manifest in the same commit.** It is a record of
   what the tree is, not a second source of truth, and nothing reads it at build time.
4. **Test fixtures keep their own numbers.** `app_version: "0.1.2"` in the control, chain, LAN and
   layer slice tests, and the fake `v0.1.2` release that `scripts/test-install-sh.sh` builds, are
   deliberately left alone: they exercise "whatever the build reports is carried into the record and
   the release layout", so an arbitrary constant is the correct fixture. Changing them would make
   those tests assert the current version instead of the mechanism, and they would then need editing
   every iteration.
5. **Documents that quote `0.1.2` as a baseline are history.** The architecture handbooks and research
   notes describe the `nekotui.zip` workspace they were written from, and earlier iteration reports
   describe their own runs; they are not restated, and the release runbook's `v0.1.2` is an example
   of the *form*, not a pinned value.

## Consequences

- A build now identifies its iteration, which is what the maintainer needs when a bin from `dist/`
  is compared with a tree.
- Pre-1.0 semver loses its usual meaning for as long as this holds: a fix moves the third component
  by one iteration rather than by compatibility. That is accepted, and the ADR is marked temporary.
- External references to `0.1.2` (a downloaded installer, an old log) are stale by design. Reading a
  version out of a binary is the way to tell, not the file name of a release.
- **Return condition:** when the project stops counting iterations, the next real release supersedes
  this ADR and restarts the number from the released scheme; the single-source rule in decision 1
  stays either way.

## Alternatives considered

- **A build script that derives the version from `git describe`, the iteration report or a
  `VERSION` file.** More moving parts than the number is worth, and it would make a dirty tree
  ambiguous. The manifest is already inherited by every crate.
- **Updating every literal `0.1.2`, including tests and scripts.** Rejected by the maintainer's own
  constraint: it edits the auxiliary and test material to chase a number those places do not own.
- **Starting a real `0.2.0` line instead of `0.1.68`.** Loses the direct correspondence the
  maintainer asked for ("версия соответствует завершённой итерации") and implies a compatibility
  break there is no evidence for.
