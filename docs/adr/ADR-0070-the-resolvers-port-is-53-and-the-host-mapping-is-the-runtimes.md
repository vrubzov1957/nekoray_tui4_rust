# ADR-0070: The resolver's port is 53, and the host mapping is the runtime's business

Status: Accepted, **partly superseded by ADR-0071** — decision 3 (the publication stays loopback-only)
and decision 4 (the `--port-forwarder grpc` + `pf rdr` repair) are withdrawn, and decision 5's readiness
sentence is extended. Decisions 1 and 2 and every measurement below stand, and ADR-0071 is built on them:
the three facts recorded here are all facts about the *loopback address*, and none of them is a fact
about the port.
Date: 2026-10-03

Relates to: **ADR-0066** (the resolver is an encrypted intermediary), **ADR-0067** (the resolver's
container is independent of an exit), **ADR-0056** (the privileged helper), **ADR-0058** (`Prompt` is a
required argument), **ADR-0055** (an acceptance is a real query, never a rule listing). This ADR closes
gate **G3** of `docs/architecture/dns-subsystem-decision-v1.md` with measurements, and answers the
question the gate was written to answer rather than leaving it as a hypothesis.

## Context

The decision document made publishing the resolver's port a **gate**, not an assumption:

> **G3** — publishing port 53 on Linux/macOS(Colima)/Windows; if not — `pf rdr`/an alternative, or a move
> to the native fallback of D4.

and recorded the macOS half as an explicit guess:

> macOS (Colima): binding `127.0.0.1:53` without root probably will not work (an unprivileged bind to a
> privileged port on macOS works for the wildcard, not for a specific address — **[hypothesis → G3]**);
> publishing on `0.0.0.0` is unacceptable.

A user's report turned that hypothesis into an observation. The subsystem was enabled, the container
started and its log was healthy, and the TUI showed:

> the resolver started but did not answer a DNS query in time — waited 20s on 127.0.0.1:53.
> Last observation: `example.com/A -> Timeout`

### What was measured on the reporting machine

macOS 26, `aarch64`. `docker info` reports the daemon as **`colima`** (Ubuntu 24.04.4, docker 29.5.2) at
`unix:///Users/user/.colima/default/docker.sock`; Docker Desktop is installed but is not the active
context. `colima status` reports `vz`, address `192.168.64.2`, and `colima start --help` reports
`--port-forwarder (ssh, grpc, none)`, **default `ssh`**. A user-level `ssh` process holds
`127.0.0.1:3000` and `127.0.0.1:2081` — the SSH forwarder, working, for the ports it can carry.

1. **The resolver is healthy.** `docker exec nekotui-dns nslookup example.com 127.0.0.1` answers with real
   addresses. The engine, the seed config, the digest pin and the upstreams are all doing their job. The
   container's own log shows both listeners up on `0.0.0.0:53`.
2. **The host has no listener on `127.0.0.1:53`.** `lsof -nP -i:53` lists nothing and `netstat` shows no
   socket, while `docker ps` reports `127.0.0.1:53->53/tcp` and `127.0.0.1:53->53/udp` for the container.
   The mapping exists in the runtime's description and nowhere on the machine.
3. **Darwin refuses the specific-address bind and permits the wildcard one.** Directly:
   `bind(127.0.0.1:53)` → `EACCES`; `bind(0.0.0.0:53)` → `EADDRINUSE` (the permission check **passed**;
   something else held the port); `bind(127.0.0.1:5353)` → success. The document's hypothesis is correct
   as written, including the asymmetry that makes it awkward.
4. **Publishing on `0.0.0.0` is not a way out, and the document is right to refuse it.** With
   `-p 0.0.0.0:53:53` the host binds `*.53` on tcp4/tcp6/udp4/udp6 — and the host's own LAN address
   (`192.168.3.202:53`) answers. That is an open resolver on the local network.
