# ADR-0038: One environment axis, named in every recipe, and the engine arrives with its strategies

Status: Accepted
Date: 2026-09-28

Extends: ADR-0031 (the engine is fetched, never redistributed — reaffirmed in decision 2, and its
decision 3 is why decision 4 exists)

## Context

The raw tier's developer recipes grew one at a time, each named for what it did rather than for which
environment it acted on. By iteration 12 the surface read like this:

| recipe | what it actually acts on |
|---|---|
| `zapret-engines` | `target/nekotui-tools/bin` (dev) |
| `zapret-engines-package` | the same, **plus** a copy into `dist/<platform>/bin` |
| `zapret-import` / `zapret-import-package` | dev home / the packaged home |
| `zapret-status` / `zapret-status-package` | dev home / the packaged home |
| `zapret-list`, `-enable`, `-stop`, `-test`, `-capture` | dev home, with no packaged counterpart at all |
| `zapret-setup`, `-dev`, `-e2e`, `-teardown` | a mixture |

Two defects followed, and both were reported from a real session rather than found by review.

1. **The axis had no name.** `-package` read as "the same thing, plus a copy" rather than as "this
   acts on a different environment", five recipes had no packaged counterpart and no marker, and the
   dev/packaged distinction was expressed **twice** — as a trailing suffix *and* as the
   `NEKOTUI_ZAPRET_*` overrides being set or cleared per recipe. A reader could not tell from a name
   which home a command would write, and two mechanisms for one distinction is how a person ends up
   in the wrong environment without noticing.
2. **`run-package` was a dead end.** It launched the bundle; when the raw tier had not been staged,
   the application reported the engine as unavailable and nothing in that failure named the command
   that fixes it. The recipe that did (`zapret-engines-package`) was named for what it did to the
   repository, not for the environment it prepared, so it was not findable from the symptom.

There was also a smaller friction the same session exposed: reaching a usable packaged raw tier took
three commands (`package`, then stage the engine, then import the corpus), when the corpus is already
committed in `fixtures/zapret` and an engine with an empty catalog only looks broken.

Nothing here was an architectural defect. The separation between the VPN half and the zapret half was
already right, and for reasons that do not depend on taste — see decision 4.

## Decision 1 — every environment-scoped recipe names its environment as its second segment

`zapret-dev-*` acts on the developer's disposable sandbox: `target/dev-home`, plus the
`target/nekotui-tools/bin` engine overrides in `zapret_env`. `zapret-pkg-*` acts on the staged release
bundle `dist/<platform>`, through `scripts/run-package.sh`, which clears those overrides so the engine
resolves from `<bundle>/bin/` and the state lives in the platform's own application directory.

Every `zapret-pkg-*` recipe routes through that one script on purpose: it is the single definition of
"a packaged run", so the recipes that prepare a bundle and the launcher that starts it cannot drift
about which home counts.

Recipes that are **not** environment-scoped keep their existing names, and this is a rule rather than
an oversight: `test-zapret` and `test-zapret-golden` are repository-level (they belong to the `test-*`
family), `zapret-check` is an upstream-pin check, and `run-package` runs the bundle without preparing
anything inside it.

The consequence is that the axis is legible without documentation: `just --list | grep zapret-dev`
and `grep zapret-pkg` each print a complete surface.

## Decision 2 — `just package` never stages the engine, and one command completes a bundle

`just package` stays engine-free. Three reasons, and the first two are the ones that decide it:

* `just package` is the documented local preflight of the release, and a bundle that carries a
  raw-tier engine **cannot be archived** — `scripts/archive-release.py` refuses it by design, because
  the engine is fetched at install time and never redistributed (ADR-0031). Making the default
  packaging path produce an unarchivable bundle is a footgun, and it would also make the guard's own
  remedy text false.
* The bundle's contents would depend on whether the developer happened to have run
  `zapret-dev-engines` earlier. Implicit local state deciding what an artifact contains is the
  opposite of this project's style, and it is invisible in a diff.
* The release workflow calls `xtask package --target` directly and never fetches the engine, so CI is
  engine-free either way — this decision keeps the local path honest rather than merely keeping CI
  green.

So `just zapret-pkg-setup` is the single command that takes a fresh bundle to a usable raw tier. It
fetches this host's engine if it is absent, copies it into `dist/<platform>/bin/`, imports the
committed corpus into the packaged application directory, and reports what the product makes of the
result. Its two halves — `zapret-pkg-engines` and `zapret-pkg-import` — stay available alone for
re-running one of them, and `zapret-dev-setup` is the same shape on the dev side.

