# ADR-0159 — a LAN-shared exit is published by the product, not assumed to be

**Status:** Accepted (iteration 59).
**Date:** 2026-10-23.
**Related:** `crates/neko-runtime/src/zapret/lan_relay.rs` (new), `crates/neko-runtime/src/zapret/mod.rs`,
`crates/neko-control/src/app.rs`, `crates/neko-control/src/zapret.rs`, `crates/neko-tui/src/state.rs`,
`crates/neko-tui/src/app.rs`, `crates/neko-tui/src/modal/mod.rs`, `ADR-0047`, `ADR-0150`, `ADR-0037`.

---

## Context

The maintainer shared a zapret exit to the network with `shift+-`. The table drew `=` (shared), the
footer said "shared to the network", and **another device could not use YouTube through
`socks5://<lan-ip>:2081`, while `127.0.0.1:2081` worked on the same machine**.

The container was asked for `-p 0.0.0.0:2081:1080`. Measured on that machine (Windows 11, carrier = a
native `dockerd` inside WSL2 Ubuntu, per `ADR-0150`):

```text
> wsl -d Ubuntu -- ss -ltnp            LISTEN 0 4096 0.0.0.0:2081 0.0.0.0:*
> netstat -ano | grep 2081            TCP    127.0.0.1:2081      LISTENING 2644
> Get-Process -Id 2644                 wslrelay  C:\Program Files\WSL\wslrelay.exe
```

The `0.0.0.0` is the **VM's** wildcard. Windows mirrors a VM listener onto the host only through WSL's
*localhost forwarding* relay, which binds `127.0.0.1` and nothing else. So the LAN address had no
listener at all and a phone's connection was refused before it reached the container. A control
experiment (a plain `python3` listener on `0.0.0.0:29999` inside the distribution) mirrored to
`127.0.0.1:29999` on Windows in the same way, which rules out anything nekotui-specific.

Measured constraint for a fix: binding a specific host address (`192.168.3.60:29998`) and the wildcard
(`0.0.0.0:29998`) both **succeed** while `wslrelay` holds `127.0.0.1:29998`.

The product had a **reporting** defect as well as a functional one: `ZapretExitRow::share_lan` is the
container's publish address, and the table and the `m` window rendered it as "reachable from the
network". That is a claim the interface was not in a position to make, which `ADR-0037` forbids.

The missing firewall prompt the maintainer noticed is a symptom of the same cause: no process on
Windows ever bound a non-loopback socket.

## Decision

**1. The product publishes the port on the host when the runtime's publish is not on the host.**

`neko_runtime::zapret::lan_relay::LanPublisher` keeps one forwarder per LAN-shared exit port. A
forwarder listens on **each LAN IPv4 address** of this machine and forwards to the exit's loopback
port, which is the path WSL already provides.

The wildcard is deliberately not used: `127.0.0.1:<port>` belongs to `wslrelay`, and a wildcard
listener beside it makes "which socket accepts a loopback connection" a platform detail — if the
wildcard won, the forwarder would dial its own listener. Binding the addresses a device can dial removes
the question entirely.

**2. It discovers whether it is needed instead of being told.**

For each address the publisher tries to bind. Three outcomes:

| Outcome | Meaning | Result |
| --- | --- | --- |
| bind succeeds | nothing was published there | our forwarder is the publication |
| bind fails **and the address answers** | the runtime published it (Linux, Docker Desktop, Podman) | recorded as `external`, no second listener |
| the exit's loopback port does not answer | the container is not really up | reported as an error, never as "shared" |

Discovering it is what keeps this free of a table of "which carrier publishes where": the sockets are
the fact.

**3. Publication is derived state, reconciled on every read.**

`AppService::zapret_exits` reconciles the publication against the exit list and stamps each row. That
makes it survive a daemon restart, a network change and a stopped container, and it means no code path
that stops an exit needs to remember to close a socket.

**4. The reachability fact travels with the row.**

`ZapretExitRow` gains `lan_endpoint` (the address a device can dial, exactly when the publication
exists) and `lan_error` (why a requested share has none). Both are `#[serde(default)]`, so an older
payload reads as "nothing is published" — the conservative direction.

Consequences on the surfaces:

* the strategies' `C` column draws `=` only when `lan_endpoint` is set, so `=` means "a device can dial
  this exit" and `-` means "only this machine can" (`ADR-0037`);
* the `m` window prints the published endpoint, and prints loopback when the share failed;
* `shift+-`'s footer says "shared to the network · `<endpoint>`" only when there is one, and otherwise
  says the share was not published and why, with the loopback endpoint beside it.

**5. The exit's two keys no longer run on the render thread.**

Both `+`/`shift+<n>` and `shift+-` hand their work to the Tokio runtime (see `ADR-0158` decision 4);
the share re-creates the container, which was the reported ten-second freeze.

## Consequences

**Positive.**

* A LAN-shared exit is reachable from another device on Windows/WSL2, which it was not before, and the
  first share may now show the Windows firewall prompt — the sign that a listener finally exists.
* The interface cannot claim a share that did not happen, and it names the reason when it did not.
* Linux, macOS and Docker Desktop keep working: there the runtime's own publish answers, the publisher
  recognises it, and no forwarder is started.
* No elevation and no firewall or system configuration is written by the product, which keeps the
  handbook's rule "the code does not open or change the firewall" intact.

**Costs and limits.**

* A forwarder is a hop: bytes are copied in the process. For a SOCKS proxy on a LAN this is negligible,
  and it is the only path that exists without elevated port proxying.
* The forwarders live in the process that owns the exits. In embedded mode they die with the TUI while
  the container keeps running; the next `nekotui zapret exit status` (or the daemon, if it is the one
  running) puts them back. This is the same lifetime the sing-box LAN listeners already have.
* A SOCKS exit is TCP-only here; SOCKS5 UDP ASSOCIATE is not forwarded, matching the current exit
  image's TCP-only contract.
* The first bind on a Windows profile that treats the network as public may be blocked by the firewall
  until the user allows `nekotui.exe`. The code cannot grant that, and the footer names the failure
  rather than hiding it.
* An exit whose LAN address changes needs the next read to rebind; the reconcile does that.

## Alternatives rejected

| Alternative | Why not |
| --- | --- |
| `netsh interface portproxy` + a firewall rule | needs elevation, writes machine-wide state, and leaves it behind if the TUI crashes; `HB` also forbids the product changing the firewall |
| Bind `0.0.0.0:<port>` on the host | competes with `wslrelay` for loopback; if the wildcard wins, the forwarder dials itself |
| Publish the WSL VM's address in the URI/QR | `172.x` is reachable from the host only; a phone has no route to it |
| Ask the user to enable WSL mirrored networking | a configuration change that requires restarting WSL, and it would break the carriers that already work today |
| Keep `share_lan` as the marker and only fix the text | the marker would still claim a reachable state the machine is not in, and nothing would make the port reachable |
| Fix the freeze only (defer the keys) | the share would still not reach another device |
