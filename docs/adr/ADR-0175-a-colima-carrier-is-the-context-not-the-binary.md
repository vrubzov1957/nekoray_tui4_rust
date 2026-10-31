# ADR-0175: A Colima carrier is the context the CLI knows, not the `colima` binary on `PATH`

- Status: Accepted
- Date: 2026-10-31
- Scope: iteration 66, item 2 — the restore that reported `docker ps failed` after a reboot
- Amends: **ADR-0150**'s carrier-detection rule in one place. The rule that the product never runs a
  `docker context` subcommand stands unchanged; what changes is how the Colima context is recognised.

## Context

The reader restarted the Mac, the product was running as a service daemon, and `f` (restore snapshot)
reported:

```
docker ps failed
snapshot restored in part: 4 connections and 0 zapret raised; skipped: zapret general EXP 1.10.0 game filter [zapretgui]
```

The container was healthy in a terminal — the carrier is Colima — so the daemon could not see what a
shell could.

`Carrier::detect_with` on macOS prefers the Colima carrier, and `colima_carrier` began with
`find_program(COLIMA_PROGRAM)?`. That lookup searches `PATH` and the absolute runtime directories,
which exist precisely because **a launchd agent has no login `PATH`**
(`PATH=/usr/bin:/bin:/usr/sbin:/sbin`). The `colima` binary usually lives in a Homebrew prefix and is
not in that list, so detection returned `None`, fell through to the `docker` on `PATH`, contacted
whatever context the CLI had active, and reported that nothing answered. `restore_facts` then set
`container_runtime: false`, and `plan_restore` skipped every exit with `ContainerMissing` — the reader's
line, with no command to run.

The requirement was also wrong in principle. Using a registered context needs the **docker CLI**, not
the program that registered it: `docker --context colima …` resolves the endpoint from the CLI's own
configuration. Only *starting* the VM needs `colima` and `limactl`, which is
[`Carrier::ensure_daemon`]'s job and a different question.

## Decision

**The Colima carrier is recognised by a registered context, read from the CLI's configuration; the
`colima` binary is not part of the answer.**

1. `colima_context_registered()` resolves the docker configuration directory (`DOCKER_CONFIG`, else
   `$HOME/.docker`) and looks for a context whose `meta.json` declares `Name: colima`
   (`colima_context_registered_in`, `docker_context_name`).
2. The configuration is **read**, never asked about: `ADR-0150` forbids running a `docker context`
   subcommand, and `verify-static.py` enforces it. A subcommand would also mutate or depend on the
   user's global docker configuration, which a detection pass must not.
3. A registered context with a **stopped** VM is still the carrier. Starting it is `ensure_daemon`'s
   bounded repair, and reporting it as "no runtime" would tell the reader to install what they have.
4. `ensure_daemon` still requires `colima` and `limactl`, unchanged: repairing a VM is a different
   question from naming its carrier, and only the second one has to work from a bare `PATH`.

## Consequences

- After a reboot, a daemon with a minimal environment finds the context and can talk to Colima; the
  restore raises the exits instead of skipping them.
- A machine without Colima has no such context, so detection falls through to the CLI's own context
  exactly as before — the change cannot invent a carrier.
- A machine with Colima and a **stopped** VM now reports "the daemon is not answering" (or repairs it,
  where `ensure_daemon` is called) instead of "no container runtime", which is the honest state and
  names `colima start`.
- `docker_context_name` is a one-field reader rather than a JSON parser: the file is not ours, a full
  parse would add a dependency for one string, and a document without the field must answer `None`
  rather than panic. Tests cover the two spellings and the missing field, plus the directory rule.
- `verify-static.py`'s two carrier guards stay green: no `context` subcommand, and
  `NEKOTUI_CTR_RUNTIME` is still read in one place.

## Alternatives rejected

- **Require the `colima` binary but search more directories.** Guessing at every prefix a user might
  install into is how the list was already wrong; the context is the fact, and the CLI owns it.
- **Probe `docker --context colima info`.** It answers "context registered **and** daemon up" in one
  spawn, but then a stopped VM is indistinguishable from no Colima at all — and the repair path never
  runs on the machine that needs it.
- **Run `docker context ls` / `inspect`.** Forbidden by `ADR-0150`, and rightly: asking a question must
  not touch the user's global docker configuration.
- **Fall back to the CLI's active context and hope it is Colima.** That is the behaviour that made a
  running exit invisible in the first place (`ADR-0150`'s own report).
