# ADR-0150 — the carrier is a **named** docker context, and the product may start an installed carrier — but only on the paths that start an exit

**Status:** Accepted (iteration 55).
**Date:** 2026-10-18
**Related:** `ADR-0097` (a container runtime is found without a login shell's `PATH`), `ADR-0041` (the
container exit), `ADR-0044` (arming starts nothing), `ADR-0086` (a strategy name is not an exit's
identity), `ADR-0037` (the interface may not claim a state it cannot back up),
`zapret-container-carrier-verdict.md` §3 and §8 (Colima is the macOS carrier; only it forwards at L3),
`zapret-container-router-handbook.md` §2.2–§2.4.

---

## Context

**The report.** After OrbStack was installed "in Linux mode" on this macOS machine, the zapret group
and the container exit became unreachable and could not be enabled from the product:

> «внешний процесс (orb) погасил видимо colima, а наша программа не может поднять его»

The refusal the product printed was:

```
the docker daemon is not answering — start it, then `just zapret-ctr-setup`
```

**What the machine actually was**, read-only, in the order the defect produces it:

| Fact | Command | Result |
| --- | --- | --- |
| what `docker` is | `ls -l /usr/local/bin/docker` | symlink into `/Applications/OrbStack.app/…/xbin/` |
| the CLI's active context | `docker context ls` | `orbstack *` (active) |
| the carrier that serves | `docker --context colima info` | answers, `Ubuntu 24.04.4 LTS` |
| the real exits | `docker --context colima ps -a` | `nekotui-zapret-exit-2082  Up 41 hours`, `nekotui-dns  Up 10 days` |
| the real image | `docker --context colima image inspect …` | present |
| Colima itself | `colima status` | running (`vz`, aarch64) |
| the product | `nekotui zapret exit status` | `daemon not answering · image … (not built)` / `exits none` |

One sentence explains every row: **the product resolved its runtime through whatever the `docker`
CLI's active context happened to be, and that context is not the product's to own.** Installing a
second runtime rewrites the CLI's global context, and the product followed it — onto a daemon its
exits do not live on.

`zapret-container-carrier-verdict.md` §8 already decided who the carrier is on this platform:

> **Colima — не «ещё одна утилита» для разработчика, а форма зависимости Р5 на macOS.** … Продукт
> **может проверять носитель и запускать его сам** — это дешевле, чем объяснять пользователю метрики
> маршрутов.

and §8's matrix is unambiguous: on macOS only Colima (with `--vm-type vz --network-address
--network-preferred-route`) forwards at L3; Docker Desktop and podman-machine terminate the container's
TCP in userspace and reopen it, so a desync inside the container never reaches the wire. A daemon that
*answers* is not the same question as a carrier that *forwards*.

**The second half of the report is a gap the ecosystem already closed.** `scripts/zapret-ctr.sh` has
had `ensure_daemon` since one incident: Colima's VM died while its host agent kept running, so Lima
still reported the instance `Running`, the forwarded socket still accepted a connection, and every
command printed "the daemon is not answering" with the advice `colima start` — advice that could not
work, because Colima believed the VM was up. The script recovered by `limactl stop -f` and starting
again. The **product** had no such path, so a user with the installed product and no repository could
not repair a carrier the product was perfectly able to repair.

---

## Decision

**1. A carrier is pinned to a docker `--context`.**

`Carrier` gains `context: Option<String>`, and `Carrier::invocation` writes `--context <name>` **before**
the subcommand — where the CLI's global flags live, beside the WSL transport's `-H`:

```
docker --context colima ps -a
wsl -d Ubuntu -u root -- docker -H unix:///run/nekotui-docker/docker.sock ps   # unchanged
```

`None` means "whatever the CLI's own environment says", which is right on Linux and Windows where the
daemon is local and unambiguous. On macOS, `Carrier::detect` names `colima` when Colima is **installed**
— installing Colima and starting its VM are different questions, and the second is decision 2's.

The flag is used, never `docker context use`: the latter rewrites the user's global configuration, and
a side effect of *asking the product a question* is something this must never have. `--context` is
also measured to win over a hostile `DOCKER_HOST`, which a bare socket path would not.

**2. `Carrier::ensure_daemon()` may start an installed carrier — bounded, best-effort.**

```
daemon_answers()                      # one `docker info`; the ordinary case
  └─ macOS? colima present? limactl present? lima home present?
       ├─ limactl list  → first <name> <status>
       ├─ limactl shell <name> -- true          # does the guest answer at all?
       └─ recovery_plan(instance, status, guest_answers)
            Nothing  → leave the machine alone
            Start    → colima start
            Restart  → limactl stop -f <name>; colima start   # the corpse, and the stopped VM
       └─ daemon_answers()                     # did it work?
