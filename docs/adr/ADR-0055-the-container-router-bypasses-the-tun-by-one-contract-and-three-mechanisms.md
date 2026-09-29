# ADR-0055: The container router's traffic leaves by the physical interface, by one contract and three mechanisms

Status: Accepted
Date: 2026-09-29

Amends: **ADR-0054**'s Decision 3, which concluded from a measurement that macOS could not express the
bypass. The measurement was right and the conclusion was wrong: the rule was loaded into an anchor
`/etc/pf.conf` never evaluates. Its Decisions 1 and 2 are superseded in form — the flag is gone and the
compiler's half is unchanged — and Decision 3's *intent* (a platform that cannot honour the bypass says
so) is kept and generalised.

Supersedes: the host-engine `pf` steering rule of **ADR-0029** as the only `route-to` this product
installs. That one routed a *process's* traffic at a `utun` that died with its daemon and needed a guard
to bound the window it could black-hole; this one routes the *container runtime's* network at the
physical interface and needs no guard. The two are not the same rule and must not be confused.

Extends: **ADR-0037** and **ADR-0052** — the interface must not claim a datapath it is not on. The
label ADR-0054 added is kept; what changes is that it is now driven by which mechanism is in force
rather than by a constant.

## Context

ADR-0054 measured the loop and named it correctly: a zapret exit is a container, its outbound socket
leaves through the container runtime's network, the **host** performs the route lookup for it, and a TUN
plane with `auto_route` holds a `/1` split default route that matches everything routable. The exit's
traffic enters the tunnel, the tunnel terminates its TCP, and the strategy's desync — which `nfqws`
applied to a connection it is not the end of — stops at the tunnel. The exit reads as running and steers
nothing.

It then concluded that macOS could not express a bypass, on this evidence:

> a `pf` anchor with `pass out quick route-to (en0 192.168.3.1) from 192.168.64.0/24 to any` was
> installed and verified loaded (`pfctl -a nekotui-test -s rules`), and the exit's egress was measured
> unchanged

Every word of that is true. `pfctl -a nekotui-test -s rules` does print the rules back. What it does not
do is show that anything evaluates them, and nothing did.

**`/etc/pf.conf` on macOS references exactly two anchors**, `com.apple/*` and
`com.apple.internet-sharing`. An anchor outside those namespaces is a place rules can be written and
never a place they are read. `nekotui-test` was such a place. "Verified loaded" was a true statement
about the wrong question — the same class of mistake ADR-0037 and ADR-0052 exist to prevent, made about
a firewall instead of a UI.

Measured on the machine this was written on, with the same rule under `com.apple/nekotui-tunbypass`:

| what was measured | egress address |
| --- | --- |
| the host, an ordinary request | `95.164.91.98` — the tunnel's exit |
| the host, bound to the physical `en0` | `178.234.254.192` |
| the exit's published SOCKS port, no rule | `95.164.91.98` |
| the exit's published SOCKS port, rule loaded under `com.apple/nekotui-tunbypass` | `178.234.254.192` |
| the same, after `pfctl -a com.apple/nekotui-tunbypass -F all` | `95.164.91.98` |

The last three rows are the finding: the rule works, and it works where it is evaluated. Two further
measurements decided the rule's exact shape and are recorded in Decision 3.

## Decision 1 — the contract is one, the mechanism is one per platform

The container is a Linux container on every host; the loop is a property of the **host's** routing. So
the fix cannot be shared, only its contract. `neko_platform::tun_bypass` is the one place that says
which mechanism a platform offers:

| host | mechanism | who applies it | privilege |
| --- | --- | --- | --- |
| Linux | `sing-box`'s `exclude_interface`: traffic arriving on the container bridge is not routed into the TUN | the TUN's own configuration | none beyond the TUN's own |
| macOS | a packet-filter `route-to` rule: the container router's traffic is sent to the physical interface **before** the TUN's routes are consulted | the host's firewall, whose lifetime is the TUN slot's | root |
| Windows | none this product installs | — | — |

Linux's is **declarative** and belongs to the TUN; macOS's is **imperative** and belongs to the host's
lifetime. That difference is why they cannot share an implementation, and why the shared thing is a
`BypassMechanism` rather than a function.

