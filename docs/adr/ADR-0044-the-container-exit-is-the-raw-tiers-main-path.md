# ADR-0044: The container exit is the raw tier's main path, and the per-platform engines are deprecated

Status: Accepted
Date: 2026-09-28

Extends: ADR-0041 (the engine is a Linux container exit) — that ADR decided *where* the engine lives and
*what* the scope is, and left the per-platform engines "demoted, not deleted". This ADR makes the demotion
**operational**: it moves the main path onto the exit and names the native path deprecated in code.

Narrows: ADR-0041 decision 2, which said the native paths "keep working" without saying what "working"
means once the container is primary. It means: reachable, and never preferred.

## Context

ADR-0041 and ADR-0042 settled the architecture. Then a user on a machine where the **whole container
ecosystem was already built** — `just zapret-ctr-setup` had run, the image existed, the carrier answered —
pressed `z` and was told:

```
the zapretd raw-tier engine is unavailable
zapretd is not installed at …/dist/darwin-arm64/bin/zapretd; fetch it with `just zapret-dev-setup`
or point NEKOTUI_ZAPRET_ZAPRETD at a binary
```

Nothing was broken. The message was simply about the wrong placement: `enable` resolved the **host** engine
(`CompileTarget::host()` → `zapretd` on macOS, `nfqws` on Linux, `winws` on Windows) and failed when that
binary was absent, even though the container tier — the direction the project had just chosen — was ready to
serve the same strategy. The user's instruction was explicit: *"we are abandoning the zapretd daemon
(`zapret-for-mac`); don't delete the complex things that are tied to it, but untie all of it from the main
path and mark it deprecated."*

A message fix was attempted first, and it was not enough. Rewriting the error to lead with the container's
advice still returned an **error**, so the raw tier still did not come up on a machine that could run it.
The defect was in the control flow, not the wording.

## Decision 1 — `enable` drives the container exit, and the host engine is the fallback

`ZapretService::enable` now starts (or re-points) a **container exit**, and reaches the host engine only
when the container tier cannot serve at all:

```text
enable(selector)
  -> enable_exit(selector)              // main path: exit_up -> container, per ADR-0041/0042
  -> on failure: enable_host_engine(selector, exit_error)   // DEPRECATED, reason carried forward
```

Two properties follow, and both are the point:

* **The strategy is compiled for the container's engine**, `exit_target()` → `NfqwsArgv`, on *every*
  platform. On macOS that is a change of target: the host path would have produced a `zapretd` TOML
  document, so a strategy only the Darwin daemon could express is now refused on the main path. This is the
  ADR-0041 consequence that "the `PlatformMask` divergence stops being load-bearing", made real.
* **The host needs no engine.** No `zapretd`, no `nfqws`, no `winws`, no launchd job, no `pf` anchor, no
  `nfnetlink_queue` on the host. The only prerequisite is a container runtime, and the failure when it is
  missing is the ecosystem tier's own advice rather than a missing binary.

## Decision 2 — the fallback exists, and it is not silent

The host engine is still tried when the container tier fails, so that **a machine without a container
runtime keeps a working product** (ADR-0041 decision 2). Two rules make the fallback honest rather than a
convenience:

* **The reason travels.** `ZapretEnableOutcome::placement` is either
  `Exit { container, endpoint, strategy }` or `HostEngine { engine, reason }`, and the CLI prints which one
  took the strategy. A user on the deprecated path is told they are on it and told what would move them off.
* **Both failures are reported when both fail.** That is the only case in which a raw-tier error reaches a
  user now, so the detail carries the container's failure *and* the host engine's. The message stays the
  host engine's (the terminal failure) and its `ErrorCode` is unchanged, because `ZapretEngineUnavailable`
  is what the rest of the tree reads to mean "no engine is available here" — and in this case none is.

Rejected: **failing outright when the container tier is unavailable.** It is the cleaner story and it
contradicts ADR-0041 decision 2, which preserves the native paths precisely so that a container runtime is
not a hard prerequisite. Rejected too: **falling back silently.** A user who cannot tell which placement is
running cannot tell which one to maintain.