**The strategies arrive with the engine deliberately.** They are already on disk in
`fixtures/zapret`; an engine that resolves but has an empty catalog reads as a broken raw tier in the
TUI even though nothing is wrong; and a third command to reach a usable state would be ceremony
rather than a choice. This does not weaken the separation of decision 4: the *engine* is still fetched
from upstream by an explicit opt-in step, and the *corpus* was always local.

## Decision 3 — the launcher names the fix instead of dead-ending

`scripts/run-package.sh` (and its PowerShell twin) checks the bundle for this host's raw-tier engine
and, when it is absent, prints one line naming `just zapret-pkg-setup`. It is a signpost, not a
requirement: the bundle is complete without the engine, the VPN half is unaffected, `z` reports the
engine as absent rather than as broken, and the check reads the bundle and nothing else — no network,
no privilege, no runtime.

The same reasoning was applied to the message a dev build prints when the engine is missing
(`ZapretEngineResolver`), which now names the entry point rather than the primitive.

## Decision 4 — the three layers stay separated, and only one of them is a preference

The question this ADR was written to answer was whether the zapret half should be installed by a
script or recipe at all, so that a VPN-only user never initialises it. It already is, in three
layers, each separated for a *different* reason:

| layer | what | when it initialises | why that trigger |
|---|---|---|---|
| **bytes** | `zapretd` / `nfqws` / `winws.exe` + WinDivert | explicit opt-in: `install-zapret.sh`/`.ps1` in a release, `zapret-dev-setup` in a checkout | licensing: `bol-van/zapret` ships **no licence file**, so the MIT grant we rely on is asserted by the redistribution notices and the bytes must come from the copyright holder. One delivery mechanism on all three platforms beats two locally-justifiable ones (ADR-0031) |
| **system integration** | launchd LaunchDaemons (macOS), the nftables rule (Linux), WinDivert's driver (Windows) | the first `Enable`, via the product's own `ensure_daemon` | forced: upstream's daemon loads its active strategy *before* it binds the control socket, so a job installed earlier is a job that cannot come up, and launchd would restart-loop it with no socket to talk to (ADR-0031 decision 3). It is also privileged, so installing it before the user has chosen a strategy spends an authorization for nothing |
| **runtime** | the daemon or engine child, and the TUI's `z` control | the user asking for it | it is the thing the user asked for |

The platform asymmetry is worth stating: **only macOS persists anything.** On Linux and Windows the
engine is a child of the process that started it, so "do not initialise zapret for a VPN-only user" is
automatic; on macOS it needs the explicit `stop`/teardown path, which removes the jobs as well as the
datapath. A VPN-only user gets no engine byte, no rule, no job and no privilege prompt on any of the
three.

**The daemon is therefore still never installed by a script**, and this is a rejection rather than a
deferral: an installer could only duplicate `job_install_steps()` in shell — a second source of truth
for a privileged operation — and it would have to write a strategy document it does not have. The
product already exposes the right thing in the right place, as the TUI's *Install service* action,
which is reachable only after a strategy exists.

## Consequences

* The four defects above are fixed at their cause: the axis is in the name, the packaged flow is one
  command, and the launcher names the fix.
* Historical records keep the names they were written with. `CHANGELOG.md` and `project.json`'s
  `done[]` entries are a log of what was done at the time, so they are not retroactively renamed;
  current-state fields (`project.json`'s `commands`, this ADR, the runbook and `docs/release.md`) are.
* `docs/architecture/zaprs-implementation-foundation-handbook-v1.md` and `zaprs-terrain-map-v1.md`
  are the normative plan and its landmarks map, and they are **not** rewritten: their forward-looking
  references to `just zapret-engines` and to a `zapret-engines: sing-box xray` aggregate are
  superseded by decision 1 when those items are implemented.
* `just --list` shows the *last* line of each recipe's comment block, so the zapret comments end with
  a detail line rather than the summary. That is the file's pre-existing convention, kept for
  consistency rather than fixed here.
* The naming convention is now a rule a new recipe can violate silently. Nothing enforces it: a
  static check would have to enumerate the environment-scoped set, and the set is exactly what
  changes when a recipe is added. The rule is recorded here and in the justfile's own header comment
  instead.

## References

* `docs/zapret-dev-runbook.md` — the procedure, and § *Which environment a recipe acts on*.
* `docs/release.md` — the packaged flow as a user meets it.
* ADR-0028 (how the engine is acquired), ADR-0031 (where it may end up, and why the daemon installs
  itself), ADR-0033 (the placement and teardown contract).