5. **The SSH forwarder does not carry UDP at all.** With a listener genuinely bound inside a container,
   `-p 127.0.0.1:15454:53/udp` and `-p 0.0.0.0:15454:53/udp` produce a **TCP listener only**, and a
   datagram sent from the host never arrives. Lima documents this ("SSH … doesn't support UDP based port
   forwarding"); the gRPC forwarder is the one that does. This is a **second and independent** reason the
   canary could never have succeeded, and it is not a port-number problem at all.
6. **TCP on a high loopback port is forwarded correctly** (`-p 127.0.0.1:15353:53/tcp` → host listener,
   connection accepted), so loopback publishing itself is not the issue — only the privileged port is.
7. **The forwarder leaks.** After the `-p 0.0.0.0:53:53` container was removed, the host's `*.53`
   wildcard listener remained bound and dead (a query to it times out). Recorded because it means a
   machine that has ever published 53 on the wildcard can hold port 53 afterwards.

## Decision

**1. The resolver-facing port stays 53 on every platform.** It is not a free parameter:

| Platform | The mechanism that must reach the resolver | Can it name a port? |
|---|---|---|
| macOS | `networksetup -setdnsservers <service> <ip>` | no — addresses only, and the resolver queries 53 |
| Windows | `Set-DnsClientServerAddress -ServerAddresses <ip>` | no — adapters always query 53 |
| Linux | `resolvectl dns <link> <ip>` | yes — `ip:port` is expressible |

A high port is therefore inexpressible on two of the three platforms, and `neko_platform::system_dns`
already writes an `IpAddr` rather than an address-plus-port for exactly this reason.

**2. A high port would not save a privilege anyway, which is the part worth being explicit about.** The
elevation the subsystem asks for is the **resolver change**, and it is asked for on every platform:
`networksetup` on macOS (through the helper of ADR-0056 or one authorization followed by `sudo -n`),
`resolvectl` on Linux (polkit first, unelevated when the active session is allowed), `netsh`/PowerShell
on Windows. On Linux the port costs nothing extra because the docker daemon binds the published port
itself. So "use a different port so we need no root" would trade a working macOS and Windows for a Linux
convenience, and would still leave the resolver change needing root. Refused.

**3. The publication stays loopback-only, and `0.0.0.0` stays refused — even though Darwin makes it
tempting.** Measurement 4 shows the wildcard bind is the one an unprivileged process can get, which is
precisely why it must be refused: it turns the machine into an open resolver for its network. The
`ensure_loopback_only` guard in `spec` is what enforces this and it is not relaxed.

**4. The host mapping is a property of the container runtime, and the repair is a setting of that
runtime.** Measurement 5 is the load-bearing one: no change to our publish spec can make a UDP query
arrive, because the forwarder in use does not forward UDP. The recorded repair for macOS/Colima is
therefore two things, in this order:

* **The runtime must carry UDP** — Colima started with its gRPC port forwarder
  (`colima start --port-forwarder grpc`), which Lima documents as the one that supports UDP.
* **The privileged host port still needs a bridge** if the runtime's own listener is an unprivileged one,
  and the pre-approved answer remains the `pf rdr` anchor on `lo0` under `com.apple/nekotui-dns` that the
  decision document names. It rides on the elevation the resolver change already performs, so it adds no
  second authorization.

The bridge is **recorded, not shipped blind**, and that is a decision rather than an omission: ADR-0055's
lesson — stated in the same paragraph of the decision document that proposes the anchor — is that
`pfctl -s rules` proves nothing and the acceptance is a real DNS query. This machine has no way to make
that query through a privileged port, so an implementation here would be a privileged surface whose only
evidence is its own rule listing. It stays in the iteration report as outstanding.

**5. A canary timeout is not a diagnosis, and the engine no longer presents it as one.** The sentence the
user saw was true and led to the wrong place: it named the resolver, and the resolver was fine. Before
reporting a readiness failure the engine now asks the host a cheaper question —
`neko_platform::dns_host_port::host_port_state` — and the answer selects the sentence:

* **refused** → "the resolver's published port is not present on this host", carrying this platform's own
  repair (`absent_hint`), because the container's mapping was never created;
* **accepted** → the mapping exists, so the resolver or the transport is the subject, and the message says
  in as many words that the failed query went over UDP — the shape a TCP-only forwarder produces;
* **no answer** → neither claim is made.

## Consequences

**Positive.** The port question is closed with measurements instead of a hypothesis, and the answer is
that our publish spec was never the thing to change. The subsystem's failure mode on a runtime that
cannot carry the port is now a sentence that names the runtime, which is where the repair is.

**Positive.** The privilege surface does not grow. The bridge, when it is enabled, is the same helper call
that changes the resolver, and `0.0.0.0` remains refused by a guard that already existed.

**Negative, and accepted.** macOS with a container runtime whose forwarder carries no UDP cannot run the
subsystem, and the product says so rather than pretending. That is a real coverage gap on one platform
and it is now written down where a user will meet it.

**Negative, and accepted.** The diagnosis is one TCP connect, which cannot see UDP. The message is
written to say what it proved and what it did not, rather than to imply more.

**Not verified on this machine.** The gRPC-forwarder route, and the `pf rdr` anchor with it. Both need a
container runtime restart and a privileged port this environment does not have, so both are listed as
outstanding in the iteration report. What *is* verified is everything in the measurement list above, and
the branch that turns a refusal into a different sentence, which is unit-tested.

## References

* `crates/neko-platform/src/dns_host_port.rs` — `HostPortState`, `host_port_state`, `absent_hint`.
* `crates/neko-runtime/src/dns/engine.rs` — `wait_until_ready`, `readiness_failure`.
* `crates/neko-runtime/src/dns/spec.rs` — `ports`, `ensure_loopback_only`.
* `crates/neko-platform/src/system_dns.rs` — the per-platform resolver writes and their privileges.
* `crates/neko-domain/src/dns.rs` — `DNS_PORT`, `loopback_endpoint`.
* `docs/architecture/dns-subsystem-decision-v1.md` — §D3, §D4 ("Порт 53"), §G3, §6.
* ADR-0055, ADR-0056, ADR-0058, ADR-0066, ADR-0067.