```

Every step that can reach a dead guest is bounded (`CARRIER_STEP_TIMEOUT`, 10 s) because the measured
fault does not fail — it *waits* (over seven minutes, on a live forwarder with nothing behind it).
`colima start` is bounded at `CARRIER_START_TIMEOUT` (120 s), matching the ecosystem script's own
budget. The `recovery_plan` truth table is a pure function, so it is asserted without a machine.

The three conditions are the script's, in the same order, and the negative controls matter as much as
the plan: a guest that **answers** means the daemon's silence has another cause, and starting then
would be this product restarting a healthy VM.

**3. Recovery happens only on a path a user asked for.**

| Path | Starts a VM? |
| --- | --- |
| `exit_up_with` (the `+` gesture, `exit up`, a share) | **yes** — `ensure_daemon` |
| `AppService::zapret_arm` (the `z` gesture, the interface's path) | **yes** — via `ZapretService::ensure_carrier` |
| `exit_status` (CLI `exit status`, the TUI's 5 s router probe, `zapret_exits`) | **no** — `daemon_answers` |
| `exit_down`, `list`, `image_present`, the doctor | **no** |
| `ZapretService::arm` itself (the gate the restore calls) | **no** — it reads the status it is given |

The fourth row is why the wake is not inside `arm()`: `layer.rs`'s restore (`T10`) re-arms a saved tier
inside a transaction, and a `colima start` there would stall the transaction. The **user's** arm is a
different thing — the keystroke that makes strategies reachable — and its interface path
(`AppService::zapret_arm`) calls `ensure_carrier` before the gate. A carrier that was merely stopped is
then a state `z` repairs instead of refusing with advice the user cannot run.

A read that wakes would turn a stopped carrier into a minute-long wait on a keystroke-independent
timer (`CARRIER_START_TIMEOUT`), which is exactly the shape the container track's cheap poll path
exists to avoid.

**4. The daemon advice names a fix the product's user can run.**

```
the {runtime} daemon is not answering — start it (macOS: `colima start`), retry
```

The parenthetical is `(macOS: …)` and not `(on macOS, …)`, and the clause is `retry` and not
`then retry`, because every arm of `advice` has to fit the TUI footer's one clipped row
(`every_advice_line_fits_the_footer`): the written-out form is 84 characters with the longest runtime
name this product prints, and a footer that cuts the instruction is the failure the arm exists to fix.

The ecosystem's `just zapret-ctr-setup` needs a repository an installed product's user does not have;
the platform's own word for the carrier, and the retry that now actually attempts the wake, are what
they can act on. `just zapret-ctr-doctor` remains the discovery command and is still where the
guidance block points when there is no runtime at all.

---

## Consequences

- **The product talks to the carrier that serves, whatever the ambient context says.** On this machine
  the exits that were invisible become visible and the image stops reading "not built", with no change
  to Colima and no change to the user's global docker configuration.
- **A stopped carrier is repaired by the product**, and a **corpse** is repaired too — the one case the
  printed advice could never fix. The report's exact sentence is no longer reachable on a macOS machine
  whose Colima is recoverable.
- **The poll path stays cheap.** Every read still costs one `docker info`; the VM work is only on the
  two paths the user drives (`+` and `z`).
- **`NEKOTUI_CTR_RUNTIME` remains the escape hatch**, unchanged: naming a runtime still wins over the
  Colima preference, so a machine that deliberately keeps its exits on another context keeps them there.
  Recorded as the one way to get the old ambient-context behaviour back on macOS.
- **Linux and Windows are untouched.** No launcher is known on either, `ensure_daemon` returns `false`
  immediately after the daemon probe, and the WSL spelling already pinned its own socket.
- **The DNS subsystem (visibility) is fixed by decision 1, not by decision 2.** `nekotui-dns` is a
  container on the same carrier, so pinning the context restores it too; putting a wake in the shared
  `runtime_ready` would put a VM start on the read-only `doctor` path. Named, not done.
- **`ZapretExitStatus`'s wire shape is unchanged.** The context is an implementation detail of the
  carrier, not a field the interface needs: the advice already says what to do, and a new serialized
  field would have to be backward-compatible with every older daemon for no message a user reads.

---

## Rejected

- **`docker context use colima` at detection.** Rewrites the user's `~/.docker/config.json` as a
  side effect of asking a question, and leaves the machine changed after the product exits.
- **Resolve Colima by socket path instead of by context.** `colima status --json`'s `docker_socket` is
  the same endpoint, but reaching it costs an extra spawn at every detection and loses to a
  `DOCKER_HOST` in the environment; `--context` costs nothing and wins.
- **Ask `daemon_answers` before picking Colima on macOS.** That is the current-cli behaviour in
  disguise: with Colima stopped it would fall through to the ambient (OrbStack) daemon and *talk to the
  wrong one* rather than reporting a carrier it can start. Installing is the question that decides the
  pin; serving is `ensure_daemon`'s.
- **Start the carrier from `exit_status`/the router probe.** A read would become a possible 120 s wait,
  and the TUI's probe is on a 5 s timer.
- **Start the carrier inside `ZapretService::arm`.** `arm` is also the restore's `T10`; a VM start
  inside a layer transaction stalls it. The user's interface path is the one that wakes.
- **Install a runtime automatically.** `zapret-container-router-handbook.md` §2.4 defers this
  deliberately — installing a VM without asking is not the product's. Starting an already-installed one
  on an explicit keystroke is a different act.
- **Make the plan choose between two answering daemons.** "A daemon that answers" is not "a carrier
  that forwards" (§8); the pin is to the carrier, and the escape hatch is the runtime variable.

---

## Evidence

| ID | Observation |
| --- | --- |
| E-1 | **The defect, reproduced on the live machine.** With OrbStack's shim on `PATH` and `orbstack` active: `nekotui zapret exit status` printed `daemon not answering` / `image … (not built)` / `exits none`, while `docker --context colima ps -a` showed the same product's `nekotui-zapret-exit-2082 Up 41 hours`. After the change, the same command lists it. |
| E-2 | `carrier::tests::a_pinned_context_is_written_before_the_subcommand_and_an_unpinned_one_is_not` — the pinned argv is `docker --context colima ps -a` (and `--context colima --version`, the subcommand detection itself runs); an unpinned carrier's argv is unchanged. |
| E-3 | `carrier::tests::the_recovery_starts_a_stopped_vm_and_restarts_a_corpse_but_touches_nothing_else` — the `recovery_plan` truth table: `Running`+silent guest ⇒ `Restart`, `Stopped`+silent ⇒ `Start`, answering guest ⇒ `Nothing`, no instance ⇒ `Nothing`. |
| E-4 | `carrier::tests::a_lima_instance_is_read_from_the_first_listed_line` — the first line, split on the first space; an empty list, a blank line and a name-without-status are all `None`, not a half-answer. |
| E-5 | `carrier::runtime_resolution_tests::a_program_is_found_only_where_it_could_be_executed` — a non-executable file is not found, an executable in a later directory is, and the first directory wins once both hold one. |
| E-6 | `zapret::tests::the_advice_names_the_state_the_machine_is_actually_in` now asserts the stopped-daemon advice contains `colima start` and contains no `just ` — a fix the installed product's user can run. |
| E-7 | `scripts/zapret-ctr.sh::ensure_daemon` is the ecosystem's copy of decision 2, with `scripts/test-colima-recovery.sh` driving its corpse case against fakes; the product's `ensure_daemon` reproduces the same three conditions and the same bounds, and the Rust truth table is the same tree. |
