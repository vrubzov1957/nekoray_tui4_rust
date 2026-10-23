# ADR-0165 — on Windows the product starts the native `dockerd` itself, and `ensure_daemon` returns the carrier that answered

**Status:** Accepted (iteration 62).
**Date:** 2026-10-24
**Related:** `ADR-0150` (the carrier is a named context, and the product may start it),
`ADR-0044` (arming starts nothing), `ADR-0041` (the container exit),
`zapret-container-carrier-verdict.md` §3/§8, `docs/working/nekotui-rs-iteration-62-working.md` §6.

---

## Context

**The report.** YouTube did not open through a zapret exit on Windows. The exit answered, resolved
names, and served traffic to hosts the strategy does not touch — every host in the strategy's hostlists
ended in a TLS failure (`SEC_E_MESSAGE_ALTERED` / `SEC_E_DECRYPT_FAILURE`: the *server* built its
handshake from a different transcript, i.e. the "fake" segment was accepted by the real endpoint).

**What the machine showed.** The exit was running in **Docker Desktop's** engine (`docker info` →
`docker-desktop`). Docker Desktop terminates the container's TCP in userspace and reopens it, so a
desync inside the container never reaches the wire — the exact reason `ADR-0150` and the carrier
verdict name Colima for macOS and a native `dockerd` for Windows. The native socket
(`/run/nekotui-docker/docker.sock`) did not exist; `Carrier::detect_wsl` correctly rejected Desktop,
then fell back to the `docker` on `PATH` — which is Desktop — and started the exit there.

**Proof that the carrier was the difference.** The identical bundle, image, strategy and client, on the
native daemon:

| Host | Docker Desktop | native WSL `dockerd` |
| --- | --- | --- |
| `www.youtube.com` | TLS error | **200** |
| `i.ytimg.com` | TLS error | **204** |
| `fonts.googleapis.com` | TLS error | **200** |
| `2ip.ru` | 404 | **404** |

**Why the product and not the script.** The maintainer's contract for the ecosystem tier is: the user
runs the one-time preparation once (install the runtime, build the image, load the strategies), and
after that **everything is done from the program** — "открыл наш некотуи и мог делать из нее, не думая
ни о каких иных внешних скриптах". `Carrier::ensure_daemon` was implemented for Colima only
(`if !cfg!(target_os = "macos") { return false; }`), so on Windows the answer was always "not
answering" and the only path to a working exit was a script the user was not supposed to need.

## Decision

**1. `ensure_daemon` starts the native `dockerd` on Windows.**

It runs, inside a **running** WSL2 distribution (never a `docker-desktop*` one, never starting a
distribution), the bootstrap the ecosystem tier uses — its own socket, its own data root, its own
bridge subnet, `setsid nohup` so it outlives the one `wsl.exe` invocation — and then polls
`docker -H <socket> info` for up to 30 s. A daemon that names the distribution is accepted; one that
names Docker Desktop is not (`wsl_docker_answers`, unchanged).

The distribution's **default** socket is never used and never written: it belongs to Docker Desktop's
integration (or to the distribution's own `docker.service`), and a `dockerd` that lands there displaces
a runtime the product did not mean to touch — measured, it took the whole WSL integration down.

**2. `ensure_daemon` returns the carrier that answered — `Option<Carrier>`, not `bool`.**

Starting the native daemon *switches* the carrier. A `bool` left `exit_up_with` asking the Desktop it
detected a moment earlier whether `nekotui-zapret-exit:latest` is built, which is false on a machine
whose image lives in the native data root. The callers now rebind to what came back.

**3. Only the paths that start an exit may start a carrier.**

`exit_up_with` and the user's arm (`ensure_carrier`), exactly as `ADR-0150` decided; detection, reads,
`exit status` and the restore path still start nothing (`ADR-0044`).

## Consequences

* A Windows user starts an exit from the TUI on a machine where nothing native is running, and the
  product brings the right carrier up itself; measured end to end (`www.youtube.com` → 200).
* Starting an exit can now cost up to ~35 s on a cold WSL distribution. It is bounded, it happens only
  on the path the user asked for, and it replaces a failure that had no remedy inside the product.
* A machine with only Docker Desktop still detects a carrier for **reads** — the exit list and the
  status stay honest — but an exit started there is a Desktop exit, and that is a limit the report
  states rather than a thing this decision hides. Refusing Desktop outright is a separate question
  (it would also remove the only carrier a user without WSL has); it is recorded as the next step
  rather than decided here.
* The bootstrap is one `sh` script constant, asserted by a test to name the product's socket, to
  detach, and never to mention `/var/run/docker.sock`.
