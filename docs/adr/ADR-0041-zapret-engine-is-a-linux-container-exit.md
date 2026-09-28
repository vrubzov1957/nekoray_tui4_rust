# ADR-0041: The zapret engine becomes a Linux container exit, and the per-platform engines become legacy

Status: Accepted
Date: 2026-09-28

Extends: ADR-0028 (the engine is fetched, never compiled — it is *why* the container is cheap: `nfqws` is a
static ELF, so a container needs no build chain, no glibc matrix and no package manager for it)

Supersedes: the direction, not the text, of `ADR-0029` (the macOS system LaunchDaemon), `ADR-0030` (the TUN
⇄ raw-tier exclusion), `ADR-0031` (macOS system integration) and `ADR-0038`'s engine-delivery half — the
native per-platform paths remain implemented and documented, but they stop being where development goes.
Their decisions are **not** reversed; they are demoted. See decision 2.

## Context

The raw tier today has **three engines** — `nfqws` (Linux), `winws` (Windows) and `zapretd` (macOS) — plus a
fourth, bespoke Darwin reimplementation (`zapret-for-mac`, whose `divert` transport is a from-scratch
packet path over `/dev/bpf`). Three consequences followed, and all three were reported from real sessions
rather than found by review:

1. **Unpredictability.** The capture rule steers by a *port window*, so the engine sees **every** flow on
   the machine that happens to use those ports — including replies to local clients
   (`zapret-open-work.md` §5.2) and, with the game filter on, every TCP packet the host sends. A user
   cannot tell what is being desynchronised, and neither can we.
2. **Opacity.** One global "active strategy" means "did it work?" has no per-target answer, and the user's
   report was exactly that: *"seems we enabled a zapret strategy but YouTube still doesn't work as when
   disabled, and we won't understand why."*
3. **Non-atomicity.** "Enabled" is a host firewall state that can be applied partially — rule installed but
   engine not bound, or the reverse — and a crash can leave rules behind.

Scoping the existing engine by uid/mark/destination was considered and analysed
(`zapret-aux-scoping-and-primary-switch-map.md` §2.4): on Linux it is our own rule and cheap, but on macOS
and Windows it requires **patches to two upstreams** (the `<zmt>` target table and `user { == uid }` for
`zapretd`; `--wf-raw-part` for `winws`), and it still does not deliver the product goal — if the AUX peer is
an upstream proxy, the desync can only ever apply to the client→proxy leg, so the resource stays blocked.
The user's goal is explicit: *unblock YouTube, but only for applications that use our AUX SOCKS port.*

The enabling measurement: our pinned Linux `nfqws` is a **statically linked ELF** (ADR-0028), and
`zapret::capture::ruleset` already renders the exact nftables batch the engine needs. Every piece of the
Linux path therefore already exists; the only question is *where* the rule and the process live.

## Decision 1 — the engine is a Linux container exit, and its netns is the scope

The zapret engine runs as `nfqws` **inside a Linux container**, alongside a `sing-box` that accepts SOCKS and
egresses **directly**. The container publishes its SOCKS port on `127.0.0.1`, so an application reaches it
through our existing AUX plane.

**The scope is a boundary, not a match.** A TCP connection terminates at the container's SOCKS listener, and
`sing-box` opens a **new** one inside the container's network namespace. The nftables rule and `nfqws` live in
that same namespace, so they see exactly that traffic and nothing else — not because a predicate excludes the
rest, but because the rest is not there. This answers consequence 1 structurally, and it cannot regress to
"we forgot a clause".

Teardown follows from the same fact: the namespace dies with the container, so **stale rules are impossible**
and no cleanup code exists to be wrong.

## Decision 2 — the per-platform engines become legacy, and "legacy" means demoted, not deleted

`nfqws`-on-the-host, `winws`, `zapretd` and the whole `zapret-for-mac` track stop being where development
goes. They are **not** removed: ADR-0028's pins stay, `nekotui zapret …` keeps working, and a user without a
container runtime keeps a functioning product. What changes is priority and labelling — the documentation
must say which path is primary, because a reader who cannot tell will maintain the wrong one.

`zapret-for-mac` is the clearest case: its `divert` transport is close to full winws parity and needs no VM,
which is a genuine advantage. It is demoted because it is a **second implementation of the same idea** with
its own limits (MTU −24, the borrowed `com.apple/*` anchor namespace, the "dead hand" when killed with
`SIGKILL`), and maintaining it means maintaining a divergent packet path forever.