Windows is named rather than omitted. `is_effective()` is `false` there, so the `m` window keeps saying
`· through TUN` — which is true — instead of showing a running strategy over a tunnel. That is
ADR-0054's Decision 3 kept, with the mechanism as the input instead of a constant.

## Decision 2 — `in`, not `out`; `to !{ … }`, not `to any`; `no state`

The rule, as it is installed:

```text
pass in quick on bridge100 route-to (en0 192.168.3.1) inet from 192.168.64.1/24 \
    to !{ 192.168.64.1/24, 192.168.3.202/24 } no state
```

Three details are load-bearing, and each was measured rather than reasoned about:

* **`in`, not `out`.** The container router's packets are *forwarded*, and a forwarded packet is matched
  on its way in — before the route lookup that would send it to the TUN. The `out` form was measured to
  break the exit's connectivity outright: by the time it matches, the packet is already leaving by the
  tunnel, so the rule's own `on` interface is the wrong one.
* **`to !{ … }`.** A rule with `to any` also redirects the container router's traffic to the **host
  itself**, and the host is where that network's resolver lives. The machine measured lost its own DNS
  with the bare form while the exit still worked, because a SOCKS client that resolves names itself
  never noticed — `colima ssh curl` returned exit status 4 while the exit's own requests succeeded. The
  excluded set is every network this machine holds an address on (`neko_platform::net::host_networks`):
  the destinations that need no router.
* **`no state`.** The rule makes a routing decision and keeps nothing. A state entry would make the
  rule's own removal leave established connections pinned to the physical interface — the "a rule
  outlives the process that wrote it" failure ADR-0029 records for the retired host-engine track.

`source` is the **container router's** network as the host is numbered on it (`192.168.64.1/24`), not
the container subnet the VM NATs from (`192.168.64.0/24`), because that is the address the forwarded
packet carries by the time the host sees it. Both come from
`neko_platform::net::container_router_networks`, which is the same enumeration the Linux mechanism
consumes, so the two platforms cannot disagree about which interface is a container runtime's.

## Decision 3 — the anchor's name is inside `com.apple`, and that is the whole fix

`ANCHOR` is `com.apple/nekotui-tunbypass`. Not because it is *about* Apple, but because `com.apple/*` is
the only namespace `/etc/pf.conf` evaluates, and it is how third-party tools have always injected rules
on macOS without editing the system's own file. The module's own test asserts the prefix, so a future
rename that leaves the namespace fails at `cargo test` rather than at a live measurement.

The leaf is stable across runs, so a rule left by a killed process is **replaced** by the next one
rather than accumulating. Flushing before loading is what makes that true: a rule from a previous run
names a gateway and a subnet set that were true then.

## Decision 4 — there is no guard, and the reason is the rule's shape

ADR-0029's steering rule carried a `route-to` at a `utun` that died with its daemon, so a hard kill
black-holed traffic in the strategy's port window, and a `launchd` guard existed to bound that window.

This rule is the opposite shape. While it is in force the container router's traffic leaves by the
physical interface, which is what the exit wants anyway; the only way it goes wrong is a machine that
changes networks while it is installed, and the answer to that is the next reconcile, not a daemon. A
machine whose rule is missing has a tunnel-captured exit — the behaviour this product had before any of
this — and that is strictly better than the alternatives to a guard (refusing to start the TUN the user
asked for, or a second privileged process to watch the first).

## Decision 5 — it is reconciled, not wired into a start/stop pair

The TUN slot is stopped from four places: a plan that no longer has one, a replacement, a detected
process exit, and the shutdown path. A rule whose removal is wired into only some of them is a rule that
outlives the plane it was written for, and the failure is invisible — the machine's container traffic
quietly stops using a tunnel that is no longer there.

So `coordinator::sync_container_bypass` asks the **state** and every caller may ask it as often as it
likes. It is asked on the fast path, immediately after the TUN slot is applied and before the snapshot
that reports it ready, so the interface never shows a TUN whose bypass is not yet in place; and from the
500 ms health tick, which is what catches the paths that stop the TUN without going through a plan.

Two things make asking often cheap and correct:

* The tick's work is skipped until something it watches changes — whether the TUN is up, and which
  container routers exist. The second is the one that matters: a TUN started before the container
  runtime has no bridge to name and therefore no rule to write, and no transition of the TUN's own
  would ever notice the runtime appearing. Watching the router set is what makes the retry unnecessary
  to schedule. Without it, a TUN whose runtime never starts would run `pfctl` twice a second.
