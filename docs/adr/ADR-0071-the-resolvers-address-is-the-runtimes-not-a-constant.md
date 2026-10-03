# ADR-0071: The resolver's address is the runtime's answer, not a constant

Status: Accepted
Date: 2026-10-03

Relates to: **ADR-0070** (the resolver's port is 53, and the host mapping is the runtime's business),
which this ADR **supersedes in two of its five decisions** — decision 3 (the publication stays
loopback-only) and decision 4 (the `--port-forwarder grpc` + `pf rdr` repair). **ADR-0066** (the
resolver is an encrypted intermediary), **ADR-0067** (the resolver's container is independent of an
exit), **ADR-0069** (the resolver's egress rides the existing per-interface bypass), **ADR-0055** (an
acceptance is a real query, never a rule listing), **ADR-0057** (a child never inherits the terminal).
Closes gate **G3** of `docs/architecture/dns-subsystem-decision-v1.md` a second time, by changing the
variable the first answer held fixed.

## Context

ADR-0070 established three facts by measurement and then drew a conclusion that does not follow from
them:

* Darwin refuses `bind(127.0.0.1:53)` with `EACCES` and permits `bind(0.0.0.0:53)` (`EADDRINUSE` — the
  permission check **passed**). An unprivileged forwarder therefore cannot bind a privileged **loopback**
  port.
* macOS's own `mDNSResponder` holds a wildcard listener on `*.53` (tcp4, tcp6, udp4, udp6), so the
  address is taken regardless of privilege.
* Colima's default `ssh` forwarder carries **no UDP at all**: a high published UDP port produces a TCP
  listener only, and the datagram never arrives.

ADR-0070 read those as "the port mapping cannot work on this platform" and recorded a repair — restart
the runtime with `--port-forwarder grpc`, then bridge the privileged port with a `pf rdr` anchor. That
repair is a privileged surface whose only evidence would be its own rule listing, which ADR-0055 refuses,
so it was recorded and not shipped. The subsystem stayed unusable on the reporting machine.

The error in that reading is the word "port". **The port was never the variable.** All three facts are
about *the loopback address*: it is the address an unprivileged process cannot bind at a privileged
port, the address `mDNSResponder` holds, and the address the `ssh` forwarder cannot carry UDP to. Nothing
in the three facts says anything about a **different** address.

### What was measured

macOS 26, `aarch64`, Colima 0.9 with driver `macOS Virtualization.Framework`, the VM at
`192.168.64.2` (from `colima status --json`). The resolver container `nekotui-dns` was running and
healthy; `docker exec nekotui-dns nslookup example.com 127.0.0.1` answered.

1. **The resolver is reachable at the VM's own address, over both transports, with no forwarder, no
   privileged host port, no packet filter and no extra process.** The container was published with
   `-p 192.168.64.2:53:53/udp` and `-p 192.168.64.2:53:53/tcp`:

   ```
   $ dig +notcp @192.168.64.2 example.com
   ;; SERVER: 192.168.64.2#53(192.168.64.2)      MSG SIZE  rcvd: 72
   $ dig +tcp  @192.168.64.2 example.com
   ;; SERVER: 192.168.64.2#53(192.168.64.2)      MSG SIZE  rcvd: 72
   ```

   Both answered, from the host, at the address the host-only network gives the VM. This is the whole
   of the finding: it is the *same container*, the *same port*, the *same image* and the *same spec* as
   the case that failed — only the host address of the mapping differs.
2. **Nothing appears on the host's own port 53, and that is now a feature rather than a symptom.** With
   the mapping above, the host's `*.53` is still held by `mDNSResponder:488` and our container is
   invisible there. The resolver is reached at `192.168.64.2:53`, which is a specific address on a
   network that exists only between this machine and its VM.
3. **The three facts of ADR-0070 are confirmed unchanged.** This ADR does not dispute any of them; it
   stops treating them as facts about the port.
4. **`mDNSResponder` answers a TCP connect on `127.0.0.1:53`.** `nc -z 127.0.0.1 53` succeeds, which is
   where the original message's "the port exists on the host, so the container is reachable" came from.
   It was wrong: the process that accepted the connection was not ours. A TCP connect to port 53 proves
   nothing about who answers DNS there.
5. **The first datagram through a newly created UDP mapping is lost.** Three times out of three, the
   first query to a mapping that had just been published timed out while the next one answered in
   106–204 ms. This is a second defect in the same path, found by verifying this one, and it has its own
   record: **ADR-0072**.

### Why the port cannot move instead

The tempting alternative — "publish on a high port and point the resolver at `127.0.0.1:5353`" — is
closed by the platforms themselves, and this is the part ADR-0070 got exactly right:

| Platform | The mechanism that must reach the resolver | Can it name a port? |
|---|---|---|
| macOS | `networksetup -setdnsservers <service> <ip>` | no — addresses only |
| Windows | `Set-DnsClientServerAddress -ServerAddresses <ip>` | no — adapters always query 53 |
| Linux | `resolvectl dns <link> <ip>` | yes |

`SystemDnsBackend::apply(&self, servers: &[IpAddr], prompt: Prompt)` already takes bare addresses for
this reason. So the port stays 53 and the **address** is what has to be discovered.

## Decision

**1. The resolver's port stays 53 on every platform.** Unchanged from ADR-0070 decision 1, for the same
reason, and re-affirmed because this ADR moves the other variable.

**2. The address the resolver is published on and the machine is pointed at is discovered from the
container runtime, once per process and again at the start of every publishing transaction.**
`neko_runtime::dns::endpoint::publish_address()` answers it:

* where the runtime binds the published port on this machine — Linux, Windows — the answer is
  `neko_domain::DNS_LOOPBACK`, which is what those platforms already did and must keep doing;
