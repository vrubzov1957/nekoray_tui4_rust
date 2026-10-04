# ADR-0075: The filter lists are a file, named by their AdGuard number, and the config names every list it knows

Status: Accepted
Date: 2026-10-04

Relates to: **ADR-0074**, which decided *which* lists the resolver is given and expressed that as a
constant in `neko-runtime::dns::spec` plus a set of absences the verifier pinned — this ADR keeps that
decision and moves where it lives; **ADR-0066** (the promise the filtering is scoped to) and
**ADR-0067** (the container the lists are loaded into). It concerns `upstream/adguardhome-filters.toml`
(new), `upstream/adguardhome.toml` (two new tables), `neko-runtime::dns::spec` (which derives its
`filters:` block from them) and `scripts/verify-static.py`.

## Context

ADR-0074 drew the line at known-malicious names and left two things behind that this ADR is about.

**The decision lived in Rust.** `SECURITY_FILTERS: &[(u32, &str, &str)]` was a table in the source, so
"which lists does this resolver load" was answerable only by reading code, and changing it meant editing
a crate and rebuilding. For a setting whose whole point is a judgement about what to block, that is the
wrong place: it is not a fact about the protocol or the container, and it is the one thing about this
subsystem a user may reasonably want to change.

**The refusals lived nowhere.** The ad lists were excluded by *omission* — they were not in the
constant, and the verifier asserted their absence from the file. That is a negative that only exists
while someone remembers to check it, and it answers the wrong question. "We do not use the AdGuard DNS
filter" is a decision; "the string `filter_1.txt` does not appear here" is a side effect of one.

### What was measured

Three questions the documentation does not answer, read from the pinned image's own source
(`adguard/adguardhome:v0.107.79`) rather than from the wiki, for the same reason ADR-0074 read the YAML
shape from there.

**What does `enabled: false` cost?** Nothing. `internal/filtering/filter.go`:

```go
// listsToUpdate — the refresh path
for i := range *filters {
    flt := &(*filters)[i]
    if !flt.Enabled {
        continue
    }
    ...

// enableFiltersLocked — the load path
for _, filter := range d.conf.Filters {
    if !filter.Enabled {
        continue
    }
```

A disabled entry is never downloaded, never refreshed and never loaded into the rule engine. It costs
no bytes on the wire and no rule in memory. This is what makes a named refusal free.

**What does an absent entry mean?** The documentation: *"Removing an entry from settings file will reset
it to the default value."* For `filters` the default is the image's own first-run table, and
`internal/home/config.go` says what that is:

```go
Filters: []filtering.FilterYAML{{
    Filter:  filtering.Filter{ID: 1},
    Enabled: true,
    URL:     ".../assets/filter_1.txt",
    Name:    "AdGuard DNS filter",
}, {
    Filter:  filtering.Filter{ID: 2},
    Enabled: false,
    URL:     ".../assets/filter_2.txt",
    Name:    "AdAway Default Blocklist",
}}
```

Two corrections fall out of that. The first is to ADR-0074, which called these "the two lists AdGuard
Home enables on its own first run": it enables `filter_1` and ships `filter_2` **disabled**. The second
is the design constraint — the default for the entry we most want to refuse is the ad filter, so
expressing the refusal as absence is expressing it in the one form the image is documented to
reinterpret.

**Which lists are security lists?** The registry index (`HostlistsRegistry/assets/filters.json`) carries
64 lists and resolves `purpose:` keywords through a `tags` table; `purpose:security` is tag id 2, and 17
lists carry it. Every entry's `downloadUrl` is one host, one path and `filter_<filterId>.txt` — which is
what makes a URL derivable from a number at all.

The three lists ADR-0074 rejected for a canary reason were re-measured by exact match against `||name^`,
`||name` and the bare name:

| List | Lines | Mentions of a canary name | What they are |
|---|---|---|---|
| `filter_12.txt` Dandelion Sprout's Anti-Malware List | 12 587 | 2 | `||royoutube.com^`, `||sketchydiscord.com^` |
| `filter_42.txt` ShadowWhisperer's Malware List | 46 110 | 7 | `||adblock-for-youtube.com^`, `||modificationviewpointdiscord.com^`, … |
| `filter_44.txt` HaGeZi's Threat Intelligence Feeds | 2 355 009 | 114 | `||discord.com.pl^`, `||youtube.com.bi^`, … |

Every mention is a domain *containing* a canary name, never the name itself — so all three are
canary-clean by the same standard the two enabled lists passed, and ADR-0074's rejection was about the
cost of establishing that rather than about a conflict. That is now recorded per entry instead of being
re-litigated.

### What was then observed, on a live container

The source says a disabled list is not fetched. That was then checked rather than believed: the pinned
image was started under Colima against a config from the real generator, and asked what it had loaded.
`GET /control/filtering/status` returned **all nine** entries — `enabled` true for ids 11 and 30 and
false for the other seven — with `rules_count` **3 173** and **38 206** for the two enabled lists and
**0** for every disabled one, and `<work>/data/filters/` held exactly two files, `11.txt` and `30.txt`.