* The watch records only **successful** reconciles, so a step that failed is retried by the next caller
  — which is what lets the shutdown path still try when the tick's attempt is the one that failed.

A failure to install is logged and **not** returned to the user as a failed apply. The TUN they asked
for is up and working, and the cost of a missing rule is a tunnel-captured exit, which is the behaviour
before this ADR.

## Decision 6 — the interface says which mechanism, not whether a flag is set

`neko_runtime::singbox::bypass::is_in_force()` is the question the `m` window asks, and it is not the
same statement as `mechanism()`. Two of the three mechanisms are facts about the platform; the packet
filter is a fact about **this run**, because the rule is installed by the TUN slot and dies with it. So a
machine whose rule could not be loaded answers `false` and the window keeps saying `· through TUN`, which
is the truth about that datapath.

The window names the **reason** rather than reducing it to a boolean, because the two ways to be
captured call for different actions: "this platform has no mechanism" is a fact nothing the user presses
will change, while "the packet-filter rule is not installed for this run" is a fact about this run and
is worth acting on. One sentence for both would send half the users looking for something that is not
there.

`ZAPRET_EDGE_BYPASSES_TUN` is **gone**. Its only effect was to restore a measured defect, and with a
mechanism per platform there is no machine on which the loop is the right answer. A switch that can only
make the product worse is not a setting.

## Consequences

**Positive.** On macOS and Linux an exit's traffic leaves through the physical interface and the
strategy's desync reaches the network, which is what an exit is for. The mechanism is named per platform
in one place; the rule's shape is a value that is built and tested without a firewall; and the interface
reports which mechanism is in force rather than a boolean that could only ever be one of two things.

**Negative.** The macOS rule is scoped to the **container runtime's network**, not to one container. A
machine that runs unrelated containers and expects *those* to use the product's TUN will find they no
longer do while a TUN is up. That is the price of a rule that names an interface and a source subnet
rather than a process, and it is the same price the Linux mechanism pays — `exclude_interface` excludes
the whole bridge. It is recorded rather than mitigated because a process-scoped rule on macOS would mean
`pf` matching on a uid or a socket, which is not something this product can express.

**Negative.** Windows is designed for and not implemented. The contract is stated, `mechanism()` answers
`Unsupported`, and the interface tells the truth; a Windows mechanism (`WinDivert`-based steering, or
`--network host`-equivalent routing) is not attempted here.

**Neutral.** The Linux behaviour is unchanged in substance: `exclude_interface` is still what carries it,
`tun_exclude_interfaces()` still resolves it, and the compiler is still a pure function that is told what
to exclude. What changed is that the gate is the mechanism rather than a flag that also had to be on.

## References

* `crates/neko-platform/src/tun_bypass.rs` — `ANCHOR`, `BypassMechanism`, `mechanism()`,
  `is_effective()`, `RouteToRule`, `rule_set()`, `rule_document()`, and the module documentation with
  the measurements.
* `crates/neko-platform/src/net.rs` — `container_router_networks()`, `host_networks()`,
  `default_gateway_v4()`, `lan_interface()`, and the two route-table readers with their tests.
* `crates/neko-platform/src/elevation.rs` — `TunBypassCommands` and `tun_bypass_commands()`, the
  privilege boundary the rule is loaded through.
* `crates/neko-runtime/src/singbox/bypass.rs` — `mechanism()`, `is_in_force()`,
  `tun_exclude_interfaces()`, `packet_filter_document()`, and the correction of ADR-0054's claim.
* `crates/neko-runtime/src/coordinator.rs` — `sync_container_bypass`, `BypassWatch`, `run_step`, and the
  three call sites.
* `crates/neko-tui/src/modal/mod.rs` — `exit_capture_reason` and the sentence the `m` window prints.
* ADR-0054 (the measurement this corrects), ADR-0029 (the retired host-engine `route-to`, whose guard
  this decision explains the absence of), ADR-0041 (the container exit placement; never
  `--network host`), ADR-0037 / ADR-0052 (do not claim a datapath you are not on), ADR-0053 (the
  interface enumeration), ADR-0056 (the privilege the macOS mechanism needs).