* where the runtime is a virtual machine — macOS — the answer is that machine's own address, read from
  the runtime's own status output (`colima status --json`, field `ip_address`);
* where there is nothing to ask, the answer is loopback, and the readiness wait reports the mapping that
  never appeared. The fallback is a **supported** answer, not an error: turning "this build cannot ask
  this runtime" into a hard failure would refuse to start a resolver on the platforms where loopback is
  right.

The answer is remembered for the life of the process — the discovery is a process spawn, roughly fifty
times the `docker inspect` a status refresh already runs — and dropped by
`forget_publish_address()` at the two moments a fresh answer matters: `DnsService::enable`, which is
about to create a mapping, and `DnsService::guard_once`, which runs after a boot, exactly when the
runtime may have come back at a different address. A **failed** discovery is not remembered, so a
runtime that is not up yet is asked again rather than remembered as absent.

**3. The invariant is "a specific address, never a wildcard" — not "loopback".** This is the decision
ADR-0070 decision 3 got wrong, and it matters because it was the *rule* and not the *spelling* that was
doing the work. `ensure_not_an_open_resolver` (renamed from `ensure_loopback_only`) refuses `0.0.0.0` and
`::` before the container exists, and `neko_domain::is_publishable_endpoint` carries the same policy for
a discovered address — a runtime that reported a wildcard would be refused by the function that parses
its answer. A specific address is unreachable from the local network on every platform; loopback is one
such address, and the VM's own address is another.

The resolver's **HTTP** interface stays on loopback unconditionally: nothing outside this machine needs
the resolver's own control surface, and the narrower address is the better one wherever it works.

**4. The repair ADR-0070 recorded is withdrawn, and nothing replaces it.** `--port-forwarder grpc` and
the `pf rdr` anchor existed to make a loopback publication arrive. With the address as the variable they
are not needed: measurement 1 reaches the resolver with no forwarder, no privileged port and no packet
filter. `neko_platform::dns_host_port`'s macOS hints now name the runtime's own address, and
`--port-forwarder grpc` and the `com.apple/nekotui-dns` anchor are no longer named anywhere in the
product. This removes a privileged surface rather than adding one.

**5. A readiness failure is reported against the endpoint that was actually tried.** The engine probes
`self.endpoint()`, not a constant, and the failure sentence carries that endpoint. The
`HostPortState::Listening` branch no longer says "the container is reachable": it says that something
accepts a connection there, that the failed query was sent over UDP, and it names the endpoint — because
measurement 4 is the case where an accepted connection belongs to `mDNSResponder` and means nothing.

**6. The endpoint is threaded, never re-derived.** One value flows from
`DnsEffects::resolver_endpoint()` through the port mapping (`DnsRun::dns_host`), the OS write
(`apply_system(&[endpoint.ip()], …)`), both canaries, the coverage count and the reported snapshot. The
port mapping and the endpoint are read from the same `DnsRun`, so they cannot disagree; and the coverage
count compares **parsed addresses** rather than strings, because `networksetup` and `resolvectl` echo
whatever spelling was written to them.

## Consequences

**Positive.** The subsystem works on the platform it was reported broken on, with the same container,
image, port and spec. The change is confined to *where* the port is published, which is one field
(`DnsRun::dns_host`) read from one function.

**Positive.** The privilege surface shrinks. A `pf` anchor and a runtime restart are withdrawn, and the
only elevation the subsystem asks for remains the resolver change itself.

**Positive.** The rule is now stronger than the spelling it replaced. "Loopback only" would have had to
be relaxed anyway to publish on the VM's address; "a specific address, never a wildcard" is what actually
prevents an open resolver, and it holds on every platform.

**Negative, and accepted.** A discovered address is not verifiable without the runtime. The discovery is
therefore narrow by construction — one field of one runtime's status output — and its failure mode is the
supported loopback answer plus a readiness failure that names the endpoint. Every pure part of it is
unit-tested against a captured answer; the spawn itself is not.

**Negative, and accepted.** The VM's address is not loopback, so the resolver is reachable by anything
that can route to the host-only network the runtime created. That network is this machine and its VM; it
is not the LAN, which is the property the rule protects.

**Negative, and accepted.** `colima status --json` costs about half a second, which is why the answer is
cached for the life of the process rather than asked per refresh. A runtime restarted behind the
product's back is picked up at the next enable or guard pass, not immediately.

**Not verified on this machine.** Linux and Windows, where the runtime binds the published port itself.
The behaviour there is *unchanged* — `publish_address()` answers loopback, which is what
`DnsRun::from_paths` did before — and the tests assert that property on every platform, but the
end-to-end path is measured on macOS only.

## References

* `crates/neko-runtime/src/dns/endpoint.rs` — `publish_address`, `forget`, `parse_colima_status`.
* `crates/neko-runtime/src/dns/spec.rs` — `DnsRun::dns_host`, `publishing_on`, `endpoint`,
  `ensure_not_an_open_resolver`.
* `crates/neko-runtime/src/dns/engine.rs` — `endpoint`, `wait_until_ready`, `readiness_failure`.
* `crates/neko-control/src/dns.rs` — `DnsEffects::resolver_endpoint`, `Observation`, `coverage_of`,
  `snapshot_from`.
* `crates/neko-domain/src/dns.rs` — `DNS_LOOPBACK`, `endpoint_at`, `is_publishable_endpoint`.
* `crates/neko-platform/src/dns_host_port.rs` — `HostPortState`, `host_port_state`, `absent_hint`.
* `docs/architecture/dns-subsystem-decision-v1.md` — §D3, §D4 ("Порт 53"), §G3, §6.
* ADR-0055, ADR-0057, ADR-0066, ADR-0067, ADR-0069, ADR-0070, **ADR-0072**.