## Decision 3 — "deprecated" means labelled in the code, not only in the docs

Each module on the legacy path carries a `Deprecated (ADR-0044)` notice in its own header — `host`,
`capabilities`, `engines`, `supervisor`, `capture` — and the runtime module table marks the exit and carrier
as the main path with the per-platform rows beside them. The reason is ADR-0041's own: *"the documentation
must say which path is primary, because a reader who cannot tell will maintain the wrong one."* A doc-only
demotion leaves the code looking like two equal options.

`capture` is deprecated **as a host rule only**. The renderer is not deprecated: it is the same function
that renders the batch the container's entrypoint applies, and it is why the container needs no rule of its
own. The distinction is in the module header rather than left to the reader.

Nothing is deleted. ADR-0028's pins still resolve, the native path still runs, and the `just zapret-dev-*`
recipes still work — they are simply no longer on the way to a running strategy.

## Decision 4 — `disable` tears down both placements, and "no runtime" is not a failure

`disable` stops the exits first (best effort) and the deprecated host engine after (also best effort). Two
details are decisions rather than incidental:

* **`UnsupportedEnvironment` from the exit half is treated as success.** "There is no container runtime" is
  the proof that there are no exits, not a failure to stop them. Reporting it would make `z`-off fail on
  every machine without Docker.
* **The host half is best effort too.** A service with no coordinator handle still has exits to stop, and
  returning early there would leave the database claiming a datapath that is already gone.

A real failure to stop the exits is reported **after** the host half has run, so a user who cannot stop them
still learns that the host engine is down — the more surprising of the two states.

## Consequences

**Positive.** Pressing `z` on a machine whose ecosystem is ready brings the raw tier up. The product stops
telling users to fetch a binary it no longer needs, which was the reported defect. The prerequisite set
shrinks to one thing (a working carrier) instead of four (three engines plus a carrier), and the macOS-only
`launchd`/`pf`/authorization path stops being on the way to a running strategy. `--no-wait` stops being a
placement question on the main path: a container outlives the command by construction, so `enable` returns
immediately and says so.

**Negative.** The container runtime is now a prerequisite in practice, not just in principle: on a machine
without one the user is on the deprecated path, and the message says so. The `nfqws`-on-every-platform rule
can refuse a strategy that the Darwin daemon could express, and that refusal is new. And the exit is still
**inert on its own** — ADR-0042 decision 1's fact is unchanged: an AUX inbound exists only inside a running
`sing-box`, so a lone exit routes nothing until a Primary exists and a slot points at it. `enable` now
succeeds where it used to fail, which makes that inertness more visible, not less.

**Open, and deliberately not decided here.**

* **`stop_runtime` and the TUN exclusion.** The handbook §7.2 fork (does a reset stop the containers?) is
  still open, and this ADR does not settle it. Related: `zapret_plane_held()` in the TUI still returns true
  while an exit runs, which **blocks starting TUN**. That is conservative rather than wrong — ADR-0041 notes
  that a host TUN still carries the container's packets — but §7.4's claim that the rule-level conflict
  disappears suggests it should be re-examined rather than inherited.
* **Binding an AUX slot to an exit.** Handbook §7.1's server kind ("Zapret exits" group, a strategy binding,
  a container state, AUX-only) is the next step, and it is what turns a running exit into routed traffic.
  Until then the endpoint is printed and the user adds it by hand.

## References

* `docs/adr/ADR-0041-zapret-engine-is-a-linux-container-exit.md` — the direction; decision 2 is the one
  narrowed here.
* `docs/adr/ADR-0042-zapret-exits-are-aux-only-plural-and-protocol-free.md` — the exit's shape, including
  why a lone exit is inert.
* `docs/architecture/zapret-container-router-handbook.md` §7 — the integration plan this ADR is the first
  half of.
* `docs/architecture/zapret-ctr-checklist.md` §5.5 — the checklist whose "product owns the exit" half is
  completed here.
* `docs/adr/ADR-0028-zapret-engine-acquisition.md` — the pins the deprecated path still depends on.
