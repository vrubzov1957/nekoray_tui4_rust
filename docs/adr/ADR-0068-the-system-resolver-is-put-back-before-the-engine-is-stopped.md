# ADR-0068: The system resolver is put back before the engine is stopped

Status: Accepted
Date: 2026-10-03

Relates to: **ADR-0058** (a background reconcile never asks for a password), **ADR-0056** (one
authorization, spent on a setuid helper), **ADR-0037** (the interface must not claim a state it is not in),
**ADR-0066** (the resolver is a bonus subsystem). This ADR is about the *order* of the two writes a
disable makes, which is the difference between a brief resource saving and a machine with no DNS.

## Context

Turning the resolver off changes two things that live in two different places:

* the **machine's resolver configuration**, which currently points at `127.0.0.1:53`;
* the **container**, which is what answers on `127.0.0.1:53`.

They are independent, and either order is mechanically possible. That is the trap. If the container stops
first, then for the length of the interval between the two writes the machine's resolver points at a port
on which nothing is listening — and every name on the machine fails, including the names of the proxy
server a running tunnel needs in order to come back. That interval is not bounded by anything under this
product's control: the restore may need an authorization, may hit a backend that refuses, or may simply be
slower than the user expects.

The asymmetry is what settles it. Stopping the container late costs a running container for a few
milliseconds; stopping it early costs an outage whose length nobody chose. Name continuity is worth more
than the resources a container costs.

## Decision

**1. The order is restore → stop, and never the reverse.** `disable` puts the machine's resolver back
first and stops the engine last.

**2. A failed restore does not stop the engine, and the error is returned.** The machine still points at
the container, so stopping it would be exactly the outage this ordering exists to prevent. The operation
fails loudly with the engine left running, which is the state in which the machine still resolves names.

**3. The intent is recorded before either write.** `intent` is what the guard re-arms from, so a crash
between "the user pressed the key" and "the machine is back at the provider" must not leave it set: the
guard would put the machine back onto a resolver the user had just asked to stop using. Recording the
intent first makes the durable state agree with the user at every instant of the operation, at the cost of
one write that a crash leaves saying something slightly early rather than something wrong.

**4. Ownership is cleared after the restore succeeds, not before.** `enabled_by_us` is what tells the guard
"we hold a setting the resolver cannot serve, and here is the snapshot". Clearing it first would mean a
failed restore is forgotten — the guard would stop trying, the machine would stay pointed at a resolver
that may be gone, and the durable state would say we never touched it.

**5. A journal with no snapshot is not "nothing to do".** It is a journal that cannot be acted on. The
ownership flag is dropped and the OS is left exactly as it is, because the guard must not restore from a
snapshot it does not have; the alternative — inventing a restore — would write a resolver configuration
this module never observed.

**6. A failure to stop the container is not a failure of the operation.** It is reported and not raised:
the machine is already back at the provider, which is what the user asked for, and the next enable replaces
the container anyway.

**7. The same rule governs the boot case, through one pass and not a bespoke recovery.** `nekotui dns
guard --once` runs from a boot unit and rolls the machine back immediately from the mirror file, because
at that instant the container is almost never up yet. `nekotuid` then re-arms it if `intent` says the user
wants it and the engine is healthy. The rollback and the re-arm are the **same** rule applied in two
directions, which is why they are one function rather than a boot recovery beside a periodic guard.

## Consequences

**Positive.** There is no instant at which the machine's resolver points at a socket that is not
listening, and that is a property of the order rather than of a check or a retry.

**Positive.** A disable that fails leaves the machine *working* rather than clean. The failure is visible
(the error, the event, `last_incident`) and the alternative — a failed disable that leaves no DNS — is not
a state a user can diagnose.

**Negative, and accepted.** A container that cannot be stopped keeps running after a successful disable.
This is deliberate and it is bounded: the next enable replaces it, and the guard does not treat a stale
container as a problem, because the machine is no longer pointed at it.

**Negative, and stated rather than hidden.** The boot pass runs at **login**, not at kernel boot, on macOS
and Windows, because it needs the run's database and mirror file and those live in the user's own home —
a root daemon would be reading another user's home, or none. So a machine that was rebooted with the
resolver applied keeps a resolver pointing at `127.0.0.1:53` until a session exists. On Linux there is no
such window at all: `resolvectl`'s settings are runtime state and do not survive a reboot, so there the
pass covers the other case — a container that stopped. Closing the macOS/Windows window would need a root
unit that restores from the mirror file without the database, which is a second implementation of the
writes in `neko-platform::system_dns`; it was considered and rejected as the wrong price.

## References

* `crates/neko-control/src/dns.rs` — `disable`, `enable`, `guard`, `rollback`, and the docs on each of the
  seven decisions above; `DnsIncidentReason`.
* `crates/neko-platform/src/system_dns.rs` — the snapshot/restore pairs, and `run_privileged`'s two routes
  (the setuid helper first, `sudo -n` second) with their `PermissionDenied`/`TunAuthorizationRequired`
  outcomes.
* `crates/neko-store/migrations/0010_dns_journal.sql` — the journal, `intent`, `enabled_by_us` and the
  mirror's path.
* `bins/nekotui/src/dns.rs` — `guard --once`, and the exit status a boot unit reads.
* `packaging/{linux/systemd,macos/launchd,windows}` — the three boot units, and the ordering each can and
  cannot express.
* `docs/architecture/dns-subsystem-decision-v1.md` — §D7's last line and §D8.
* ADR-0056, ADR-0058, ADR-0037, ADR-0066.
