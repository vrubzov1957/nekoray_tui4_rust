# ADR-0073: An honest empty answer is an answer, and the canary asks three different questions

Status: Accepted
Date: 2026-10-03

Relates to: **ADR-0071** and **ADR-0072**, which fixed the address and the dropped datagram and made the
canary the only thing left failing; **ADR-0066** (the resolver resolves, it does not filter);
**ADR-0037/0052** (a state is derived from observation). It concerns the §D7 step-4 canary — the direct
pass that decides whether the machine may be pointed at the resolver — and the verdict vocabulary in
`neko_platform::dns_probe` that pass is written against.

## Context

After ADR-0071 moved the resolver to the address the container runtime actually publishes on, and
ADR-0072 made a health observation spend its budget on more than one question, the resolver answered
every probe. Enabling it still failed, and the incident a user saw was:

```
canary_failed — 192.168.64.2:53 discord.com/AAAA -> NOERROR with nothing usable (no answers, or only bogons)
```

`NOERROR` is not a failure. The message was the canary's own wording for
`CanaryVerdict::Unusable`, and the verdict was wrong twice over.

### What was measured

macOS 26, Colima, the pinned AdGuard Home image, published as `192.168.64.2:53` over UDP and TCP. The
canary's six questions were sent to it directly, and the two that mattered were repeated against
`1.1.1.1` and `8.8.8.8`:

| Question | RCODE | ANSWER | AUTHORITY | Old verdict | What it is |
|---|---|---|---|---|---|
| `www.youtube.com/A` | `NOERROR` | 8 | 0 | `Ok` | correct |
| `www.youtube.com/AAAA` | `NOERROR` | 8 | 0 | `Ok` | correct |
| `discord.com/A` | `NOERROR` | 5 | 0 | `Ok` | correct |
| **`discord.com/AAAA`** | `NOERROR` | **0** | **1 (SOA)** | **`Unusable`** | **a working resolver's honest answer** |
| `example.com/A` | `NOERROR` | 2 | 0 | `Ok` | correct |
| **`nekotui-canary-check.example.com/A`** | `NOERROR` | **0** | **1 (SOA)** | **`Unusable`** | **an honest negative answer** |

1. **`discord.com` has `A` records and no `AAAA` records at all.** The answer is `NOERROR`, an empty
   ANSWER section, and `discord.com. 30 IN SOA gabe.ns.cloudflare.com. …` in AUTHORITY. That is the zone
   saying *"the name is mine and has no data of this type"*. There is nothing wrong with the resolver,
   the transport, the address or the port — the canary asked a question whose honest answer is "none"
   and called the answer a fault.
2. **`example.com` never answers `NXDOMAIN` for a name that does not exist.** `example.com` and
   `example.org` — IANA's reserved zones, served by Cloudflare — return the same empty `NOERROR` with a
   SOA. Measured identically from our resolver, `1.1.1.1` and `8.8.8.8`, so this is not a property of
   anything we run. The negative control was written to expect `NXDOMAIN` with a SOA, which means it
   **could not pass on any resolver on the internet**:

   | Name | Our resolver | `1.1.1.1` | `8.8.8.8` |
   |---|---|---|---|
   | `nekotui-canary-check.example.com/A` | `NOERROR` | `NOERROR` | `NOERROR` |
   | `zzz-4711.example.com/A` | `NOERROR` | `NOERROR` | `NOERROR` |
   | `zzz-4711.example.org/A` | `NOERROR` | — | — |
   | `zzz-4711.google.com/A` | `NXDOMAIN` | — | `NXDOMAIN` |
   | `zzz-4711.invalid/A` | `NXDOMAIN` | — | — |

   `NXDOMAIN` is what a zone returns for a name it does **not** host; an empty `NOERROR` with a SOA is
   what it returns for a name it *does* host that has no data of the type asked about. `example.com` is
   served by a zone that answers the second way for every name under it. Both are honest negatives, and
   only one of them was accepted.

### Why this is worse than a mislabelled report

The direct canary is step 4 of the enable transaction, and its failure is a **refusal**, not a warning:
the transaction returns `record_and_refuse` and the machine is never pointed at the resolver. So a
resolver that was answering every question correctly was reported to the user as unusable, and the
subsystem could not be turned on at all — the user's report was "pressing `Z` shows this and it does not
start". The second symptom had no separate cause: the header control is `Off` because the transaction
rolled back, and the next press is refused only while one is in flight, which is announced.

There is a second, quieter cost. `CanaryVerdict::Unusable` collapsed two unlike things — *"the answers
are all bogons"*, which is a forgery, and *"there are no answers"*, which may be the truth — into one
verdict, so the incident text named a fault that had not happened. A diagnostic that cannot tell a
sinkhole from a `NODATA` is the same class of defect as ADR-0070's "a timeout is not a diagnosis".

## Decision

