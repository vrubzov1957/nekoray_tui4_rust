# ADR-0222 — A refused resolver port is diagnosed as a port, not as a broken resolver

**Status:** Accepted (iteration 83).
**Date:** 2026-11-22
**Related:** `ADR-0070` (an absent host port is a runtime problem), `ADR-0071` (the resolver is
published on the runtime's own address on macOS).

---

## Context

Enabling AdGuard/DoH on macOS/Colima failed with Docker's own sentence:

```
driver failed programming external connectivity on endpoint nekotui-dns (…):
failed to bind host port 127.0.0.1:53/tcp: address already in use
```

The recorded incident, the status line and the modal all repeated it. It names neither the holder nor
a repair, and it sends the user to look at the resolver when the resolver was never started.

Measured on the live machine: the Colima VM's Ubuntu `dnsmasq` listens on `0.0.0.0:53`, so Docker
cannot publish port 53 on **either** `127.0.0.1` or the VM address `192.168.64.2`. The VM's own
resolver is the blocker, not anything on the macOS host.

## Decision

1. **Translate the refusal in the engine.** `ContainerDnsEngine::start` maps a `docker run` failure
   that mentions a busy port to `ErrorCode::PortBusy`, keeps Docker's sentence as evidence, and adds
   the holder observed inside the runtime.
2. **Ask the runtime who holds it.** On macOS the engine runs
   `colima ssh -- sudo ss -lntup` under a short timeout and quotes the line with `:53`. A runtime
   that is not Colima, or a probe that fails, leaves the holder empty; the platform paragraph still
   applies.
3. **State the repair instead of performing it.** On macOS/Colima the fix is to move Lima's resolver
   to loopback:
   `bind-interfaces` + `listen-address=127.0.0.1` in `/etc/dnsmasq.d/nekotui-dns.conf`, then restart
   `dnsmasq`. This frees the VM address for AdGuard while the guest keeps resolving through the
   gateway. The product does **not** execute it: it changes a system service, and the side that owns
   the machine's DNS must not do that behind the user's back.
4. **The TUI needs no new modal.** Every `PublicError` already becomes the error modal; this change
   makes that modal contain the diagnosis, the holder and the command.
5. A conflict on the UI port keeps the `PortBusy` classification but does not pretend it is port 53.
6. **Discovery asks a second question before loopback.** When `colima status --json` refuses, the
   address discovery now reads `colima list --json` and takes a running profile's `address`. A
   profile that is still coming up would otherwise be read as "no VM", and the loopback fallback
   cannot publish on macOS at all.

## Consequences

- The first `Shift+H` after a blocked port now says what is blocked and what to run, including how to
  undo it. The transaction still fails closed and restores nothing because nothing was applied.
- If the address in the message is loopback while Colima is the carrier, the message points at
  `colima status --json`: that is the ADR-0071 discovery failure, a different repair.
- No automatic edit of the VM, no new privilege, no new dependency. The probe is best effort and
  time-bounded.
