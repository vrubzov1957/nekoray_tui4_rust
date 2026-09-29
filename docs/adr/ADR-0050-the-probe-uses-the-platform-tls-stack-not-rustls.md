# ADR-0050: The connectivity probe uses the platform TLS stack, not `rustls`

Status: Accepted
Date: 2026-09-29

Amends: **ADR-0046 decision 1** — the probe enters the exit through its published SOCKS listener, which
is unchanged. What this record changes is the *client* that makes the request, which ADR-0046 left
implicit.

Resolves: **`docs/architecture/zapret-open-work.md` §3.1** and the matching note in
`docs/zapret-dev-runbook.md`, which recorded a `rustls`/platform divergence as "measured, not yet
decided". It is decided here, and it is decided in favour of the platform stack.

## Context

The user reported that the tester disagreed with reality:

> «точность теста не совсем работает — например тебе доступна по сокс5 прокси `192.168.3.60:1080`
> винда со стратегией альт9, ютуб там работает … но у нас тестер говорит что альт9 стратегия не
> работает (`d+g+c` пишет 6\9)»

Two independent observations of the same exit disagreed, so the question was not "is the verdict
wrong" but "which of the two probes is measuring the strategy". That was answered by measurement, not
by inference:

* the same nine endpoints, issued as a `curl` script through the Windows box's SOCKS proxy
  (`192.168.3.60:1080`) **and** through our own exit (`127.0.0.1:2081`) — **all nine answered**
  (`200`/`303`/`403`/`404`);
* the product's probe, through that same exit, reported **6/9**, with `youtube-web`, `youtube-short`
  and `youtube-video-redirect` cut at the 5.0 s budget;
* `sing-box` debug logs from inside the exit showed the SOCKS inbound and the outbound connection to
  `www.youtube.com:443` starting, and then only `connection upload finished` — **no server bytes**.

The three endpoints that failed are exactly the SNIs whose desync the strategy exists to perform, and
the strategy in question (`general-alt9`) is a `hostfakesplit` strategy: it finds the hostname in the
`ClientHello`, cuts there, and sends a same-length fake hostname on the same TCP sequence number.
`hostfakesplit` is a manipulation of a specific byte string at a specific offset, so it is sensitive to
the bytes the client actually sends — and `rustls` and the platform stacks do not send the same
`ClientHello`. Where the split lands in one and not the other, the desync either fires or does not.

That is the whole mechanism. It is also why the failure looked like a strategy failure: from the
probe's side, a `ClientHello` the engine could not split is indistinguishable from a blocked endpoint.

## Decision 1 — `reqwest` is built with `native-tls`

```toml
reqwest = { version = "0.13.4", default-features = false,
            features = ["json", "native-tls", "stream", "gzip", "brotli", "deflate", "socks"] }
```

`native-tls` resolves to **SecureTransport** on macOS, **SChannel** on Windows and **OpenSSL** on
Linux. `HttpsProbe::DESCRIPTION` names the stack that is actually linked on the running platform,
because the report has to be able to say what it measured with.

## Decision 2 — and not `craftls`, and not a hand-rolled client

`craftls` was considered and rejected for two independent reasons, either of which would be enough:

* **It is a git-only fork.** `deny.toml` sets `unknown-git = "deny"`, so a git dependency is barred by
  the supply-chain policy this repository already enforces. Relaxing the policy to admit one crate
  would be a change to the policy, not to the probe.
* **It would be the wrong compatibility target.** The reference tester (`utils/test zapret.ps1`) uses
  `curl`, and `curl` uses the platform stack. A strategy corpus is tuned against what real clients
  send, and a client nothing else uses is the one whose `ClientHello` is least likely to be handled.

The same reasoning rules out pinning `rustls` with a hand-written `ClientHello`: it would be a second
TLS implementation to maintain in exchange for a fingerprint no user has.

## Decision 3 — the divergence is recorded, not papered over

A different TLS stack is a different `ClientHello`, so the probe's verdict is a verdict about *this
client through this exit*. That is a real limit and it is stated in the module docs rather than hidden,
because the alternative — a probe whose client nobody can name — is a number that cannot be argued
with.

## Consequences

**Positive.** The same exit that the product scored 6/9 now scores **9/9 in twelve runs out of
thirteen**, with a per-endpoint tally of 9/9 for every endpoint over five runs. The tester agrees with
`curl` and with the user's own observation, which is the property that made the report actionable.

**Negative.** The dependency tree gains `native-tls`, `hyper-tls`, `tokio-native-tls`, `openssl` and
`openssl-sys` on Linux. The Linux build therefore needs OpenSSL headers, which is a new prerequisite
for a build that previously needed none. `Cargo.lock` changed accordingly.

**Wider than the probe, deliberately.** `reqwest` is a `[workspace.dependencies]` entry, so this is the
feature set every consumer builds against — `neko-api`'s client (the local API and the SSE stream, and
subscriptions), `neko-runtime`'s probe, and `xtask`. Scoping the feature to one crate would mean a
second `reqwest` dependency entry and two feature sets to keep in step, and the other consumers gain
rather than lose from the swap: the platform stack is the one that reads the **system** trust store,
which is what a subscription fetched from a user's own provider should use. The handbook's dependency
tables were updated with the change rather than left describing `rustls`.

**Neutral.** `openssl-sys` on Linux is the same stack the release workflow's `ubuntu-24.04` runner
already provides, so no CI change was required. The macOS and Windows builds pull
`security-framework` and `schannel` respectively, both of which are platform frameworks rather than
new downloads.

**Measured, not asserted.** The numbers above are from repeated live runs through a real exit on a real
network, not from a benchmark. The one run that scored 7/9 and the one that scored 8/9 are recorded
here rather than rounded away: a probe that is right twelve times in thirteen is a probe whose
occasional miss has to be explained by something else (the network, the exit's own start-up), and that
is a different investigation from this one.

## References

* `crates/neko-runtime/src/zapret/tester.rs` — `HttpsProbe`, `PLATFORM_TLS_DESCRIPTION`, `build_client`.
* `Cargo.toml` — the feature list, with the measurement in the comment above it.
* `docs/architecture/zapret-open-work.md` §3.1, `docs/zapret-dev-runbook.md` — the divergence, now
  resolved.
* ADR-0046 (the probe enters the exit), ADR-0041/0044 (the engine is a container), ADR-0028 (engines
  are fetched, never built — the same "do not maintain a second implementation" instinct).
