# ADR-0082 — WARP is one sidecar on a computed port, and AUX listeners are free

**Status:** Accepted
**Date:** 2026-10-06

> **Superseded by [`ADR-0135`](ADR-0135-warp-is-an-ordinary-group-a-config-modal-and-a-visibility-toggle.md) (consolidation, iteration 46).** The computed `warp_port(base)` this record confirms is gone: the sidecar binds `127.0.0.1:0` and the OS chooses the port, per node (`ADR-0118`). The current model is in `ADR-0135`; the file is kept as dated history.

**Supersedes:** nothing. **Amends:** nothing — it **confirms** handbook §2.2 W2/W9 and §7.3 against the
primary source, which the handbook itself had not done.
**Introduced by:** iteration 26, answering the maintainer's WARP question
**Rules invoked:** §22.13 (WARP does not extend the server model), §22.19 (the WARP port is computed,
not configured and not taken from the AUX pool), §3.3 (multi-account WARP is a non-goal).

---

## Context

The maintainer wrote, after W-3 shipped:

> «мы изначально хотели по `w` запускать виртуальную группу типа zapret и там, видя запись warp,
> устанавливать его на выделенный aux socks порт, как мы делаем с серверами и zapret-стратегиями — но
> до конца не понимаем, как warp работает, можно ли несколько парарельных, как выбирать, как работает
> с сокс и тун он умеет».

Three questions are hiding in that: can several run at once, how is one chosen, and what can `usque` do
beyond SOCKS. None of them were answered from a primary source — the handbook describes the model this
project *chose*, and iteration 22–25 read `usque`'s source for registration but not for its modes. So the
model was in use without ever having been checked against the tool.

## What the primary source says

Read from the pinned engine's own documentation (`usque` v4.2.1, current `main` README) and its
subcommand help:

* **Modes are one tunnel exposed six ways, not six tunnels.** `socks`, `http-proxy`, `l4-socks`,
  `l4-http-proxy`, `nativetun`, `portfw`. Only `register` and `enroll` touch the account.
* **Parallel instances are technically possible and semantically pointless.** `-b/--bind` and
  `-p/--port` exist on every proxy mode, so N processes can bind N ports. But all of them read the
  **same `config.json`**: one `id`, one `access_token`, one device. That is N MASQUE tunnels for one
  registered device, which buys nothing and costs a full user-space network stack each. It is also the
  shape §3.3 forbids as a non-goal («мультиаккаунтный WARP»).
* **There is nothing to choose between instances; there is a transport to choose.** `socks` is the only
  mode that carries TCP *and* UDP, at the cost of emulating a full network stack; `l4-socks` is
  TCP-only and cheaper; `nativetun` creates a real interface and needs root on Linux and `wintun.dll` on
  Windows. What a user actually selects is the **transport** — QUIC versus `--http2` — plus the endpoint
  address the account carries. That is exactly the `VARIANTS` table in `neko-runtime::warp::variants`,
  and `ADR-0079`'s decision that a variant is a transport rather than a host is what makes it correct.

## The decision

**Keep the handbook's model, and record why, because it was never checked.** One `usque` process per
product process, one loopback SOCKS listener on `ports::warp_port(base) = base + AUX_SLOTS + 1`, one
ordinary SOCKS row `127.0.0.1:<warp_port>` in the ordinary `WARP` group.

**The maintainer's "dedicated aux socks port" is what this model already gives, and it is free.** The
WARP row is an ordinary SOCKS row, so `+` and `Shift+N` on it create ordinary AUX listeners whose
outbound is that row (handbook W9) — no WARP code, no new port pool, no new `ServerSpec`, no new
`RuntimeConnection`. That is precisely the behaviour asked for («устанавливать его на выделенный aux
socks порт, как мы делаем с серверами»), reached by not adding anything.

**A separate AUX slot for the sidecar would be a regression, and the reason is ownership.** The AUX pool
is allocated by the runtime allocator and the exit, and `neko-control` owns it (ADR-0059/ADR-0063). A
WARP port drawn from that pool would make the emergency channel's address depend on how many exits
happen to be running, and §11.3 already commits to refusing with `PortBusy` rather than auto-picking a
different port when `base+16` is occupied. A computed port outside the pool has exactly one address, for
the lifetime of the base-port setting.

**`nativetun` stays a non-goal, now for a measured reason rather than a preference.** It requires root on
Linux and `wintun.dll` on Windows, and it creates a real interface — which would compete with the
product's own sing-box TUN for the routing table on exactly the machine where WARP is needed. `socks` is
cross-platform, needs no privileges, and is the mode the whole `w` algorithm is built on.

## Consequences

* No code changes. The question was answered, not implemented — which is the outcome worth recording,
  because the next reader will otherwise assume the model was guessed.
* `socks` (TCP+UDP, full stack) stays the mode. `l4-socks` is a documented, cheaper TCP-only
  alternative for a future variant, and it is a **variant** (a transport choice with a different engine
  flag), not a new subsystem.
* `ADR-0079`'s empty `VARIANTS` table remains the single blocking item for a live `w`, unchanged in kind
  from iterations 22–25: no variant may enter the table without a recorded `warp=on` measurement.
