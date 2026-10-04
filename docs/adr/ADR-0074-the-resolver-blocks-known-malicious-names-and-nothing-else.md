# ADR-0074: The resolver blocks known-malicious names, and nothing else

Status: Accepted
Date: 2026-10-04

Relates to: **ADR-0066**, whose decision 1 says the subsystem "resolves names, it does not filter them" —
this ADR narrows that claim rather than reversing it; **ADR-0071** (the resolver's address) and
**ADR-0073** (the canary's questions), because the lists enabled here are the only new thing that can make
the canary fail. It concerns `neko-runtime::dns::spec` — the seed config, which is where the resolver's
filter lists are decided — and `scripts/verify-static.py`, which pins what may appear in that table.

## Context

ADR-0066 drew the subsystem's promise as a change of **intermediary**: it changes *who sees the names*, and
nothing about whether a middlebox sees the traffic. Its decision 1 added a second clause to that — *"it
resolves names; it does not filter them"* — and the reasoning was concrete rather than philosophical:

> The promise of a control called "unblock DNS" is that lookups stop being rewritten, not that some of them
> start being refused. An ad-blocking tier would be a second switch with its own false-positive story
> ("why does this site not open"), and shipping it under the same button would make the first promise
> unverifiable.

That argument is about **curation**, and it is sound as far as it goes. What it does not cover is a domain
whose only purpose is to do the machine harm. The request that produced this ADR is exactly that gap: use
AdGuard Home's blocking against malicious sites.

The two are not the same trade, and the difference is the false-positive story:

| | An ad or tracker list | A malware or phishing list |
|---|---|---|
| What it refuses | a name that serves advertising or analytics | a name whose purpose is to harm the user |
| When it is wrong | a site the user wanted does not open | a malicious site does not open |
| The cost of a false positive | indistinguishable from the blocking the subsystem exists to avoid | the desired outcome, one site early |

So the line is drawn at the second column, and drawn explicitly, because a `filtering_enabled: true` on its
own does not say which column it is in — the **lists** decide that, and a list is a value that can be
swapped without any test in this repository noticing.

### What was measured

The AdGuard Hostlists Registry publishes a machine-readable index at
`adguardteam.github.io/HostlistsRegistry/assets/filters.json`. Of its 64 lists, **17 carry
`purpose:security`**; two were taken, both re-hosted by the registry rather than fetched from each
maintainer:

| id | Name | Rules | Size | Why this one |
|---|---|---|---|---|
| 1 | Malicious URL Blocklist (URLHaus) | 3 212 | 81 KB | abuse.ch's malware-distribution feed, the canonical list for this |
| 2 | Phishing URL Blocklist (PhishTank and OpenPhish) | 38 624 | 1.2 MB | the two canonical phishing feeds, published as one list |

Both were then checked against the one property that decides whether they may be enabled at all: **the
canary is step 4 *and* step 8 of the enable transaction**, so a list that blocked a name the canary asks
about would make the resolver impossible to turn on — the transaction refuses rather than pointing the
machine at a resolver that cannot pass its own health check.

| List | `example.com` | `www.youtube.com` | `discord.com` | `youtu.be` |
|---|---|---|---|---|
| URLHaus (`filter_11`) | 0 | 0 | 0 | 0 |
| PhishTank/OpenPhish (`filter_30`) | 0 | 0 | 0 | 0 |

Zero means an **exact** match on `||name^`, `||name` or `www.name`. The near-misses are the interesting
part, and they are the opposite of a conflict: the lists do contain `royoutube.com`, `sketchydiscord.com`
and `youtube.com.pl`, which are typosquats registered *against* the names the canary uses. Three of the
other security lists were rejected for this reason — `Dandelion Sprout's Anti-Malware List`,
`ShadowWhisperer's Malware List` and `HaGeZi's Threat Intelligence Feeds` each mention a canary name in a
way that needed reading rather than counting, and the last is 2.4 million rules.

The YAML shape was taken from the pinned image's own source (`internal/home/config.go` and
`internal/filtering/filter.go` at `v0.107.79`) rather than from the documentation, because one detail
decides whether the lists are read at all: **`filters` is a top-level key**, and `filtering.Config.Filters`
is tagged `yaml:"-"`.

## Decision

**1. Filtering is on, and scoped to `purpose:security` lists only.** `SECURITY_FILTERS` in
`neko-runtime::dns::spec` is the whole of the table, and the generator reads nothing else. The two lists
above are enabled; ad, tracker, parental-control and safe-search filtering stay off, and they stay off as
**absences the verifier pins** rather than as values someone must remember not to change.

**2. The scope is an invariant, not a flag.** `check_dns_subsystem()` asserts the two registry URLs, and
asserts the absence of `assets/filter_1.txt` and `assets/filter_2.txt` — the two lists AdGuard Home enables
on its own first run, one an ad filter and one the AdAway ad list — and of `parental_enabled`,
`safebrowsing_enabled`, `safe_search` and `blocked_services`. A flag cannot carry this property: swapping an
ad list into the same table would leave every other test in the repository passing while changing what the
button promises.

**3. The switch is an environment variable, because the config is generated.** `AdGuardHome.yaml` is
rewritten from the store on every activation — a decision this subsystem already relies on, and one its own
header comment states — so a user who flipped `filtering_enabled` in that file would find the change
silently undone the next time the resolver was enabled. `NEKOTUI_DNS_FILTERING=off` is therefore the switch,
read by `filtering_from_env()` at generation time; `security` is the default, and any unrecognised value
keeps the default rather than failing an enable.

**4. The generated config says all of this where it matters.** The comment above the block states the state
the machine is actually in, what is blocked, that nothing else is, and that editing the file does nothing —
naming the variable instead. A comment inviting a hand edit would be the one instruction in this product
that cannot work.

**5. `seed_config` stays a pure function.** `DnsFiltering` is an argument, not a global read: the
environment is IO, and a pure function that reads it is one no test can pin. The parse is split into
`parse_filtering` so it can be tested without writing to the process environment, which this workspace
forbids anyway (`unsafe_code = forbid` makes `std::env::set_var` unavailable).

**6. `protection_enabled` and `filtering_enabled` are written out in both states, and `filters` is always
written.** A missing `filters` key is a different statement from an empty one — the first lets the image's
own default list stand — and this file exists to be unambiguous about which of the two is meant. `Off`
writes `filters: []`.

## Consequences

**Positive.** Known-malware and known-phishing names are refused at the resolver, which is the one class of
blocking that does not contradict the button's promise. It costs two list downloads and no new mechanism:
the container already had a working directory and a network path.

**Positive.** The scope is now written down as a property of the table rather than as a flag, so the next
person who wants "just a small ad list" has to change a named expectation and an invariant, which is the
right amount of friction.

**Negative, and accepted.** The claim in ADR-0066 decision 1 — "it resolves names, it does not filter them"
— is no longer literally true. It is narrowed rather than reversed: the subsystem still does not *curate*,
and the button still promises to unblock rather than to filter. The cost is real and it is this: a user who
is refused a name now has one more possible cause to consider, and the incident text says `filtered` rather
than naming a fault in the resolver.

**Negative, and accepted.** A filter list that drifts into blocking a canary name makes the resolver
un-enableable, because the transaction fails closed and refuses. This is the designed behaviour — the
alternative is pointing the machine at a resolver that cannot answer its own health check — and the
failure names the name that was blocked. It is not mitigated by an allow-list here: the canary's names live
in `neko-control`, which `neko-runtime` may not depend on, so an allow-list would mean moving the names
down a crate. Recorded rather than done, because the drift is hypothetical and the refactor is not.

**Negative, and accepted.** The container must reach `adguardteam.github.io` to fetch the lists. If it
cannot, AdGuard Home starts with no rules and logs it: the degradation is "filtering is off", which is the
safe direction, but it is silent from the product's side and `nekotui dns doctor` does not yet report the
loaded rule count.

**Not done here.** No per-category toggle, no user-owned blocklist, and no UI. The switch is one variable
with two values, which is the smallest thing that makes the documentation honest.

## References

* `crates/neko-runtime/src/dns/spec.rs` — `DnsFiltering`, `SECURITY_FILTERS`, `FILTERING_ENV`,
  `filtering_from_env`, `parse_filtering`, `seed_config`, `FILTERING_HEADER_ON`, `FILTERING_HEADER_OFF`,
  `FILTERING_FOOTER`.
* `crates/neko-runtime/src/dns/engine.rs` — `write_config`, the one call site.
* `scripts/verify-static.py` — `check_dns_subsystem()`, the invariant "the resolver's filter lists are
  security lists, and it curates nothing else".
* ADR-0066 (the promise this narrows), ADR-0067, ADR-0071, ADR-0073 (the canary the lists must not break).
* AdGuard Home `v0.107.79`: `internal/home/config.go` (the top-level `filters` key and the first-run
  defaults), `internal/filtering/filter.go` and `filtering.go` (`FilterYAML`, `filtering_enabled`,
  `protection_enabled`, `filters_update_interval`).
* AdGuard Hostlists Registry `assets/filters.json` — the `purpose:security` tag, and the two lists.