## Decision 3 — one container per exit, and the exit is an ordinary server

Each zapret exit is its **own container**, with its own strategy, its own rule and its own `nfqws`. This is
the "instance per AUX" the user asked for, obtained structurally rather than by matching — which is why the
intermediate "one engine for the whole AUX plane" step is **not** built: it was only meaningful for
host-side scoping, and building it would be work immediately replaced.

The exit is registered as a **SOCKS server at `127.0.0.1:<published>`**, so `Enter` (Primary), `+` (AUX),
`_` (LAN) and the reset key apply to it **with no special case**. That is what lets this ADR and the
Primary/AUX work (`zapret-aux-scoping-implementation-plan.md` §1) compose instead of colliding.

## Decision 4 — the host compiles, the container executes; there is no agent, and there is no Go

The host already owns all three halves — `zapret::compiler` (strategy → argv), `zapret::capture::ruleset`
(→ nft batch) and `zapret::assets` (→ the files argv names by name). The container's job is therefore
"run the batch, then run the process": an entrypoint of a few `sh` lines. No supervisor binary ships in the
image for the MVP, which keeps the image independent of our compiler's version.

A Go program is explicitly **not** taken: it would mean rewriting three already-tested components in a second
toolchain. If a supervisor is ever needed (hot-swap without a restart, a control API), it is a thin Rust
binary over `neko-runtime::zapret` — reuse, not duplication.

## Decision 5 — the spike is a precondition for implementation, not a reopening of this decision

Two things are unverified and cannot be settled by reading: whether the chosen carrier's kernel provides
`nfnetlink_queue` (Docker Desktop's LinuxKit kernel is the doubt; a distribution kernel such as Colima/Lima's
Ubuntu is not), and whether the desync survives the container's NAT layers on the target network. The spike
(`zapret-container-router-handbook.md` §2.5) settles both, including the control experiment that distinguishes
"the strategy works" from "the resource was never blocked".

If the spike fails, this ADR is **superseded by a new one** — the decision does not silently lapse, and the
legacy path is already the fallback rather than something to be rebuilt.

## Consequences

**Positive.** One engine instead of three (plus a bespoke fourth), so strategy parity is total and the
`PlatformMask` divergence stops being load-bearing. Scoping becomes structural, which removes the whole
class of defects that produced the user's complaint. Enablement becomes atomic ("enabled" = the container
exists). Teardown becomes free and total. The Linux path we already built and tested is **reused**, not
replaced, so the marginal cost is packaging and lifecycle rather than engine work.

**Negative.** A **container runtime becomes a prerequisite**, and on macOS/Windows that is a VM — the raw
tier today needs nothing but a downloaded ELF, and that was a real strength. Transparency is still not
achieved: applications must use the SOCKS port, so anything ignoring proxy settings stays uncovered. The
host's routing still applies, so a host TUN still carries the container's packets and ADR-0030's exclusion
changes meaning rather than disappearing. And `stop_runtime` — which today stops every plane
(`coordinator.rs:1758-1772`) — has no natural relationship to a container that lives outside the
coordinator; whether a reset stops the exits too is a **deliberate decision left to implementation**, not
an accident to be discovered.

**Neutral.** On Linux a container is not required at all: `ip netns` provides the same boundary with no
runtime and no image, and the container there is a reproducibility choice rather than the source of
isolation.

## References

* `docs/architecture/zapret-linux-container-feasibility.md` — the feasibility study this decision follows
  from, including the NAT analysis and the comparison with the current zoo.
* `docs/architecture/zapret-container-router-handbook.md` — the implementation handbook (image, build
  pipeline, run recipe, integration, acceptance).
* `docs/architecture/zapret-aux-scoping-implementation-plan.md` — the Primary/AUX plan, and the Task 1
  phases re-cut around this decision.
* `docs/architecture/zapret-aux-scoping-and-primary-switch-map.md` §2.4 — the host-side scoping matrix,
  which is why the structural route won.
* `docs/adr/ADR-0028-zapret-engine-acquisition.md` — the static Linux ELF that makes the container cheap.
* `docs/architecture/zapret-bootstrap-z3.md` — the Linux path that is reused rather than rebuilt.
* `github.com/mxhist/zapret-tinyproxy` — prior art that zapret runs in a container at all; it uses
  `--network host` and is therefore Linux-only, so it is evidence of feasibility, not a template.