**1. `NOERROR` with an empty ANSWER and a non-empty AUTHORITY is `CanaryVerdict::NoData`, not a
failure.** The `AUTHORITY` section is the whole of the distinction, and it is a real one: a SOA is a
zone answering, while an empty `NOERROR` with **nothing** behind it is a resolver that answered without
resolving. The second stays `Unusable`, so the verdict the fix weakens is not the one that catches
forgery. `CanaryVerdict::is_honest()` is added for `Ok | NoData`; `is_ok()` keeps its old, stronger
meaning of "this came back with addresses", and the two are separate because callers need different
things from them.

**2. The canary asks three questions, and the pass states which one each probe is.** `Acceptance` names
them, so that the demand is written at the call site instead of being inferred from a `bool`:

| Question | Probe | Accepts | Why |
|---|---|---|---|
| **Must have records** | each positive name's `A`, and the control | `Ok` only | This is the one probe that proves the resolver returns *addresses* rather than merely answering. It carries that burden so the forgery probes do not have to. |
| **Must exist** | each positive name's `AAAA` | `Ok` or `NoData` | The `AAAA` question is the forgery probe — one Moscow provider forged only `AAAA`, and a canary that asked only `A` would have seen success — and a name need not have `AAAA` records at all. A forged `AAAA` is still caught: it is a bogon address or `NXDOMAIN` with `aa`, and neither is `NoData`. |
| **Must not exist** | the negative control | `Ok` only | `Ok` here means an honest negative answer, and both shapes of it are accepted. A resolver that answers a name that cannot exist with **addresses** is inventing them, and is still refused. |

The asymmetry between `A` and `AAAA` for the same name is deliberate and is the fix: every positive name
here has `A` records, so an empty answer to the `A` question is a fault, while an empty answer to the
`AAAA` question may be the truth. Requiring a usable `AAAA` for `discord.com` was requiring a lie.

**3. The `A` question keeps the document's letter where the document is satisfiable.** §D7 step 4 says a
direct query for a blocked name must come back `NOERROR` with addresses that are not bogons. That is
still exactly what is demanded of the `A` probes and of the control. What is dropped is the extension of
that demand to a record type a name need not have — and it is recorded as a departure, not argued away.

**4. `doctor` reports an honest empty answer as `ok`, with the sentence that says why.** The diagnostic
path shares the verdict vocabulary, and a line reading `not ok — no records of this type` would send a
user to look for a fault in a resolver that answered correctly.

**5. The names are not changed.** `discord.com` is kept as the second positive name, because the reason
it is there is right: it is a blocked site that is not a second `youtube.com`. A canary built on "this
name has `AAAA` records today" would be the same defect with a longer fuse — a name loses its `AAAA` and
the subsystem silently stops being enableable again.

## Consequences

**Positive.** The resolver can be enabled. Measured after the change, `nekotui dns doctor` reports all
six probes `ok`, including `discord.com/AAAA` — *"NOERROR with no records of this type — the name exists
and has none, which is an answer rather than a fault"* — and the negative control.

**Positive.** The verdict vocabulary now separates a forgery from an honest emptiness, so the incident
text a user reads names the thing that actually happened. `Unusable` no longer covers "there were no
answers at all".

**Positive.** The negative control is no longer unsatisfiable. It had been asserting a property of
`example.com` that `example.com` does not have, and it would have failed on every resolver on the
internet; the fix is a measurement, not a loosening.

**Negative, and accepted.** A resolver that *suppresses* `AAAA` by answering `NoData` is not detected by
the `AAAA` probe. The forgery the probe was added for — a fabricated `AAAA` — is still caught, and the
suppression case is caught elsewhere: the control must still return real addresses, and step 8 resolves
both positive names through the operating system, where a `NODATA` for `www.youtube.com` fails the
transaction. The gap is real and it is one case wide.

**Negative, and accepted.** `NoData` is a weaker verdict than `Ok`, and a caller that wanted addresses
must now say so. That is the point — the two demands are different demands — but it does mean the
verdict is no longer self-evidently "usable", which is why `is_ok` and `is_honest` are named apart
rather than one being renamed.

**Not fixed here, and recorded.** The negative control still relies on a name under `example.com`, which
answers `NODATA` rather than `NXDOMAIN`. A name under `.invalid` — reserved by RFC 6761 and measured to
return `NXDOMAIN` — would exercise the other shape of honest negative. It is left for a later pass
because both shapes are now accepted and the control's job, which is catching invention, is unchanged.

## References

* `crates/neko-platform/src/dns_probe.rs` — `CanaryVerdict::NoData`, `is_honest`, `judge_positive`,
  `judge_negative`.
* `crates/neko-control/src/dns.rs` — `Acceptance`, `canary_pass`, `judged`, `CANARY_POSITIVE`,
  `CANARY_CONTROL`, `CANARY_NEGATIVE`, `raw_query`.
* `scripts/verify-static.py` — `check_dns_subsystem()`, the invariant "an honest empty answer is an
  answer, and the two questions that need addresses still get them".
* ADR-0037, ADR-0052, ADR-0066, ADR-0070, ADR-0071, ADR-0072.
* RFC 1035 §4.1.1 (RCODE and the AUTHORITY section), RFC 2308 (negative caching: `NXDOMAIN` and the
  `NODATA` response), RFC 6761 §6.4 (`.invalid`).
