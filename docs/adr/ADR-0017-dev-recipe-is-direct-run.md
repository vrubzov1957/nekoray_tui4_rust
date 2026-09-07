# ADR-0017: `just dev` is the interactive edit-run loop, not a verification gate

Status: Accepted  
Date: 2026-09-06

## Context

The foundation handbook originally defined `just dev` as a compound fmt/check/test/run command.
That made a normal UI edit-run cycle pay for the workspace verification gate before every launch and
made `dev` surprising compared with the explicit `verify-fast` / `verify` recipes. During native
iteration testing this also obscured whether a failure came from startup/runtime behavior or from an
unrelated test target.

## Decision

1. `just dev` is a direct alias of `just run` and therefore launches the development TUI using the
   same pinned sing-box preparation and dev home as `run`. The run path may incrementally materialize
   runtime prerequisites needed by interactive features (currently `nekotuid` + the dev service
   launcher per ADR-0018); that is preparation, not a verification gate.
2. `just dev` does not implicitly run fmt, check, clippy or tests.
3. `just verify-fast` remains the normal local correctness gate and `just verify` remains the full
   non-privileged gate. CI/release workflows invoke their checks explicitly and never rely on `dev`.
4. This changes developer ergonomics only. It does not weaken release/CI acceptance criteria.

## Consequences

Interactive iteration starts quickly and predictably. Maintainers must run `just verify-fast` (or the
narrow test command relevant to the change) before treating an iteration as verified; `just dev`
success only proves that the application launch path was attempted.
