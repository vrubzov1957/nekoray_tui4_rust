# ADR-0042: Zapret exits are AUX-only, plural, and reached without a protocol

Status: Accepted
Date: 2026-09-28

Extends: ADR-0041 (the engine is a Linux container exit) — this ADR fixes the **shape** of that decision,
which ADR-0041 stated in the singular: one exit, one role, one image.

Narrows: **ADR-0041, decision 3**, in two places. That decision said a zapret exit participates in the
Primary/AUX semantics "**with no special case**", and named the container `nekotui-zapret-exit-<n>` without
saying what `<n>` is for. Decision 1 below makes the exit **AUX-only**, which *is* a special case, and
decision 2 makes the plural explicit. ADR-0041's text is not edited — per the project's rule that an
accepted ADR is a fixed document, the correction is a new record, and ADR-0041's direction stands.

## Context

ADR-0041 settled *where* the engine lives and *what* the scope is. The user then asked three questions that
that ADR did not answer, and one that it answered in a way the user overruled:

1. **"Can nekotui really talk to the container on every platform, or is no complex protocol needed and we
   can just do the basic traffic direction?"** — i.e. is the "neither Go nor Rust" decision in ADR-0041
   decision 4 *safe*, or is it an assumption that a protocol will turn out to be needed?
2. **"If we run several aux-zaprets — the link to the container-router must support several independent
   strategies: on host 2081 we started `alt9`, on 2082 `alt11`. It is not critical; if it is impossible or
   hard, one strategy is enough — but we would like several, and as a free aux, all 15 slots, so that only
   zapret channels could occupy them."**
3. **"Zapret are enabled only as aux channels; you cannot make it primary."** — directly contradicting
   ADR-0041 decision 3's "no special case".
4. Plus two operational facts: **`nfnetlink_queue` exists in Docker Desktop's LinuxKit kernel on some
   platforms but not on Windows — so we assume it does not**; and the image is **built for the current host
   platform now, from GitHub Actions artifacts later, with the `just` recipes being dev-machine only**.

## Decision 1 — a zapret exit is an AUX channel and can never be Primary