One hazard worth writing down, because it is silent. Colima shares **`$HOME` only**: a bind mount of
`/tmp` does not fail, it mounts an *empty directory*. AdGuard Home then reports "this is the first time
adguard home has been launched" and serves its install wizard, so the resolver looks healthy and has
loaded nothing. Every path this product hands the runtime is under the user's home directory, and this
is the reason to keep it that way.

## Decision

**1. The lists are a file: `upstream/adguardhome-filters.toml`.** It is embedded at compile time with
`include_str!` and parsed with `serde`/`toml`, so it is the single source of the generated `filters:`
block and editing `enabled` in it changes what the resolver blocks. It sits beside
`upstream/adguardhome.toml` but is not part of it: that manifest records an **upstream fact** (image,
digest, licence, where the lists come from) and a digest is not a decision, while this is a **product
decision** and the one thing here a user may want to change without reading Rust.

**2. A list is named by its AdGuard number, and its URL is derived.** The catalog carries **no URLs**.
`upstream/adguardhome.toml` states the source once, in `[filters_source]` — the registry base and the
`filter_{id}.txt` pattern — and `FilterList::url` applies it. A registry that moves is one line in the
manifest rather than nine in the catalog. An explicit `url` on an entry is the escape hatch for a list
that does not fit the pattern, and the norm is to leave it out.

**3. `id` is the AdGuard number, and it is three facts at once.** It is the Hostlists Registry display
number (so the list can be found upstream), the id AdGuard Home's own first-run defaults use
(`filter_1.txt` is id 1), and the key the image writes the cached list under
(`<work>/data/filters/<id>.txt`). One number, one space, no mapping to get wrong. It must be unique and
non-zero, because `idGenerator.fix` reassigns a duplicate or a missing one on load and that orphans the
cache file, and it is stable because the work directory is a bind mount — renumbering a list would
download it again under a second name.

This decision was reached by reasoning, and then **found already violated in the field**, which is why it
is written down this strongly. The generator ADR-0074 shipped numbered its two entries `id: 1` and `id: 2`
— an ordinal — while their URLs pointed at `filter_11.txt` and `filter_30.txt`. The running container on
the machine this was measured on, read with `docker exec`:

```yaml
filters:
  - enabled: true
    url: https://adguardteam.github.io/HostlistsRegistry/assets/filter_11.txt
    name: Malicious URL Blocklist (URLHaus)
    id: 1                                    # ← the ordinal, not the AdGuard number
  - enabled: true
    url: https://adguardteam.github.io/HostlistsRegistry/assets/filter_30.txt
    name: Phishing URL Blocklist (PhishTank and OpenPhish)
    id: 2
```

AdGuard Home keys the cache by **id**, and `1.txt` already existed — written when the image ran with no
`filters` key at all and applied its own first-run default, `filter_1` the *AdGuard DNS filter*. Changing
that entry's URL did not change its id, so the file was not replaced:

| Cache file | Age | Lines | What it actually is |
|---|---|---|---|
| `1.txt` | one day older | 177 968 | **`filter_1.txt`, the AdGuard DNS filter — an ad list** |
| `2.txt` | current | 38 206 | `filter_30.txt`, PhishTank/OpenPhish — correct, wrong id |

The entry named `Malicious URL Blocklist (URLHaus)` was loading the ad list. `1.txt` begins
`||affectionatestorage.com^` and contains no URLHaus domain, and the live resolver answered
`dig @192.168.64.2 affectionatestorage.com A` with **`0.0.0.0`** — an ad-blocking resolver under a label
that says malware. That is the one outcome ADR-0074 exists to prevent, produced not by a wrong decision but
by a **cache key that is not the URL**: `id` is the identity AdGuard Home uses, and a number chosen as a
convenience is an identity nobody chose. The new config writes `id: 11` and `id: 30`, so the image caches
`11.txt` and `30.txt` and the stale pair is simply unreferenced — verified on a second container, which
loaded exactly those two files with the counts above.

**4. Every entry carries `enabled`, and a refusal is named rather than omitted.** The catalog holds both
the lists that are given and the lists that are refused, each with a required `why`. The two lists
AdGuard Home would give a resolver nobody configured are entries in it, disabled — the statement
ADR-0074 expressed as absence, made in the form the image cannot reinterpret.

**5. The generated config writes every entry, in both states.** `filters:` is never empty and never
partial: `Security` writes the catalog with its flags, and `Off` writes the same list with every flag
down. The artifact a user reads therefore says what was *declined*, not merely that nothing is on — and
`Off` cannot be turned into a working filter by flipping one boolean elsewhere in the file.

**6. `purpose:security` is necessary and not sufficient.** Every enabled entry must carry it, but the
registry also tags lists this subsystem must not load, and two are in the catalog as refusals to say so:
`filter_52` is *"HaGeZi's Encrypted DNS/VPN/TOR/Proxy Bypass"*, whose own description is "blocks
encrypted DNS, VPN, TOR, Proxies" — a list whose purpose is to stop what this subsystem does; and
`filter_56` refuses whole top-level domains (`||*.actor^`, `||*.army^`), whose false-positive class is
"a legitimate site does not open". The tag is the floor; the named set is the decision.

