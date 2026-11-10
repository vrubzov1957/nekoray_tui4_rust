# ADR-0180 — the carrier that forwards outranks the one that answers

**Status:** Accepted (iteration 68).
**Date:** 2026-11-10
**Related:** `ADR-0165` (the product starts the native Windows carrier), `ADR-0150` (the carrier is a
named context), `zapret-container-carrier-verdict.md` §2/§3/§8, `docs/working/nekotui-rs-iteration-68-working.md`.

---

## Context

**The report.** YouTube did not open through the zapret exit on this Windows machine, and the tester
showed the same degree for every strategy — `2/9`, the two endpoints no strategy touches. The exit
answered, resolved names, and served Cloudflare and Google; every host the strategy *does* modify
ended in a TLS failure.

**What the machine showed.** The exit was running in **Docker Desktop's** engine again, while the
native `dockerd` inside WSL2 — the carrier `ADR-0165` exists to use — was not running at all
(`/run/nekotui-docker/docker.sock` did not exist). The identical bundle and image on the native
daemon answered `www.youtube.com` **200** and `i.ytimg.com` **404**, so the desync and the strategy
were never the fault.

**Why the product settled for Desktop.** `Carrier::ensure_daemon` began with
`if self.daemon_answers().await { return Some(self.clone()); }`. Docker Desktop answers every
`docker info`, so the early return fired before the Windows branch that starts the native daemon was
reached — even though the code below it says, correctly, that it is tried "even when `self` is the
Desktop CLI: that is exactly the machine that needs the switch". `Carrier::detect` had likewise
fallen back to `docker` on `PATH` because nothing native answered, which is honest for a *read* and
wrong for a *start*.

**What Desktop does to the packets.** Measured on the wire during this iteration: the desync is
applied (nfqws selects profile 4 for `youtube.com`, sends `hostfakesplit` parts), the packets do
leave the machine, the server accepts the ClientHello and answers — and the client then fails with
`SEC_E_DECRYPT_FAILURE`, because the server built its handshake from the *fake* host segment that
Docker Desktop's userspace stack inserted into the stream. This is the mechanism the verdict
document describes and `ADR-0165` cites; it is not a strategy problem and no strategy can fix it.

## Decision

**`ensure_daemon` accepts a carrier only when that carrier forwards at L3.**

On Windows it asks the daemon its `OperatingSystem` (`{{.OperatingSystem}}`, the same field
`wsl_docker_answers` uses) and treats a name containing `Docker Desktop` as *not ready*. The native
`dockerd` is then started; if it cannot be, the Desktop carrier is still returned — with a warning in
the log — because refusing it outright would remove the only carrier some machines have (`ADR-0165`
records Desktop as a stated limit, not as a silent one).

Every other platform answers "forwards": Colima with `--network-address`, a Linux `dockerd` and
Podman are L3 forwarders, and the carrier the product selects there is named by the doctor rather
than by this question.

## Consequences

* A machine with Docker Desktop running and no native daemon now starts the exit on the native
  daemon, which is the behaviour `ADR-0165` promised and iteration 62 measured end to end.
* Starting an exit on a cold WSL distribution can cost ~35 s; that was already the cost of the path,
  and it is now actually paid instead of skipped.
* A machine whose native daemon cannot be started keeps the old behaviour, and the log says why the
  result cannot desynchronise. Turning that into a refusal is a separate decision.
* `ensure_daemon` costs one `docker info` plus, on a Desktop machine, one more `info --format` — both
  on the path that starts an exit, never on a read.
