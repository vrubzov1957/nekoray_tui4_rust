# ADR-0167 — the DNS flood is a log level, not a routing defect

**Status:** Accepted (iteration 63).
**Date:** 2026-10-24
**Related:** `ADR-0164` (a bridge's name is resolved through the tunnel), `ADR-0066`…`ADR-0075` (the
resolver subsystem), `docs/working/nekotui-rs-iteration-63-working.md` §2 and §6.

---

## Context

**The report.** A screenshot of the log panel (`logs-dns.png`) with `dns: lookup succeed for
www.gstatic.com: 142.251…` lines arriving every few seconds, and the question that comes with it: did
the iteration-62 `resolve` rule break the resolver's cache and send a query to the server per
connection?

**What the engine does.** Read from the pinned 1.14.3 mirror:

* `route/route.go::actionResolve` calls `r.dns.Lookup(...)` with `DisableCache: action.DisableCache`,
  which is **false** unless the rule asks for it. Our rule does not.
* `dns/client.go` keeps a `freelru` cache sized `max(options.CacheCapacity, 1024)`, consults it before
  any exchange, and logs `cached`/`exchanged` per record.
* `dns/router.go::Lookup` logs `lookup succeed for <domain>: <addrs>` at **info**, once per call —
  including the calls answered from the cache.

So the flood is one line per *resolution*, not per query to the server, and no configuration can quiet
it: the line is `InfoContext`, and `"level": "warn"` would silence every other informational line the
file log is worth having (`outbound connection`, `inbound connection`, the engine's own verdicts).

**Measured, not argued** (bundled sing-box 1.14.3, one SOCKS inbound with our `resolve` rule, ten
requests to one name through `--socks5-hostname`):

| `dns` block | `lookup succeed` | `dns: exchanged …example.com` |
| --- | --- | --- |
| `cache_capacity: 4096` (ours) | 10 | **2** (one AAAA, one A) |
| `disable_cache: true` (control) | 10 | **19** |

Ten resolutions cost two upstream exchanges with the cache and ten without, and the `lookup succeed`
count is identical in both runs. The cache was never broken; the panel was simply showing a line per
connection.

## Decision

**1. The two per-query lines are demoted to `debug`, once, at capture.**

`neko_control::runtime_log_level` is the single place a runtime line gets a level. It now recognises
`lookup succeed for ` (`dns/router.go`) and `found process path` (`route/process_cache.go`) — both
`InfoContext`, both per connection — and returns `debug` for them.

The check runs **after** the error and warn tests, so a failing lookup keeps its level: `lookup failed
for` is not chatter. `runtime_log_level_tests` pins both halves.

**2. `debug` is not drawn in the panel, and the file log keeps everything.**

The interface drops `LogLevel::Debug` when it appends a batch (`visible_in_log_panel`). This is a
display decision and it is deliberately made in the interface, not in the bridge: the level is decided
once where the line is captured, the record keeps every line, and a panel of 5000 lines that fills with
one entry per DNS query is a panel nobody can read.

**3. The emitted resolver document states its cache.**

`compile_dns` and the AUX document now write `"cache_capacity": 4096` and never `disable_cache`. The
field cannot make the cache smaller (the engine floors it at 1024) — it is written so the next reader,
and the next person to touch the `resolve` rule, can see in the config that the answers are cached.
`no_emitted_resolver_document_disables_its_cache` asserts both halves for all four connection shapes.

## Consequences

* The panel stops showing a line per DNS query; the file log still has every one of them, at `debug`.
* The routing architecture of iteration 62 is **kept**: it is correct, and the measurement is the
  evidence rather than an opinion.
* A future sing-box that renames either string shows up as a test that no longer demotes, which is the
  failure mode this decision is willing to have.
* A user who wants the chatter on screen can read the file log; there is no in-product toggle, and
  adding one would be a different decision (it would need a persisted preference and a key).