The Primary role is what the whole system points at: the system proxy, the TUN, "where everything goes". A
zapret exit is a **DPI-circumvention leg**, not an encrypted tunnel (ADR-0041's own §1.4 in the handbook).
Making it Primary would (a) make the entire machine depend on a container — the container dies and there is
no internet at all, rather than no circumvention; (b) collapse two different roles into one; and (c) be
**one keypress away**: after `zapret-aux-scoping-implementation-plan.md` §1, `Enter` on an AUX member
promotes it. The refusal therefore guards a likely action, not a rare one.

The refusal is a **check at the top of `connect_primary`**, plus the same check in `toggle_aux`'s promotion
branch (`neko-control/src/app.rs:1348-1363`). Adding a zapret exit to AUX stays allowed — only promotion is
refused, and the refusal must be **visible** (a notice), never a silent no-op.

Consequence to state in the UI: an AUX inbound exists only inside a running `sing-box`, and `sing-box` is
started for the Primary — `compile_aux` returns `Ok(None)` when `connections.len() <= 1`
(`singbox/compiler.rs:181`). A lone zapret exit is therefore **inert**: the container is alive, but nothing
routes into it until a Primary exists. The exit's row must say so rather than stay silent.

## Decision 2 — several exits run at once, each with its own strategy

One exit = one container = one netns = one rule = one `nfqws` = one strategy. Running several is not a new
mechanism: an exit is an ordinary SOCKS server at `127.0.0.1:<published>`, and the connection limit is 16
(`neko-domain/src/runtime.rs:49`), so 15 AUX slots plus a Primary are already representable. What the
plurality requires is that the **strategy binding is per exit**, not per plane.

`<n>` in the container name `nekotui-zapret-exit-<n>` is therefore load-bearing: it is the exit's index, and
it is what keeps the published port, the state directory and the container name in correspondence.

**Rejected alternative:** the intermediate "one engine for the whole AUX plane" step. It was only meaningful
for host-side scoping, and the implementation plan already rejects it (`zapret-aux-scoping-implementation-plan.md`
§2.2) — building it would be work immediately replaced. Also rejected: multiplexing several strategies in one
container via several queues; `nfqws` binds one queue per process, and one container with two engines is a
plane, which is the thing being avoided.

**Cost, stated honestly:** 15 exits are 15 `sing-box` processes, 15 `nfqws` processes and 15 network
namespaces, all sharing one VM bridge on macOS. 2-4 concurrent exits is the working norm; 15 is the model's
ceiling, not a mode of operation. The UI should show how many exits are live rather than let the user
discover it by slowness.

## Decision 3 — there is no host↔container protocol, and that is why "neither Go nor Rust" is safe

Everything the host needs is already in any container runtime's CLI, and there are exactly four things:

| Need | Mechanism |
|---|---|
| create and start the exit | `docker run …` / `podman run …` |
| read its state | `docker inspect --format …` ("enabled" = the container exists and is `Running`) |
| stop and remove it | `docker rm -f` (the netns dies with it, so cleanup is free) |
| steer traffic | the published loopback port, `-p 127.0.0.1:P:P` — plain TCP |

**No process inside the container talks to us.** That is the answer to question 1: a protocol would have to
be written, versioned and kept in sync with the host, and it is unnecessary because the **host compiles the
strategy** and hands it over as a file, while the **traffic goes over a port**. ADR-0041 decision 4's "no
agent" is therefore safe rather than optimistic, and the claim is checkable structurally: the image exposes
no control port, and its process list contains only `sing-box` and `nfqws`.

Platform neutrality follows from the same fact: the CLI is the abstraction point and is identical on macOS,
Windows and Linux; `-p 127.0.0.1:P:P` behaves the same everywhere; `--cap-add NET_ADMIN,NET_RAW` works on all
three **provided the carrier's kernel has NFQUEUE** (decision 5). The one real platform caveat is
`-v <path>`: on macOS/Windows the path must be inside a shared directory (Docker Desktop shares `/Users`,
`/Volumes`, `C:\Users`). The state directory must therefore live under the user's home directory, and the
doctor must verify this instead of a user discovering it.

## Decision 4 — the image is built for the host platform; artifacts from CI come later

The image is built for the **current host's** architecture, and the `just` recipes are a **developer-machine**
path. The user's target state is artifacts built by GitHub Actions (no autobuild yet) for all platforms,
with the script simply downloading the one for the current platform.

To keep that a configuration change rather than a rewrite, the entry point has two modes from the start —
`--build` (today) and `--from-artifact <src>` (later) — and three properties are fixed now:

* the architecture comes from the **carrier**, not the host (the Apple Silicon trap in the handbook §3.4:
  an `arm64` container with an `x86_64` engine is a silent failure that becomes a user-visible one once the
  image arrives from outside);
* the **digest is part of the artifact name**, not only the image tag — otherwise "we downloaded the wrong
  image" is undebuggable, which is precisely the class of problem this track exists to remove;
* the **artifact format** (`docker save` tarball, OCI layout, or a registry) is fixed **before** the first
  release, because changing it after users have downloaded something costs more than choosing now.

## Decision 5 — NFQUEUE is assumed absent on Docker Desktop's LinuxKit, so the carrier is verified, not assumed

`nfnetlink_queue` is present in Docker Desktop's LinuxKit kernel on some platforms and **absent on
Windows**; we therefore assume it is absent. This does not remove Docker Desktop from the candidate list —
it changes the question from "does LinuxKit happen to have it?" to "we choose a carrier whose kernel we
control". The spike runs on Colima/Lima/WSL2 first (distribution kernels), and the doctor checks NFQUEUE
**before** the image is built, because "we built it and it does not work" is the same opacity the user
complained about in the first place.

## Consequences

**Positive.** The plurality requirement turns out to be a *verification* of the architecture rather than new
work: it is satisfiable only because the exit is an ordinary server and the scope is a netns — under the
rejected host-side matching it would have needed 15 uid/mark scopes and 15 rule sets, i.e. the very zoo the
user rejected. Removing the protocol removes a whole component from the design (nothing to version, nothing
to desynchronise with the host), and it makes the platform story depend on one thing — a working carrier —
instead of two.

**Negative.** 15 concurrent exits are heavy (decision 2) and the ceiling is real. The AUX-only rule is a
special case inside code that the plan otherwise wanted free of them, so `connect_primary` and
`toggle_aux` each carry one check that exists for one server kind. And the artifact format is now a
decision that must be made *before* the first release rather than one that can be deferred.

**Neutral.** The `--from-artifact` mode ships unused: it is a shape, not a feature, and its only purpose is
that the eventual CI path is a configuration change.

## References

* `docs/adr/ADR-0041-zapret-engine-is-a-linux-container-exit.md` — the direction this ADR shapes; its
  decision 3 is the one narrowed here.
* `docs/architecture/zapret-container-router-handbook.md` §11 — the same five decisions in handbook form,
  with the mechanics (§11.2 plurality, §11.3 the absent protocol, §11.4 the artifact path, §11.5 the role).
* `docs/architecture/zapret-aux-scoping-implementation-plan.md` §0.4 — decisions Р6-Р10, and §1.6 for why
  the AUX-only guard is a one-line addition only *after* `connect_primary` stops building `vec![one]`.
* `docs/architecture/zapret-linux-container-feasibility.md` — the feasibility study, including why the
  carrier's kernel is the single unverified fact.
