# ADR-0030: TUN and the zapret raw tier are mutually exclusive on every platform

Status: Accepted
Date: 2026-09-27

## Context

Zapret Handbook §1 п.11 settles the one interaction between the fifth runtime plane and the existing
ones:

> **Windows/Linux: явный запрет** (нельзя одновременно активировать TUN-профиль и любой raw-tier
> engine; UI/API возвращают `ErrorCode::RuntimeConflict`). **macOS: интерфейс-aware** — `zapretd`
> получает явный список исключаемых интерфейсов (наш `utunN`, если TUN активен) через флаг
> `--exclude-if` при старте/`caps`-обновлении, оба режима могут работать одновременно.

Z3 implemented the Windows/Linux half and encoded the macOS half as a *policy* value rather than an
assertion: `coordinator::tun_and_raw_tier_are_mutually_exclusive()` returned
`cfg!(any(target_os = "linux", windows))`, i.e. **`false` on macOS**, so the product permitted the
combination there. The exclusion itself was enforced in both directions through one parameterised
predicate, and Z3's record explicitly flagged that the macOS branch was the untested half.

The macOS branch rested entirely on one claim: that `zapretd` accepts `--exclude-if`. This ADR records
what happens when that claim is checked against the pinned upstream.

## The measurement

Pinned upstream: `naladwepo/zapret-for-mac` v0.2.0 (`upstream/zapret-for-mac.toml`, fetched by
ADR-0028). Three findings, each reproducible from the checkout.

### 1. There is no `--exclude-if` flag

```
$ grep -rn "exclude-if" .          # whole repository
$                                  # no matches
```

The flag set `zapretd` actually binds (`cmd/zapretd/main.go:114-136`) is: `--data`, `--strategy`,
`--transport`, `--proxy-port`, `--utun-unit`, `--iface`, `--block-quic`, `--no-exempt-root`,
`--allow-vpn`, `--verbose`, `--foreground`, `--socket`, `--socket-group`, `--anchor`, `--tun-local`,
`--tun-peer`, `--log`, `--probe-addr`, `--pf-conf`, `--hosts`, `--dry-run`. There is no interface
exclusion of any kind.

§1 п.11's macOS clause therefore describes a mechanism that does not exist in the version we ship
against. It is not merely unimplemented in our code — it is **unimplementable as written**.

### 2. The daemon's real gate is about the default route, not about interfaces

`internal/transport/divert/divert.go:436-446`, inside `resolveUplink`:

```go
if tun := tunnelDefaultIface(routes); tun != "" && !t.cfg.AllowTunnelDefault {
    return netcfg.Route{}, fmt.Errorf("divert: refusing to start: %s holds an IPv4 default route, "+
        "so a full-tunnel VPN is active. … Disconnect the VPN … or accept the "+
        "breakage explicitly with --allow-vpn", tun, tun)
}
```

So the condition the daemon acts on is "**a tunnel interface holds the IPv4 default route**", and the
escape hatch is `--allow-vpn`, whose own help text is *"run beside a split-routing VPN (direct targets
must leave through the physical uplink)"*. `cmd/zapretd/daemon.go:1103` adds a warning under the same
condition. There is a second, softer path: `transport=auto` falls back to the **proxy** transport when
the packet datapath is ruled out (`daemon.go:1116-1124`), which `addWarning`s that *"fake/rst/seqovl
ops of the strategy cannot be honoured"*.

### 3. Our own TUN profile is exactly the case that trips it

`crates/neko-runtime/src/singbox/compiler.rs:253` compiles the TUN inbound as
`"auto_route":true,"strict_route":true`. `auto_route` installs the default route through the utun, so
with a TUN profile active the predicate in finding 2 is true.

## Why the carve-out was not merely untested but wrong

Combining the three findings: on macOS with TUN active, our daemon — launched by our own plist, which
passes `--data`, `--socket`, `--anchor`, `--log`, `--strategy` and **not** `--allow-vpn`
(`neko-platform/src/zapret_daemon.rs:517-535`) — would take one of two paths, and neither is the
coexistence §1 п.11 promised:

* the `divert` transport refuses to start, and `transport=auto` falls back to the **proxy** transport,
  where a strategy's `fake`/`rst`/`seqovl` ops are silently not honoured; or
* the transport starts and re-emits steered packets on the physical link while the kernel sources
  addresses from the tunnel — the connectivity breakage the upstream error message describes.

The first outcome is the one §9.3 names as forbidden in its own words: *"Явно НЕ реализуется:
автоматический молчаливый fallback … молча включает деградированный режим, который выглядит
«работающим», но не даёт заявленного"*. The policy value that permitted the combination was
therefore licensing precisely the failure mode the same handbook forbids elsewhere.

§1 п.11's own rationale column is the tie-breaker on what to do instead. It declined interface-aware
exclusion for Windows/Linux on effort grounds and concluded *"простой запрет достаточен для MVP"*.
The same conclusion now applies to macOS, with a stronger premise: there is no interface-aware
mechanism to reach for, so the simple prohibition is not the cheap option — it is the only one.

## Decision

**The TUN plane and the zapret raw tier are mutually exclusive on every platform, macOS included.**

`tun_and_raw_tier_are_mutually_exclusive()` returns `true` unconditionally. The exclusion continues to
be enforced in both directions through the single parameterised `mutual_exclusion_error` predicate, so
neither plane can start on top of the other, and the refusal keeps reporting
`ErrorCode::ZapretMutualExclusionTun` (the code §9.6 defines for this case; the `RuntimeConflict`
divergence §1 п.11 names is unchanged and still recorded in `zapret-bootstrap-z3.md`).

The user-facing consequence is that the two controls in the header mean the same thing on all three
platforms: turning one on while the other is live is refused with a message that names the way out,
rather than silently producing a degraded datapath on one platform only.

### What is deliberately *not* decided here

A split-tunnel TUN plus `--allow-vpn` plus `--iface <physical uplink>` is a real, upstream-supported
combination, and it is the shape a future macOS relaxation would take. It is **deferred**, because it
needs design that this ADR cannot supply: which uplink to re-emit on, whether "the TUN does not hold
the default route" can be decided before the daemon starts, and what the UI shows for a strategy whose
ops the proxy transport cannot honour. `tun_and_raw_tier_are_mutually_exclusive` stays a function
rather than being inlined so that decision has a home, and the permissive branch of
`mutual_exclusion_error` stays tested so it cannot rot.

## Consequences

* macOS loses an allowance it never actually had: the mechanism was absent, so nothing that worked
  stops working. What changes is that the combination is now refused instead of silently degraded.
* One policy value on all platforms means the header control can be specified once, not once per
  platform (ADR-0031).
* The handbook §1 п.11 row is corrected in place and points here; `ADR-0027` decision 5 and
  `zapret-bootstrap-z3.md` §"macOS is interface-aware" carry correction notes, because they repeat the
  superseded claim.
* `zapret-bootstrap-z3.md`'s own note that §1 п.11's *rationale* is wrong about `--wf-tcp`/`--wf-udp`
  is a separate, still-valid finding. This ADR corrects the *macOS mechanism*, not that.