**7. The schema the config is written against is recorded in the manifest, and joined by a test.**
`upstream/adguardhome.toml` carries `[config_schema]`: the version and the key sets the generator writes.
The generator still writes its keys as literals — a document assembled from a lookup table is one nobody
can read — so the join is made twice, from both sides: `the_generator_writes_every_key_the_manifest_names`
in Rust and the same checks in `verify-static.py`, which reads the golden config out of `spec.rs` because
that literal *is* the generator's output. A key recorded in the manifest that the generator no longer
writes is a stale checklist entry — exactly what the next person would trust and be misled by.

**8. The schema version is read, never restated.** `schema_version()` reads
`[config_schema].version` from the embedded manifest. It is the one field AdGuard Home **acts** on: a
version behind `configmigrate.LastSchemaVersion` makes it rewrite our config through its own migration,
which is a silent divergence from what we generated. A second constant that could disagree with the
manifest is a second chance to start that migration.

**9. A malformed catalog stops the product rather than starting an unfiltered resolver.** `filter_catalog`
and `manifest` `expect` the embedded files to parse. The alternative is a resolver that comes up with no
lists at all — filtering silently off — which is the one failure direction this subsystem must not have.
It is unreachable in a shipped binary because both files are embedded and parsed by the unit tests and by
the static verifier, and that is the point: the loud failure is a build-time one.

**10. Rule counts are not recorded.** They change whenever a list is updated, and nothing in the
repository can check them — the live run above measured 3 173 and 38 206 where ADR-0074, one day earlier,
measured 3 212 and 38 624. A size appears in a `why` only where the order of magnitude *is* the argument,
with the date it was measured.

## Consequences

**Positive.** "Which lists does this resolver load, and which does it refuse?" is answered by reading one
file, and changing it is editing one boolean. The refusals are positive statements with reasons
attached, which is what makes the next person's question ("why not the Dandelion Sprout list?") a lookup
rather than an investigation.

**Positive.** The decision has one home. The Rust source contains no table of lists and no URL, and
`verify-static.py` asserts that it does not — so the enabled set cannot quietly acquire a second
definition, and a registry that moves is one line.

**Positive.** The claim "a disabled list costs nothing" is no longer only a reading of someone else's
code. A container was started and asked: two lists loaded, two files on disk, zero rules for the seven
refusals.

**Negative, and accepted.** The generated config is longer: nine entries where there were two, and seven
of them disabled. That is the cost of naming refusals, and it is paid in a file nobody reads by hand
except to find out what is going on — which is exactly the file where the answer belongs.

**Negative, and accepted.** The catalog and the manifest are embedded, so a change to either needs a
rebuild. That is the correct trade for a list that decides what a resolver refuses: an editable-at-run-time
file is one an attacker with write access to the install directory can turn into an allow-list, and
`include_str!` is also what lets the golden test pin the generated YAML against them.

**Negative, and accepted.** `deny_unknown_fields` on the catalog and on both manifest tables means a new
field cannot be added to either without a code change. That is deliberate for the two tables whose
silence would matter, and it is why the top-level `Manifest` itself is *not* strict: it also carries
facts for other readers, and a field this module does not read is not a mistake.

**Not done here.** No per-entry switch in the TUI, no user-owned list, and no allow-list. The file has
`enabled` and nothing else, which is the smallest thing that makes the decision explicit.

## References

* `upstream/adguardhome-filters.toml` — the catalog, and the rules it is held to.
* `upstream/adguardhome.toml` — `[config_schema]` and `[filters_source]`.
* `crates/neko-runtime/src/dns/spec.rs` — `FilterList`, `FilterCatalog`, `Manifest`, `ConfigSchema`,
  `FiltersSource`, `FILTER_CATALOG_PATH`, `MANIFEST_PATH`, `filter_catalog`, `schema_version`,
  `seed_config`, the two filtering headers and the footer.
* `scripts/verify-static.py` — the manifest read, the catalog parsed, the derived URL checked, and the
  golden config extracted from `spec.rs`.
* ADR-0066 (the promise), ADR-0067 (the container), ADR-0074 (which lists, and the canary measurement).
* AdGuard Home `v0.107.79`: `internal/filtering/filter.go` (`listsToUpdate`, `enableFiltersLocked`,
  `FilterYAML`), `internal/filtering/idgenerator.go` (`fix`), `internal/home/config.go` (the first-run
  table), `internal/configmigrate/configmigrate.go` (`LastSchemaVersion`). Configuration documentation —
  "Removing an entry from settings file will reset it to the default value."
* AdGuard Hostlists Registry `assets/filters.json` — `purpose:security` is tag id 2; 17 lists carry it;
  every `downloadUrl` is the pattern `[filters_source]` records.
