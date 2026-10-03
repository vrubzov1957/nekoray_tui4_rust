# ADR-0066: The resolver is an encrypted intermediary, not a bypass

Status: Accepted
Date: 2026-10-03

Relates to: **ADR-0031** and **ADR-0028** (an artefact we do not redistribute is fetched by its owner, not
shipped by us), **ADR-0037** and **ADR-0052** (the interface must not claim a state it is not in),
**ADR-0041** (a subsystem runs in a container whose netns is the scope). This ADR is about what the
subsystem **is**, which is the thing every later decision about it is derived from.

## Context

The complaint that produced the whole track is that YouTube does not open on a machine where the
provider both blocks the traffic and lies about the names. Two levers already exist and the user
measured both: Zapret's raw tier and the TUN plane each unblock part of it, independently of each other.

A third lever is orthogonal to both, and it is the one nobody had pulled: **the transport of name
resolution**. A plaintext query to the provider's resolver is a document the provider reads and may
rewrite — the forged-answer case (`NXDOMAIN` with the authoritative bit set, or an address in a bogon
range) is not a blocked packet but a wrong answer that arrives looking correct. A resolver reached over
TLS or HTTPS cannot be rewritten in flight, and its answers are not the provider's.

The temptation, and the reason this ADR exists, is to call that "unblocking". It is not, and a product
that says so is lying in a way that costs the user real time: a name that resolves correctly still
travels through a DPI box, and a user who believes the DNS subsystem is a bypass will conclude that
Zapret and the TUN are broken when the page still does not load.

## Decision

**1. The subsystem's purpose is stated as a change of intermediary, and never as a bypass.** The button
is `DoT/DoH` — named after its **transports**, which is the one fact the key and the colour cannot carry,
and named after *both* of them because the config uses both at once (see ADR-0071 and the seed config);
what it does is move name resolution from the provider to an encrypted resolver. It changes
*who sees the names*. It changes nothing about whether a middlebox sees the traffic. Both sentences are
part of the interface, not of the manual: the successful enable says them (see 4), and
`neko-runtime/src/dns/mod.rs` states them at the top of the module.

**2. It is a bonus subsystem, and the code is arranged so that it cannot become a dependency.** A
machine that never prepares it is a complete installation. Concretely: it owns no AUX slot and no SOCKS
channel; it is not started by any other subsystem; `neko-runtime`'s resolver reaches for nothing in
`zapret` except `carrier`'s generic container primitives, which were **added** for it rather than
changed; and its ecosystem preparation is best-effort everywhere it appears — a failure is reported with
the command that retries it and does not fail an install (`install-zapret.sh`, `net-ctr-setup`).

**3. It resolves names; it does not filter them.** `filtering_enabled: false` in the seed config, and the
test that pins it. The promise of a control called "unblock DNS" is that lookups stop being rewritten —
not that some of them start being refused. An ad-blocking tier would be a second switch with its own
false-positive story ("why does this site not open"), and shipping it under the same button would make
the first promise unverifiable.

**4. The trade is disclosed at the moment the user causes it.** Enabling points the machine's resolver at
a resolver whose operator — Cloudflare, Quad9, whoever the sweep chose — now sees every name the machine
resolves. That is a real transfer of visibility to a different party, and the successful enable says so in
as many words, because that is the one instant it is a fact about a change rather than a paragraph nobody
reads.

**5. Privacy posture, by default and not by option.** The query log is in memory only
(`querylog.file_enabled: false`): a resolver that persists every name a machine looked up is a file worth
seizing. Safe browsing, parental control and safe search are off — they are the filtering in 3 under other
names. `--no-check-update` comes from the image's own pinned `CMD`, so the container cannot reach out on
its own behalf. The API and UI bind to **loopback only, with authentication**: the seed config carries a
generated password stored as a bcrypt hash, because a loopback service without a password is reachable by
every process on the machine, and this resolver has a documented history of CSRF-class defects.

**6. The image is pulled by its owner and never redistributed by us.** AdGuard Home is GPL-3.0, which is
the same licensing posture ADR-0031 established for the zapret engine and ADR-0028 for the engines: the
bytes are acquired by the machine that will run them, from the copyright holder's own release, and
`install.sh` acquires nothing of this. The pin is a **digest** and not a tag, because the seed config is
written against this image's configuration schema — a re-tagged version reaching a user would be a config
written for a different document.

## Consequences

**Positive.** Names can be resolved when the provider lies about them, and that is true regardless of the
state of Zapret or the TUN — which is the property that makes the subsystem worth having as a third
lever rather than as a fourth mode of the other two.

**Positive.** Because the purpose is stated as transport, the honest sentence is available in advance:
"the resolver's operator sees your names now, not your provider" is a fact, whereas "your traffic is
hidden" would not be.

**Negative, and accepted.** The disclosure in 4 is a real cost to a user who did not want a third party
to see their names, and there is no way to have the benefit without it: an encrypted resolver must be
able to read the query in order to answer it. The alternative — DoH to the provider — is the provider
seeing the names with extra steps.

**Neutral.** The subsystem is not a mode of anything. It can be on while the TUN is off, and it can be off
while the TUN is on; neither state is inconsistent, and nothing in the interface implies otherwise.

## References

* `docs/architecture/dns-subsystem-decision-v1.md` — §D1, §D9, and the first paragraph of §1, which is
  where the "bonus" framing was decided.
* `crates/neko-runtime/src/dns/mod.rs` — the three properties of 2, stated where the code lives.
* `crates/neko-runtime/src/dns/spec.rs` — the seed config, `--no-check-update`, loopback-only publication
  and the digest pin; `the_seed_config_turns_filtering_off_and_keeps_the_query_log_in_memory`.
* `crates/neko-runtime/src/dns/secret.rs` — the generated password and its bcrypt hash.
* `crates/neko-tui/src/app.rs` — the enable flash of 4.
* `upstream/adguardhome.toml` — the image, its digest and its licence.
* ADR-0037, ADR-0052 (the colour of the control is derived from what was observed).
