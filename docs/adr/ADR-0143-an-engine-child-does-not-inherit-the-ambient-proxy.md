# ADR-0143 — an engine child does not inherit the ambient proxy

**Status:** Accepted (iteration 52).
**Date:** 2026-10-12
**Related:** `ADR-0057` (a child never inherits the terminal), `ADR-0117` (spec-driven sidecars),
`ADR-0118` (the port comes back), `ADR-0137` (the measurement through a chain).

---

## Context

Every engine this product starts is a network program, and every one of them is started with the
parent's environment. For three of them that is not harmless: `usque`, `xray` and `sing-box` are Go
programs, and Go's `net/http` consults the ambient proxy configuration for outbound connections of its
own unless it is told not to.

That is a *user* convenience for a command-line tool and a **defect** for a sidecar, because the
product already owns the child's configuration completely: it writes the config file, it writes the
argv, and it decides where every dial goes. A variable the user set for an unrelated reason — a
corporate proxy in a login shell, a terminal profile, a wrapper script — must not be able to move the
sidecar's traffic. When it can, three things go wrong at once and only one of them is visible:

* the sidecar dials somewhere the product did not choose;
* the resulting failure names the wrong thing (see the measurement below);
* and the traffic that *would* have gone through the tunnel goes through a proxy nobody asked for,
  which is a leak rather than a misconfiguration.

### The measurement that put this in the product

`usque`'s HTTP/2 transport is built with `http.ProxyFromEnvironment` (`api/masque.go:235` in the
pinned `v4.2.1`, commit `6aa03fc`). On a host with `HTTPS_PROXY` set, `usque --http2` dials the
**proxy** instead of Cloudflare; the TLS handshake terminates at something that does not hold the
pinned key, and the engine reports:

```
x509: no valid chains built: remote endpoint has a different public key than what we trust in config.json
```

Measured on this machine against the production catalogue's single `Usque` node: with the variable set
the engine reports the message above; with it unset the same account proceeds to the MASQUE handshake
and fails later, for the real reason (see the iteration-52 report, item 1). The same account, the same
minute, two different failures — the first one is entirely ours.

The environment is not exotic. This agent's own shell sets `HTTP_PROXY`/`HTTPS_PROXY`, and so does any
machine where the user launched the interface from a terminal that has one. A product whose WARP node
silently dials a proxy because of how the terminal was configured is a product with an unexplained
failure mode.

## Decision

**1. The list lives in `neko-platform`, once.** `neko_platform::process::PROXY_ENVIRONMENT` holds the
eight names Go reads on Unix, in both spellings:

```
HTTP_PROXY  http_proxy  HTTPS_PROXY  https_proxy  ALL_PROXY  all_proxy  NO_PROXY  no_proxy
```

`NO_PROXY` is on the list because it is a *modifier* of the same decision: a child that is told "these
hosts bypass the proxy" is still a child whose dialling is a function of the environment.

**2. Two helpers, one list.** `neko_platform::process::without_proxy_environment` for synchronous
children and `neko_runtime::engine_env::without_proxy_environment` for `tokio` ones. The split is
forced by the crate graph, not chosen: `neko-platform` is the synchronous platform layer and does not
depend on `tokio`. The list is not duplicated — the async helper reads the platform constant, so the
two cannot drift, and a test asserts the length so a name added to one spelling without the other is
caught.

**3. `env_remove`, not `env_clear`.** Clearing the whole environment is the tidier statement of intent
and the wrong one: on Windows a child with no `SystemRoot` or `PATH` can fail to load its own DLLs, and
every engine here is dynamically linked. The measured defect is narrow — a proxy variable changing a
dial — so the fix is narrow, and the platform keeps everything it needs.

**4. Applied at every spawn site**, not at a convenient one: `neko-runtime`'s sing-box supervisor, the
Xray sidecar, and the WARP sidecar (`neko-runtime/src/warp/engine.rs`, `neko-runtime/src/xray/mod.rs`,
`neko-runtime/src/supervisor.rs`).

## Consequences

* **The rule is now "we own the child's environment as far as the child's dialling is concerned."** A
  future engine that reads a *different* ambient variable — a `GODEBUG`, a `SSL_CERT_FILE` — is not
  covered by this decision, and that is deliberate: the list is the set of variables measured to move a
  dial, not a guess at every variable that could. The next one arrives with its own measurement.
* **A user who *wants* the engine to use a proxy cannot express it through the environment.** They can
  still express it through the product's own configuration, which is the only place a dial should be
  decided, and which is where a `dialerProxy`/`detour` already lives (`ADR-0137`).
* **`neko-platform` gained a `#[cfg(test)]` module.** It had none; the two tests there are the control
  (`a child that is given the variables sees them`) and the property (`a child that was stripped
  receives none`). The control is not decoration — without it the property test would pass on a machine
  where the variables never reached a child at all, which is a test that cannot fail.
* **The measurement rig had to do the same thing** (`scripts/chain-matrix.py` strips the variables at
  import and gives every child `env={}`), and that is not a coincidence: the rig is a second, independent
  caller of the same engines, and it met the same defect first. A harness that reproduces a product bug
  is how the product bug was found.
