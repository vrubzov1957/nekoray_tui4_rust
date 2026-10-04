# nekotui-rs — iteration 20 report

**Status: COMPLETE**
**Date:** 2026-10-03, extended 2026-10-04
**Project id:** `nekotui-rs`
**Base commit:** `49fc81c` — `feat(zapret,carrier): prefer a native dockerd inside WSL2 as the Windows carrier`
**Committed as:** `53f15f2` (the subsystem) and `5766c1e` (the control's label); the filtering pass of
§2.10 is uncommitted on top of `5766c1e`
**Scope:** a **bonus** subsystem built to `docs/architecture/dns-subsystem-decision-v1.md` — an AdGuard
Home container as an encrypted DNS intermediary, with a `DNS` header control on `Z`, its own container
lifecycle, a boot guard, and distribution that prepares the ecosystem without activating it. No zapret
behaviour changed: `ExitRun::run` is not touched by a single line, the AUX pool is untouched, the group
boundary is untouched, and the ADR-0055 TUN bypass gained **no new mechanism**.

The request this iteration answers: implement the DNS subsystem as a bonus, "аккуратно … согласно плану
… важно не поломать ничего иного, иные подсистемы", and extend the *published* `install-zapret` so that it
prepares **both** ecosystems while activating neither.

**It was then taken to a live machine, and that changed the report.** The subsystem was specified,
implemented and green here, and it did not work — pressing `Z` refused. Enabling it against a real Colima
runtime produced **four** defects (ADR-0070 … ADR-0073, §2.9), none of which a test, a type or a reading of
the code could have shown, and the last of which was the canary calling a working resolver unusable because
`discord.com` has no `AAAA` records. Verifying the fix on the working machine produced **two more**, both of
them reports rather than behaviour: a guard pass that named a state the machine was not in, and a status
line that turned "we did not look" into "it is not pointed at us". Six in total. G1 and G3 are now closed by
measurement rather than listed as `not-run`, and §6 says per row what ran and what did not.

## 1. Inputs and roles

* **The decision document** (`docs/architecture/dns-subsystem-decision-v1.md`) is the authority for the
  `neko-dns` track. Its §D1–§D11 were read as a specification, and every departure from its letter is
  recorded in the roadmap's §10.2 and summarised in §5 below.
* **The zapret container tier** (`neko-runtime/src/zapret/carrier.rs`) was the model to follow and the
  thing not to disturb. `ContainerRun`, `PortPublish`, `Mount`, `RestartPolicy` and `ContainerState`
  were added **additively**; `ExitRun::run` and every existing carrier method kept their behaviour.
* **The four gates G1–G4 are no longer all `not-run`.** The subsystem was then taken to a machine with
  Colima and a `docker` CLI, and **G1 and G3 were closed by measurement** — the resolver was started from
  the seed config, published, and queried from the host over both UDP and TCP (§2.9, §6). **Six** defects
  were found there and fixed, none of which any test in this repository could have shown. G2 (a reachable
  TLS upstream) and G4 (Linux `systemd-resolved`) remain `not-run`, and §6 says so per row rather than in
  one sentence.
* **A parallel editor was stopped mid-flight.** The implementation was finished by one editor from that
  point on; the working tree was re-verified end to end (checks in §4), and no file is claimed as correct
  on the strength of an earlier agent's report.

## 2. What was built

### 2.1 The resolver is an encrypted intermediary, and the product says so (ADR-0066)

The subsystem's purpose is stated where a user meets it, and it is **not** a bypass:

* It **resolves** names, and refuses only what is **known to be malicious** (ADR-0074, §2.10): no ad
  list, no tracker list, no parental control, no safe search, `--no-check-update`. §D9's argument is the
  reason the scope is drawn there — a filter whose false positives are invisible produces "почему не
  открывается", and the button promises to *unblock* DNS, not to curate it. A malware or phishing entry
  is the one category that does not raise that objection, because the user it would inconvenience is the
  one it protects.
* Privacy posture by default: the query log is **in memory** (`file_enabled: false`), the control
  interface is published on **loopback only and with authentication** (a generated password, bcrypt
  hash in the seed config, file mode `0600`).
* The trade is disclosed at the moment the user causes it: *the encrypted resolver's operator sees your
  names now, not your provider*. See §5 for the one place this is weaker than the document asked for.
* The image is pinned **by digest**
  (`sha256:aba9e3bf0613be3ba3755e1fc311b126e2c24bec25e18b6483894a88283074f0`), is fetched by its owner,
  and is never redistributed — the ADR-0028 licensing posture, applied to an image instead of an archive.

### 2.2 Its own container, with its own lifecycle (ADR-0067)

The resolver is **not** an exit and does not share one. `nekotui-dns` is a fixed container name; it holds
no AUX slot, opens no SOCKS channel, and takes no capability at all. An exit is bound to a strategy and
to the AUX pool and is restarted by policy; the resolver is bound to neither and uses `--restart
unless-stopped`, where an exit gets `--restart no`. The ADR names four concrete failures of sharing
before deciding, and the code reaches into the `zapret` module for exactly one thing: `carrier`'s generic
primitives. `ExitRun::run` is untouched.

### 2.3 The system resolver is put back before the engine is stopped (ADR-0068)

The disable path is ordered, and the order is the decision: **restore the system resolver, then stop the
engine** — never the reverse. A failed restore does **not** stop the engine and returns the error, because
stopping it would leave the machine pointing at a resolver that is not running. The intent is recorded
before either write, ownership is cleared only after the restore succeeds, and a journal with no snapshot
is **stopped, not restored from a snapshot that is not there**. The same rule governs the boot case
through one pass, so recovery and the boot guard cannot drift apart.

The Linux path flushes the system resolver cache on **both** apply and restore; the document names it
only for apply, and §5 records why the symmetry is not cosmetic.

### 2.4 The egress is inside the ADR-0055 contract — and a per-container mechanism is refused (ADR-0069)

§D6 left an open question: does the resolver's egress need its own TUN-bypass rule? The answer was found
by **reading the code rather than assuming**, and it is *no*: `neko_platform::tun_bypass` builds its rule
per **container-router interface** from `net::container_router_networks`, and nothing in that path names a
container, a label or an image. So:

* the egress is inside the existing contract, and **no new mechanism was added**;
* a per-container mechanism is **refused rather than merely unnecessary** — a container started under a
  different name would silently lose its bypass and still read as working. `check_dns_subsystem()` pins
  the *absence* of `nekotui.dns` / `nekotui.zapret.exit` in `tun_bypass.rs`;
* the cost is recorded: with the TUN up, the queries leave by the physical interface.

The ADR carries a section "Not verified on this machine": the acceptance test needs a container runtime
and a TUN, and neither was available.

### 2.5 The header control: `Z`, lilac when the resolver is on

A `DoT/DoH` control sits beside `Zapret` in the header. The label names the **transports** rather than the
subsystem, because both are in use and neither alone is the truth: every operator in `presets::CANDIDATES`
carries a `tls://` and an `https://` candidate, `sweep` keeps **each** candidate that answers instead of
picking one per operator, and `upstream_mode: parallel` asks them all — on the live machine that produced
three DoT upstreams (`1.1.1.1`, `9.9.9.9`, `8.8.4.4`) and two DoH ones (`1.1.1.1`, `8.8.4.4`; Quad9's DoH
did not answer). A label naming one protocol would be a claim the seed config does not make. `Z` (uppercase
/ Shift+Z) maps to `Action::Dns`; lowercase `z` still maps to `Action::Zapret`, and the Russian layout's `Я`
normalises to the same physical key so the toggle survives a layout switch. The colour is **derived from the
observed state**, never from the intent (ADR-0037/0052):

| State | Condition | Colour |
|---|---|---|
| `Off` | no snapshot applied | `HEADER_MUTED` |
| `Busy` | a transaction is in flight | `CYAN` |
| `Ready` | engine healthy, system resolver untouched | `BLUE` |
| `On` | the system resolver is the **discovered endpoint** (ADR-0071) **and** the canary passed | **`PURPLE` (lilac)** |
| `Degraded` | applied, canary failing | `YELLOW` (amber) |

`Degraded` is the one state a user has to act on, and it is the only one that is amber.

### 2.6 Distribution: the ecosystem is prepared and nothing is activated

* **`dns-setup` lives in the existing scripts.** `scripts/zapret-ctr.sh` and `.ps1` gained a `dns-setup`
  command. It needs **no carrier** — the resolver terminates its own queries and answers from a published
  loopback port, so the L3-forwarding requirement that governs every zapret command does not apply — and
  it does **not** call `require_state_dir`, because the image it fetches belongs to the **daemon** while
  the seed config belongs to the **home**. The `package` home, which `build`/`doctor`/`status` refuse, is
  therefore exactly the right home. A runtime that is present but not running is a **warning with the
  retry spelled out and exit 0**, because the zapret engine the other half installed is unaffected.
* **`just` recipes**: `dns-ctr-setup`, `dns-ctr-status`, `dns-ctr-doctor`, and `net-ctr-setup` — the last
  one preparing **both** ecosystems, composed as dependencies with the home forwarded
  (`(zapret-ctr-setup home) (dns-ctr-setup home)`) so the zapret half stays in one place. Verified with
  `just --dry-run` for both `package` and `dev`.
* **`scripts/install-zapret.sh` / `.ps1`** prepare both ecosystems and activate neither. The name and the
  role are unchanged (ADR-0031/0044): the DNS half is done by the product (`nekotui dns setup`) so the
  digest has one home, and it is **best effort and never fatal** — a failure there warns and does not
  fail an install whose zapret half succeeded. `--no-dns` / `-NoDns` skips it. The PowerShell half avoids
  `*> $null` for a native child and uses `| Out-Null` instead, because redirecting a native command's
  stderr under `$ErrorActionPreference = "Stop"` wraps each line in an `ErrorRecord` and would terminate
  the script before its exit status is read.
* **Boot units**: a systemd oneshot with `Before=nekotuid.service`, a launchd agent with `RunAtLoad` and
  **no `KeepAlive`**, and a documented `schtasks /SC ONLOGON /RL LIMITED` line for Windows. They run
  `nekotui dns guard --once`, whose exit status is meaningful only for a failed rollback.

### 2.7 The boot guard is one pass, and it is the same rule as recovery

`dns guard --once` is the boot entry point; `guard_is_failure(action)` names the predicate and fails only
on `DnsGuardAction::RollbackFailed`. Two tests pin that only a failed rollback is a failed pass, and that
the two rollback actions are described differently ("the machine is fine" versus "the machine has no
DNS"). `nekotuid`'s tick performs the re-arm half once the engine is healthy.

### 2.8 The static verifier grew a DNS invariant set

`scripts/verify-static.py` gained `check_dns_subsystem()`: the digest agreement between `spec.rs` and
`upstream/adguardhome.toml`, the filter catalog parsed as a document with its derived URLs, the manifest's
`[config_schema]` joined against the golden config read out of `spec.rs`, the requirement that
ADR-0066…0075 exist exactly once, and — because the ADRs record *what was decided* and nothing records *how
to actually do it* — that `adguard-home-operations.md` exists and still names the catalog and the variable
that disables filtering. **Fifty** named invariants in all. Three of them were **deliberately broken first**
and observed to fail before being made to pass (the digest pair, the loopback set, the restore-before-stop
ordering), and the same was done for each invariant added afterwards — including the two that pin the
operations document, which were run against a renamed file and watched to fail.

Two of them had to be written against **test names** rather than substrings, and that is worth recording:
`0.0.0.0` and `NET_ADMIN` *do* appear in `spec.rs` — inside comments that refuse them. A substring test for
those words fails on a correct file; a substring test for their absence passes on a file that merely
stopped mentioning them.

### 2.9 Six defects that only a live machine could show (ADR-0070 … ADR-0073)

The subsystem was specified, implemented and green on this machine, and it did not work. It was then
enabled on a machine with Colima and a real `docker` CLI, and every one of the following was found by
**running it** — none was reachable by a test, a type, or a reading of the code.

**1. A readiness timeout named the resolver when the resolver was healthy (ADR-0070).** The first
user-visible failure was *"the resolver started but did not answer a DNS query in time — waited 20 s on
`127.0.0.1:53`. Last observation: `example.com/A -> Timeout`"*. The container was up and answering. What
was actually true is that the published mapping had never reached the host. The fix is not a longer wait:
the engine now asks `neko_platform::dns_host_port::host_port_state` **before** blaming the resolver, and
that check keeps three states — `Listening`, `Absent`, `Unknown` — so that *no evidence* is never reported
as *absence*.

**2. The variable was never the port, it was the address (ADR-0071).** Publishing `127.0.0.1:53` cannot
work on macOS/Colima, and the three causes are layered: an unprivileged forwarder cannot bind a privileged
loopback port, `mDNSResponder` already holds `*.53` on the host, and Colima's default `ssh` forwarder
carries no UDP at all. The conclusion that followed from "the port is the problem" was to change the port —
which is **impossible**, because macOS `networksetup` and Windows `Set-DnsClientServerAddress` name an
**address**, not an `address:port`. So the port stays **53** everywhere and the **address** becomes the
variable: loopback where the container runtime runs on this machine, the runtime's own address where the
runtime is a VM. Measured from the host against `192.168.64.2:53`: UDP answers in 193 ms, TCP in 3 ms.
The withdrawn repair (`--port-forwarder grpc` plus a `pf` anchor) is **removed rather than replaced**,
which deletes a privileged surface instead of adding one.

**3. The first datagram through a new UDP mapping is always lost (ADR-0072).** `health()` reported
`Unanswered` against a mapping that had just been published and `Serving` on the next run, with `dig`
answering throughout. Measured: **3 rounds out of 3, the first datagram was lost** and the second answered
in 106–204 ms; a second query 50 ms later also failed while 100 ms worked. This matters more here than
elsewhere because `health()` is the single observation behind both the status line and the guard's
rollback rule, so a false `Unanswered` makes the guard put the machine's resolver **back** while the
resolver is working. The fix is a budget, not a longer wait: `HEALTH_BUDGET` is the *same* `SWEEP_TIMEOUT`
as the single probe it replaces, spent as several `HEALTH_PROBE_SLICE` (1000 ms) questions with a
`HEALTH_PROBE_PAUSE` (200 ms) between them.

**4. An honest empty answer was read as a failure (ADR-0073).** With 1–3 fixed the resolver answered every
probe, and it still could not be enabled. Pressing `Z` showed
`canary_failed — 192.168.64.2:53 discord.com/AAAA -> NOERROR with nothing usable (no answers, or only
bogons)`, and the transaction refused at step 4 — so the machine was never pointed at a resolver that was
answering correctly. The verdict was wrong twice over:

| Question | RCODE | ANSWER | AUTHORITY | Old verdict | What it is |
|---|---|---|---|---|---|
| `discord.com/AAAA` | `NOERROR` | **0** | **1 (SOA)** | **`Unusable`** | **a working resolver's honest answer** |
| `nekotui-canary-check.example.com/A` | `NOERROR` | **0** | **1 (SOA)** | **`Unusable`** | **an honest negative answer** |

`discord.com` has `A` records and **no `AAAA` records at all** — the zone says so in a SOA — so the canary
was demanding a lie. And `example.com` (IANA, served by Cloudflare) answers a name that does not exist with
the same empty `NOERROR` and a SOA and **never** `NXDOMAIN` — measured identically from our resolver,
`1.1.1.1` and `8.8.8.8` — so the negative control **could not pass on any resolver on the internet**. An
empty `NOERROR` **with** a SOA is now `CanaryVerdict::NoData`; an empty `NOERROR` with nothing behind it
stays `Unusable`, so the forgery the verdict catches is not weakened. The canary's three questions are now
named by `Acceptance`: `A` for a positive name and the control accept only `Ok` (that is the probe that
proves the resolver returns *addresses*), `AAAA` for a positive name accepts `Ok` or `NoData` (it is the
forgery probe, and a fabricated `AAAA` is a bogon address or `NXDOMAIN` with `aa`, neither of which is
`NoData`), and the negative control accepts only `Ok`.

**What these four have in common is worth stating**: each one is a case where the product was **confident
and wrong** about something only the outside world could answer — whether a port reached the host, where
the runtime publishes, whether a datagram survived, and whether a name has records of a type. The pattern
is the same each time: the failure was reported as a fault in a component that was working, and the fix
was to make the product ask instead of assume.

**5 and 6. Two more of the same kind, found while verifying the fix on the working machine.** The user
enabled the resolver from the TUI, cycled the TUN, and turned the resolver off and on again. The state was
correct everywhere it was read — `On`, coverage 5/5, resolver #1 at `192.168.64.2`, a clean restore
snapshot, no TUN residue (§6.1) — but two *reports* disagreed with it:

**5. `nekotui dns guard --once` said the machine was not using the resolver, two seconds before `dns
status` said it was.** The guard's last branch — reached only with `enabled_by_us` set, since every other
combination returns earlier — answered `Ready`, which in this codebase means *"the engine is healthy and
the system resolver is untouched"*. It was not untouched; we had written it. So the same pass printed
`state: Ready` and `endpoint: the system resolver is not pointed at us` about a machine whose resolver was
`192.168.64.2` with 5/5 coverage. The fix is one `match`: `(serving, enabled_by_us)` → `On`, `(serving,
not ours)` → `Ready`, otherwise `Off`. That is what the `Restarted` branch *already* answered from exactly
the same two facts, so the two branches are now consistent. The guard still takes no observation —
deliberately, because it runs on `nekotuid`'s five-second tick and a read of the OS configuration on every
tick is a cost this branch does not need in order to decide anything.

**6. The CLI turned "we did not look" into "it is not pointed at us".** `endpoint: None` means two
different things — *the machine was read and it does not point at us*, and *nothing was read* — and
`print_snapshot` printed the first for both. The guard's pass is the second case, which is why a user
running it read a claim about a machine that no one had checked. The discriminator was already in the
snapshot: `checked_at_ms` is `None` exactly when no observation was taken. `describe_endpoint` now has
three cases rather than two, and the third reads `not observed by this command`. This is the third time
this iteration has found a message that named a component instead of a fact (ADR-0070, ADR-0073, and
here), and it is the reason §5's decision 14 exists.

### 2.10 The resolver blocks known-malicious names, and nothing else (ADR-0074, ADR-0075)

§D9 and ADR-0066 both said the resolver *resolves* and does not *filter*, and the argument was about
**curation**: a false positive from an ad list is indistinguishable, from the user's side, from the blocking
the subsystem exists to avoid. What that argument does not cover is a domain whose only purpose is to harm
the machine. So the line moved to that category and stopped there.

**The lists, and the measurement that allowed them.** The AdGuard Hostlists Registry publishes a
machine-readable index (`assets/filters.json`); of its 64 lists, **17** carry `purpose:security`. Two were
taken — `filter_11.txt` (URLHaus, abuse.ch's malware feed) and `filter_30.txt` (PhishTank and OpenPhish) —
and both had to pass one test before they could be enabled, because the canary is step 4 *and* step 8 of the
transaction and a list that blocked a canary name would make the resolver impossible to turn on:

| List | `example.com` | `www.youtube.com` | `discord.com` | `youtu.be` |
|---|---|---|---|---|
| URLHaus (`filter_11`) | 0 | 0 | 0 | 0 |
| PhishTank/OpenPhish (`filter_30`) | 0 | 0 | 0 | 0 |

Exact matches only, on `||name^`, `||name` and `www.name`. The near-misses are the interesting part and they
point the other way: the lists *do* contain `royoutube.com`, `sketchydiscord.com` and `youtube.com.pl`,
which are typosquats registered against the names the canary uses. Three other security lists were set aside
here — `Dandelion Sprout's Anti-Malware List`, `ShadowWhisperer's Malware List` and `HaGeZi's Threat
Intelligence Feeds`, the last at 2.4 million rules — and were re-measured when they became catalog entries:
all three are canary-clean by the same exact-match standard (2, 7 and 114 mentions, every one a domain
*containing* a canary name rather than the name itself), so what this paragraph originally recorded as a
rejection was the cost of establishing that rather than a conflict. They are in the catalog, disabled, with
that written down next to them.

**The YAML shape was read from the image, not from the docs.** One detail decides whether the lists are read
at all: `filters` is a **top-level** key, and `filtering.Config.Filters` is tagged `yaml:"-"` in
`internal/filtering/filtering.go`. Both facts are in the pinned `v0.107.79` source, and the documentation
page does not state either.

**The scope is a property of a file, not a flag and not an absence.** The lists live in
`upstream/adguardhome-filters.toml` (ADR-0075), which the crate embeds and from which the generator derives
its whole `filters:` block — so "which lists does this resolver load, and which does it refuse" is answered
by reading one file, and the refusals are *named* in it rather than left out: AdGuard Home's own two
first-run ad lists, and the security-tagged lists that are wrong for this subsystem (`filter_52` blocks
encrypted DNS and DNS-bypass methods, which is what this feature *is*; `filter_56` refuses whole TLDs).
`check_dns_subsystem()` parses that file and pins the properties: the enabled set is exactly ids 11 and 30,
every enabled entry is `purpose:security`, every entry carries a reason, ids are unique and non-zero, and the
two ad lists are present **and disabled**. A flag would carry none of it, and an absence carried only half —
the half that stops existing the moment someone stops checking.

**The claim that a refusal costs nothing was measured, not inferred.** The pinned image was started under
Colima against a config from the real generator and asked what it had loaded: `GET /control/filtering/status`
returned **all nine** entries with the right flags, `rules_count` **3 173** and **38 206** for the two enabled
lists and **0** for all seven disabled ones, and `<work>/data/filters/` held exactly two files. Those two
counts are also what the registry originals measure (82 267 B and 1 205 619 B), and the only difference
between the container's copy and the registry's is the `!` comment header AdGuard Home strips — same rule
count, both times. ADR-0074 recorded **3 212** and **38 624** for the same two lists, and those figures do not
reproduce against the registry today; that is precisely why the catalog records no counts at all (ADR-0075
decision 10). A number that moves whenever a feed is updated and that nothing in the repository can check is
a number that will be wrong, and the honest place for it is a measurement with a date beside it.

**The id was an ordinal, and the running machine showed what that costs.** ADR-0074's generator numbered
its two entries `id: 1` and `id: 2` while their URLs pointed at `filter_11.txt` and `filter_30.txt`. AdGuard
Home keys its on-disk cache by **id**, and `1.txt` already existed — written when the image first ran with no
`filters` key and applied its own default, `filter_1` the AdGuard DNS filter. Changing the entry's URL did not
change its id, so the file was not replaced. Read out of the live container:

| Cache file | Age | Lines | What it actually is |
|---|---|---|---|
| `1.txt` | one day older | 177 968 | **`filter_1.txt`, the AdGuard DNS filter — an ad list** |
| `2.txt` | current | 38 206 | `filter_30.txt`, PhishTank/OpenPhish — correct content, wrong id |

So the entry named `Malicious URL Blocklist (URLHaus)` was loading the ad list: `1.txt` begins
`||affectionatestorage.com^`, contains no URLHaus domain, and the live resolver answered
`dig @192.168.64.2 affectionatestorage.com A` with **`0.0.0.0`**. That is precisely the outcome ADR-0074
exists to prevent, and it was produced not by a wrong decision but by a cache key that is not the URL. The
catalog's rule — `id` **is** the AdGuard number — is the fix, and it is why ADR-0075 decision 3 is written
as strongly as it is: the number is the identity AdGuard Home uses, so a number chosen as a convenience is
an identity nobody chose. The new config writes `id: 11` and `id: 30`, so the image caches `11.txt` and
`30.txt` and the stale pair is simply unreferenced.

**The schema the config is written against is recorded beside the digest.** `upstream/adguardhome.toml`
gained `[config_schema]` — the version and the key sets, checked against `configmigrate.LastSchemaVersion`
and the `v0.107.79` yaml tags — and `[filters_source]`, the registry base and the `filter_{id}.txt` pattern
that lets the catalog name a list by number instead of by URL. The join is made from both sides:
`the_generator_writes_every_key_the_manifest_names` in Rust, and the same checks in `verify-static.py`, which
reads the golden config straight out of `spec.rs`. `schema_version()` now *reads* the manifest rather than
restating it, because it is the one field AdGuard Home acts on — a version behind `LastSchemaVersion` makes
it rewrite our config through its own migration.

**The switch is a variable, because the config is generated.** `AdGuardHome.yaml` is rewritten on every
activation — a decision this subsystem already relies on and states in its own header — so a user who
flipped `filtering_enabled` in that file would find it silently undone on the next press of `Z`.
`NEKOTUI_DNS_FILTERING=off` is the switch; `security` is the default, and any unrecognised value keeps the
default rather than failing an enable. The generated comment now states the state the machine is in, what is
blocked, that nothing else is, and that editing the file does nothing — naming the variable instead. A
comment inviting a hand edit would be the one instruction in this product that cannot work.

**`seed_config` stayed pure.** `DnsFiltering` is an argument, not a global read: the environment is IO, and
a pure function that reads it is one no test can pin. The parse is split into `parse_filtering` so it can be
tested without writing to the process environment — which this workspace forbids anyway, since
`unsafe_code = forbid` makes `std::env::set_var` unavailable.

## 3. Changed and new files

Nothing was deleted except the roadmap's own previous location (`docs-working/nekotui-rs-iteration-17-working.md`
→ `docs/working/`).

| File | Change |
|---|---|
| `crates/neko-domain/src/dns.rs` | **new** — the vocabulary: `DnsState`, `DnsUpstream`/`DnsUpstream::parse`, `DnsIncident`/`DnsIncidentReason`, `DnsSnapshot`, the upstream preset; 14 tests |
| `crates/neko-platform/src/system_dns.rs` | **new** — the OS backends (macOS `networksetup`, Linux `resolvectl`, Windows `netsh`) as **argv lists, never shell**; parsers on fixtures; 12 tests |
| `crates/neko-platform/src/dns_probe.rs` | **new** — the direct UDP canary and the system-path canary, and the verdict vocabulary: `Ok`, `NoData`, `NxdomainAuthoritative`, `Nxdomain`, `Unusable`, `Rcode`, `Timeout`, `Transport`; 15 tests |
| `crates/neko-runtime/src/dns/{mod,spec,presets,secret,control,engine}.rs` | **new** — the container spec (pinned digest, loopback-only publication, no capability), the seed config and its golden test, the filter catalog and the filtering switch (ADR-0074, ADR-0075), the bcrypt secret, the AGH HTTP control client, and the `DnsEngine` trait with `ContainerDnsEngine`; 35 tests |
| `crates/neko-runtime/src/zapret/carrier.rs` | `ContainerRun`, `PortPublish`, `Mount`, `RestartPolicy`, `ContainerState`, `run_container`, `start`, `state`, `remove`, `logs`, and **`pull()`** with `PULL_TIMEOUT = 600s`; `ExitRun::run` untouched; 4 tests |
| `crates/neko-store/migrations/0010_dns_journal.sql` | **new** — the journal, with **two** flags: `enabled_by_us` (ownership) and `intent` (the user's wish) |
| `crates/neko-store/src/migrations.rs` | `MIGRATION_10`, `CURRENT_SCHEMA_VERSION` 9 → **10**, the v9→v10 test; 1 test |
| `crates/neko-store/src/{lib,actor,runtime_journal}.rs` | `DnsPersistedState`, `DbMsg::{Load,Save}DnsJournal`, `DbHandle::{load,save}_dns_journal` |
| `crates/neko-control/src/dns.rs` | **new** — the §D7 saga, the §D8 guard, the mirror file, `io_error`/`DetailAt`/`WithMessage`; 27 tests |
| `crates/neko-control/src/app.rs` | the service wiring, `status()`, the boot pass (now a let-chain), recovery |
| `crates/neko-control/src/lib.rs`, `crates/neko-runtime/src/lib.rs` | the module declarations |
| `crates/neko-api/src/{wire,server,client}.rs` | `DNS_ENABLE_PATH`/`DNS_DISABLE_PATH`/`DNS_DOCTOR_PATH`, the handlers, the client; `DNS_STATUS_PATH` declared and deliberately **not** registered; 1 test |
| `crates/neko-domain/src/{dto,event,lib}.rs` | `StatusSnapshot::dns`, `Event::DnsStateChanged` |
| `crates/neko-platform/src/{elevation,paths,lib}.rs` | `elevation::authorize_macos_sudo` becomes `pub(crate)`; a **subject-neutral** refusal message; the DNS paths |
| `crates/neko-tui/src/render.rs` | `ControlKind::Dns`, the five-state colour table, the `DoT/DoH` control in the header; 1 test |
| `crates/neko-tui/src/input.rs` | `Char('Z')` → `Action::Dns`, with the layout note; 1 test |
| `crates/neko-tui/src/{state,action,app,modal/mod}.rs` | `UiState::dns`/`set_dns`/`dns_on`, `Action::Dns`, the dispatcher, the `DnsStateChanged` branch, the §D9 flash; 3 tests |
| `bins/nekotui/src/dns.rs`, `bins/nekotui/src/main.rs` | **new** — the `dns` subcommand tree (`setup`/`status`/`doctor`/`guard --once`); 3 tests |
| `bins/nekotui-helper/src/main.rs` | the `dns-set`/`dns-flush` verbs and their validators; 2 tests |
| `scripts/zapret-ctr.sh`, `.ps1` | the `dns-setup` command and its rationale |
| `justfile` | `dns-ctr-setup`, `dns-ctr-status`, `dns-ctr-doctor`, `net-ctr-setup`; `setup` hints |
| `scripts/install-zapret.sh`, `.ps1` | both ecosystems prepared, neither activated; `--no-dns` / `-NoDns` |
| `packaging/linux/systemd/nekotui-dns-guard.service.in` | **new** |
| `packaging/macos/launchd/app.nekotui.dns-guard.plist.in` | **new** — verified with `plutil -lint` |
| `packaging/windows/README.md` | the `schtasks` line, and why `LIMITED` rather than `HIGHEST` |
| `upstream/adguardhome.toml` | **new** — the image pin (digest verified against the registry), and later `[config_schema]` + `[filters_source]` |
| `upstream/adguardhome-filters.toml` | **new** — the filter catalog: nine lists, two enabled, every one reasoned (ADR-0075) |
| `tools/xtask/src/main.rs` | `latest_release` split out; the image half of `upstream_check`; `ImageManifest` + reader; 1 test |
| `clippy.toml` | `doc-valid-idents` for the DNS prose (`DoH`, `DoT`, `DoQ`, `DNSSEC`, `AdGuard`, …) and `GitHub` |
| `fixtures/dns/**` | **new** — the OS-backend fixtures |
| `crates/neko-platform/src/dns_host_port.rs` | **new** — `HostPortState` (`Listening`/`Absent`/`Unknown`) and the host-port question the readiness wait asks before blaming the resolver (ADR-0070) |
| `crates/neko-runtime/src/dns/endpoint.rs` | **new** — the discovery of the address the runtime publishes on: `publish_address()`, `parse_colima_status`, `is_publishable_endpoint`, the process-wide cache and `forget()` (ADR-0071) |
| `scripts/verify-static.py` | `check_dns_subsystem()` |
| `docs/adr/ADR-0066…ADR-0075` | **new** — ten ADRs |
| `docs/architecture/dns-subsystem-decision-v1.md` | **new** — the input document, kept in the tree; later gained **§0.1**, the implementation status: what was built as decided, and the three places the outcome differs from the letter (D9's filtering, the list layer, and G3 turning out to be about the address) |
| `docs/architecture/adguard-home-operations.md` | **new** — the operational companion: what runs, how to enable it, **how to manage the lists**, and the measured peculiarities. Pinned by the verifier so a rename cannot silently lose the only "how do I actually do this" record |
| `docs/working/nekotui-rs-iteration-20-working.md` | **new** — the roadmap; §10.2 deviations, §10.5 the G3 measurement, §10.6 the address, §10.7 the dropped datagram, §10.8 the honest empty answer, §10.9 the button's label, §10.10 the filtering scope, §10.11 the catalog |
| `CHANGELOG.md`, `project.json` | the iteration's record |

Files changed **again** by the live pass (§2.9): `crates/neko-runtime/src/dns/{spec,engine,mod}.rs` (the
published address, the readiness question, the health budget), `crates/neko-runtime/src/zapret/carrier.rs`
(`PortPublish::on_host`/`is_wildcard`, `NEKOTUI_CTR_RUNTIME` first in `Carrier::detect`),
`crates/neko-control/src/dns.rs` (the endpoint threaded once, `Observation`, `Acceptance`, the canary
vocabulary), `crates/neko-domain/src/dns.rs` (`endpoint_at`, `is_publishable_endpoint`,
`is_pointed_at`), `crates/neko-tui/src/app.rs` (the flash names the observed endpoint),
`scripts/verify-static.py`, `CHANGELOG.md`, `docs/working/…`, and `docs/adr/ADR-0070` (partly superseded).

Files changed by the **filtering pass** (§2.10): `crates/neko-runtime/src/dns/spec.rs` (`DnsFiltering`,
`FILTERING_ENV`, `filtering_from_env`, `parse_filtering`, the generator's third argument and the three
comment constants), `crates/neko-runtime/src/dns/{engine,mod}.rs` (the one call site and the re-exports),
`scripts/verify-static.py` (the invariant that replaced "the resolver is an intermediary and not a filter"),
`README.md`, `CHANGELOG.md`, `project.json`, the roadmap's §10.10, and `docs/adr/ADR-0074` (new). That pass
introduced a Rust constant, `SECURITY_FILTERS`, to hold the two lists; the next pass removed it.

Files changed by the **filter-catalog pass** (§2.10, ADR-0075): `upstream/adguardhome-filters.toml`
(**new** — the catalog, and the switch), `upstream/adguardhome.toml` (the `[config_schema]` and
`[filters_source]` tables), `crates/neko-runtime/src/dns/spec.rs` (`FilterList`, `Manifest`, `ConfigSchema`,
`FiltersSource`, `manifest`, `filter_catalog`, `schema_version`, `FILTER_CATALOG_PATH`, `MANIFEST_PATH`,
the two `include_str!`s, the `filters:` block as a loop over the catalog, `SECURITY_FILTERS` **deleted**,
the rewritten filtering headers and footer, and the new
`the_generator_writes_every_key_the_manifest_names` test), `crates/neko-runtime/src/dns/mod.rs` (the
re-exports), `scripts/verify-static.py` (twelve catalog assertions in place of the two URL assertions),
`bins/nekotui/src/dns.rs` (the `setup` hint named the control's old label), `README.md`, `CHANGELOG.md`,
`project.json`, the roadmap's §10.11, and `docs/adr/{ADR-0074,ADR-0075}`.

## 4. Checks

Run after the last edit of the iteration, so these numbers are the tree's current state.

| Command | Status | Result |
|---|---|---|
| `cargo fmt --all -- --check` | passed | clean, re-run after the last edit |
| `cargo check --workspace --all-targets --all-features --locked` | passed | **zero warnings, and no `--exclude`.** Both halves are new: the command could not run at all without excluding `nekotui-win-helper`, and the two rustc warnings in `neko-runtime`'s `supervisor.rs` made it noisy when it did. See §8 |
| `cargo test --workspace --locked --no-fail-fast` | **823 passed / 2 failed / 1 ignored** | **no `--exclude` needed** (see §8). The two failures are `neko-platform::identity::tests::{a_pid_no_process_can_hold_is_gone, the_running_process_has_a_creation_time_identity}`, and they fail with `ps failed: Operation not permitted` — an **environment** restriction on the machine this pass was run from (`/bin/ps` cannot be spawned at all there, with or without a sandbox), not a defect in the code. `identity.rs` is unmodified. Per target: `neko-runtime` lib **261**, `neko-import` lib **123**, `neko-tui` lib **121**, `neko-control` lib **100** (+1 ignored), `neko-platform` lib **85** (+2 failed), `neko-domain` lib **48**, `neko-store` lib **27**, `xtask` **16**, `nekotui` **11**, `nekotui-helper` **10**, `neko-api` lib **7**, `nekotui-win-helper` **0** on this host (its 7 tests are inside the `#[cfg(windows)]` module), `nekotuid` **0**, integration 3 + 3 + 7, doctest 1 |
| `cargo clippy -p <crate> --all-targets --all-features --no-deps` | **0 on added lines** | see below — measured per **line**, not per crate |
| `sh scripts/package.sh macos` | **passed** | `cargo build --workspace --release --locked` finishes and `xtask package` stages `dist/darwin-arm64` (`nekotui`, `nekotuid`, `nekotui-helper`, `bin/`, README, notices). **No `nekotui-win-helper` in the macOS bundle** — the packaging was already right; only the build was broken |
| `scripts/verify-static.py` | **133 passed, 1 failed** | the failure is the pre-existing `check_archive_hygiene` (`dist`/`target` present in the working tree), unchanged and unrelated. `check_dns_subsystem()` alone contributes **50** assertions |
| `sh scripts/zapret-ctr.sh help` | passed | the new `dns-setup` line renders |
| `just --dry-run net-ctr-setup` | passed | emits `carrier`, `doctor`, `build`, `import` (home `package`), `status`, `dns-setup` (home `package`); `net-ctr-setup dev` forwards `dev` to **both** halves |
| `docker run … adguard/adguardhome:v0.107.79` | **run** | the resolver was started from the seed config on a machine with Colima, with `NEKOTUI_CTR_RUNTIME=/usr/local/bin/docker`; the container reached `Up` with `192.168.64.2:53->53/tcp` and `/udp` published (G1, §6) |
| `nekotui dns doctor` | **passed** | all six canary probes `ok` against the live resolver — `www.youtube.com/A`, `www.youtube.com/AAAA`, `discord.com/A`, `discord.com/AAAA`, `example.com/A`, `nekotui-canary-check.example.com/A` |
| `dig +notcp @192.168.64.2 example.com` / `dig +tcp` | **passed** | UDP answers in 193 ms, TCP in 3 ms, from the host (G3, §6) |
| `resolvectl dns <link> …` | **not-run** | macOS |
| `tcpdump -ni lo port 853` | **not-run** | no `tcpdump`; G2's reachability was checked by query instead |

**Clippy, measured by line rather than by crate — and why the distinction matters here.** A per-crate
count is useless for this iteration: the files are large (`neko-store/src/actor.rs`, `neko-tui/src/app.rs`)
and their warnings predate the work. So for every clippy warning the **primary span** was taken and
checked against the `+` hunks of `git diff -U0` for that file. Across the ten crates this iteration touched
(`neko-domain`, `neko-store`, `neko-platform`, `neko-runtime`, `neko-control`, `neko-api`, `neko-tui`,
`nekotui`, `nekotui-helper`, `xtask`): **0 warnings on added lines**, 65 pre-existing on untouched lines
in 31 file/lint pairs. The two files the canary fix touches are **new files** (`dns_probe.rs`,
`neko-control/src/dns.rs`), so every one of their lines is an added line, and `cargo clippy -p neko-platform
-p neko-control --all-targets --all-features` reports **nothing at all** in either of them.

**One warning was introduced and fixed rather than left.** `crates/neko-control/src/dns.rs:734:34` —
`clippy::doc_markdown` on the word `IPv6` in `points_at_us`'s new doc comment. The fix is backticks, not an
`allow` and not an entry in `clippy.toml`'s `doc-valid-idents`: that list exists for spellings the
workspace's prose uses, and its own comment says a word added to silence a genuine hit is how the list
stops meaning anything. `IPv4`/`IPv6` are already backticked in this file's neighbours
(`neko-domain/src/dns.rs:369`), so the fix is also the local convention. Adding them to the list instead
would have moved the warning count of two crates nobody touched.

Three warnings in `crates/neko-runtime/src/zapret/carrier.rs` (`similar_names` ×2 at 804/873,
`unnested_or_patterns` at 1053) look like ours because the file was extended. They are **not**: the
constructs are byte-identical at `HEAD`. They were left alone — that is WSL-invocation code, it cannot be
executed on this machine, and changing it to satisfy a lint would be touching the untestable.

`crates/neko-control/src/dns.rs` ends at **zero** (was 18: 11 × `unused_async_trait_impl`, 2 ×
`unused_self`, one `assigning_clones`, one `needless_pass_by_value`). The fixes are substantive rather
than silenced: `generate_password` and the test double's `refusal` became associated functions (neither
needs `&self`), the `unused_async_trait_impl` allow is **one attribute on the `impl DnsEffects for
FakeDns` block** with the reason stated (the signatures belong to the trait, not to the double), and the
message rewrite uses `clone_into` — which is what the write actually is, a replacement of the text in an
existing buffer.

**Test functions added: 133** (measured, not estimated: `739` `#[test]`/`#[tokio::test]` attributes at the
base commit `49fc81c` against `872` in the working tree, and the per-file diff over every changed `.rs` file
yields the same number). The new DNS files carry **118**: `neko-control/src/dns.rs` 27,
`neko-platform/src/dns_probe.rs` 15, `neko-domain/src/dns.rs` 14, `neko-runtime/src/dns/spec.rs` 19,
`neko-platform/src/system_dns.rs` 12, `neko-runtime/src/dns/engine.rs` 6,
`neko-platform/src/dns_host_port.rs` 5, `neko-runtime/src/dns/secret.rs` 5,
`neko-runtime/src/dns/endpoint.rs` 5, `neko-runtime/src/dns/presets.rs` 4, `bins/nekotui/src/dns.rs` 3,
`neko-runtime/src/dns/control.rs` 3. The remaining **15** are additions to files that already had tests —
`crates/neko-runtime/src/zapret/carrier.rs` +4 (9 → 13), `neko-tui/src/app.rs` +3 (14 → 17),
`bins/nekotui-helper/src/main.rs` +2 (8 → 10), and one each in `neko-runtime/src/zapret/exit.rs` (17 → 18),
`neko-api/src/wire.rs` (6 → 7), `neko-store/src/migrations.rs` (5 → 6), `neko-tui/src/input.rs` (4 → 5),
`neko-tui/src/render.rs` (9 → 10) and `tools/xtask/src/main.rs` (15 → 16).
`bins/nekotui-win-helper`'s seven tests moved from `main.rs` into the `#[cfg(windows)] mod windows` without
changing count, which is the fix §8 describes.

## 5. Decisions

1. **The bonus subsystem is arranged so it cannot become a dependency** (ADR-0066 decision 2). Zapret and
   TUN unblock what they unblock independently of this, and nothing in either may require the resolver to
   be up. That is why the resolver has its own container, its own lifecycle and its own failure mode, and
   why `install-zapret`'s DNS half is best-effort: a failed resolver must not be able to fail an install.
2. **`dns-setup` needs no carrier and no state directory, and both refusals are reasoned rather than
   omissions.** The image belongs to the daemon (global, like the zapret image); the seed config belongs
   to the home (resolved by the product through `in_home`). The `package` home is therefore exactly
   right — and a runtime that exists but is not running is a warning with exit 0.
3. **`net-ctr-setup` composes the two recipes as dependencies with the home forwarded**, not as `just …`
   calls in its body. A body call would repeat the zapret half's three steps in a second place that has
   to be remembered. Verified by dry run for both homes.
4. **No new TUN-bypass mechanism, and a per-container one is refused** (ADR-0069). The contract is
   enumerated per **interface**, so a per-container rule is not merely unnecessary — it is a silent
   failure mode, because a container under a different name would lose its bypass and still read as
   working. Pinned by the verifier as an absence.
5. **Restore before stop, and a failed restore does not stop the engine** (ADR-0068). Stopping it would
   leave the machine pointing at a resolver that is not running, which is the one outcome the ordering
   exists to prevent.
6. **Ownership and intent are two flags, not one** (the roadmap's §10.2 О8). The guard's rollback must clear ownership
   and must **not** clear intent, or the subsystem would turn itself off after a reboot.
7. **`Degraded` is amber and `On` is lilac.** The colour is read from the observed state, never from the
   intent (ADR-0037/0052), and amber is reserved for the one state a user has to act on.
8. **The disclosure moved from a modal to the success flash, and that is a weakening, recorded as one**
   (the roadmap's §10.2 О13). `Z` is a toggle, not a dialog; adding a modal only to satisfy §D9's letter would add a
   step the neighbouring `Zapret` control does not have. The cost is real — the line is transient — and
   it is recorded rather than argued away.
9. **The pre-existing failures were measured before any of them was touched.** Two rustc warnings in
   `supervisor.rs`, seven `E0425`s in `nekotui-win-helper`, three `neko-platform` test failures and one
   static-verifier failure were each established with the command that shows them, against `HEAD`. Three of
   them were then fixed (§8) — the two warnings, the seven `E0425`s, and one of the three test failures —
   and the rest are left in place with the reason: the two `identity` tests need a spawnable `/bin/ps`, and
   `check_archive_hygiene` fails on the working tree's own `dist`/`target`. The clippy census was rebuilt to
   be per-line for the same reason: a per-crate count cannot tell our warnings from theirs.
10. **The port stays 53 on every platform; the *address* is the variable** (ADR-0071). "Make the port
    configurable" is the change that looks like the fix and is not: macOS `networksetup` and Windows
    `Set-DnsClientServerAddress` name an **address**, not an `address:port`, so a resolver on `:5353`
    cannot be pointed at by the operating system at all. The invariant becomes **a specific address,
    never a wildcard** — which is also why a per-container TUN rule stays refused.
11. **The withdrawn repair was removed rather than replaced** (ADR-0071). `--port-forwarder grpc` and the
    `pf` anchor `com.apple/nekotui-dns` existed to deliver a loopback publication; with the address as the
    variable they are unnecessary, and deleting them **removes** a privileged surface rather than adding
    one. This is the one place in the iteration where a fix made the product smaller.
12. **A health observation spends a budget, it does not count attempts** (ADR-0072). `HEALTH_BUDGET` is the
    same `SWEEP_TIMEOUT` as the single probe it replaces, because it runs on the status-refresh path and on
    every pass of the guard's loop. The cost in the failure case is therefore unchanged; the accepted
    price is that a *warm* answer slower than 1000 ms is now reported `Unanswered`.
13. **An honest empty answer is an answer, and the three canary questions are named** (ADR-0073).
    `NOERROR` with an empty ANSWER and a SOA is `NoData`, not a failure; `NOERROR` with nothing behind it
    stays `Unusable`, so the forgery the verdict catches is not weakened. `A` for a positive name and the
    control accept only `Ok` — that is the probe that proves the resolver returns *addresses*; `AAAA` for a
    positive name accepts `Ok` or `NoData`, because it is the forgery probe and a name need not have
    `AAAA` records at all. The negative control accepts only `Ok`, which for a negative question means
    either shape of honest negative answer. §D7's letter is kept where it is satisfiable, and the
    departure is recorded rather than argued away.
14. **A failure that names the wrong component is treated as a defect in the diagnosis, not in the
    component.** This is the through-line of ADR-0070…0073: a readiness timeout blamed a healthy resolver,
    an incident blamed a resolver that had answered correctly, and a status line called a working resolver
    `Degraded`. Each fix makes the product **ask** — the host about the port, the runtime about the
    address, the zone about whether the name has records of that type — instead of assuming.
15. **The header control is named by its transports, because both are in use** (the roadmap's §10.9).
    `DoT/DoH` rather than `DNS`: the label is the one fact the key and the colour cannot carry, and naming a
    single protocol would be a claim the seed config does not make — every operator in
    `presets::CANDIDATES` has a `tls://` and an `https://` candidate, `sweep` keeps **each** that answers
    rather than picking one per operator, and `upstream_mode: parallel` asks them all. Measured: three DoT
    upstreams and two DoH ones.
16. **The resolver filters, and only what is known to be malicious** (ADR-0074, §2.10). ADR-0066's argument
    against filtering was about **curation** — an ad list's false positive is indistinguishable from the
    blocking the subsystem exists to avoid — and it does not reach a domain whose only purpose is harm. So
    the scope is two `purpose:security` lists and nothing else. The switch is `NEKOTUI_DNS_FILTERING=off`,
    not an edit to the generated config: that file is rewritten on every activation, so the obvious edit
    would be silently undone — which is why the generated comment names the variable instead.
17. **The lists are a file, and a refusal is named rather than omitted** (ADR-0075, §2.10). ADR-0074 drew
    the line and left it in a Rust constant, with the refusals expressed as **absences** the verifier
    pinned — a negative that exists only while someone remembers to check it, and one that answers the
    wrong question: "we do not use the AdGuard DNS filter" is a decision, "the string `filter_1.txt` does
    not appear here" is a side effect of one. `upstream/adguardhome-filters.toml` holds both, each entry
    with an `enabled` and a `why`. That is affordable because a disabled entry is **never downloaded,
    never refreshed and never loaded** — read out of the pinned image's `filter.go`, not out of its wiki,
    and then confirmed on a live container (two lists loaded, two cache files, zero rules for the seven
    refusals).
18. **One home for every fact that would otherwise be duplicated nine times** (ADR-0075). The catalog
    carries **no URLs**: `[filters_source]` in `upstream/adguardhome.toml` states the registry base and the
    `filter_{id}.txt` pattern once, and `FilterList::url` applies it — so a registry that moves is one line
    rather than nine. `schema_version()` **reads** `[config_schema].version` rather than restating it,
    because that is the one field AdGuard Home acts on: a value behind `configmigrate.LastSchemaVersion`
    makes it rewrite our config through its own migration, which is a silent divergence from what we
    generated. And the key sets the generator writes are recorded as a checklist joined by a test on each
    side — so a digest bump is a checklist to walk rather than a hunt for hardcoded points.

## 6. Manual verification

Two of the four gates were closed on a machine with Colima and a real `docker` CLI, and three defects
came out of it (§2.9). The rest is `not-run`, and none of it is claimed as working. What was verified
instead is stated for each.

| What | Status | Evidence |
|---|---|---|
| **G1** — AGH starts from the seed config without the wizard; `schema_version: 34` accepted | **run, passed** | the container is `Up` with `192.168.64.2:53->53/tcp`, `192.168.64.2:53->53/udp` and `127.0.0.1:3000->3000/tcp` published, and it answers queries — which is only possible if AGH accepted the seed config at `schema_version: 34` and did not enter its setup wizard. The image is pulled by digest, never built |
| **G2** — no SOCKS upstream in AGH; 853/443-by-IP reachability | **not-run** | no way to observe the egress path here. What *was* verified: the upstream policy is enforced by `DnsUpstream::parse`, which accepts only `tls://<ip>[:853]` and `https://<ip>[:port]/path` and rejects a hostname — pinned by tests; and `nekotui dns doctor` reports the runtime's answer for the image |
| **G3** — publishing port 53 without root | **run, passed, and the question was wrong** | `-p 192.168.64.2:53:53/udp` and `-p 192.168.64.2:53:53/tcp` both work from an ordinary account. Measured from the host: `dig +notcp @192.168.64.2 example.com` → answer in **193 ms**, `dig +tcp` → answer in **3 ms**. The *original* form of this gate — "publish `127.0.0.1:53`" — is **impossible** on macOS/Colima: Darwin refuses `bind(127.0.0.1:53)` with `EACCES`, permits `bind(0.0.0.0:53)` (permission passes, `EADDRINUSE`), `mDNSResponder` holds `*.53` on the host, and Colima's default `ssh` forwarder carries no UDP at all. That is ADR-0071 |
| **G4** — `systemd-resolved` apply/rollback without `revert`, and behaviour on NM reconnect | **not-run** | macOS. The Linux commands are argv lists with tests on the exact vector, including `resolvectl flush-caches` on both apply and restore |
| the canary's six questions against the live resolver | **run, passed** | `nekotui dns doctor`: all six `ok`, including `discord.com/AAAA` (an honest `NoData`) and the negative control. This is the pass that step 4 of the transaction runs, and the pass that refused to enable a working resolver before ADR-0073 |
| the readiness wait against a real mapping | **run, passed, after a fix** | the engine now asks `neko_platform::dns_host_port::host_port_state` before blaming the resolver (ADR-0070). `nc -z 127.0.0.1 53` succeeding is **not** evidence the container is reachable — `mDNSResponder` answers it |
| a health observation against a cold UDP mapping | **run, passed, after a fix** | three cold mappings in a row reported `Serving` after ADR-0072's budget was introduced (3/3); before it, `Unanswered` on a mapping that had just been published |
| the full `enable` transaction (steps 7–9: snapshot, apply to the OS, the OS-path canary) | **run by the user, not from here** | the user enabled it from the TUI and the machine's resolver **is** `192.168.64.2` on all five interfaces, with the guard's mirror holding the pre-apply snapshot and `intent`/`enabled_by_us` set (§6.1). Driving it from this shell was not possible: it needs elevation, and there is no passwordless `sudo` here |
| `docker kill` → the guard rolls back | **not-run** | needs a completed enable to roll back from. The guard's outcome mapping is pinned: only `RollbackFailed` is a failed pass |
| a port-53 conflict is named | **not-run** | `DnsIncidentReason::PortLost` carries the holder in its detail, and `HostPortState::Absent`/`Unknown` are distinct from `Listening` |
| reboot behaviour (`guard --once`) | **not-run** | cannot reboot. The one-pass entry point, its exit status, and the units that call it are in the tree; `plutil -lint` passes on the plist |
| Windows script paths | **not-run** | no `pwsh`/`powershell` on this box; `verify-static.py` does not parse the `.ps1`, so the PowerShell changes are **reviewed, not executed** |
| Linux/Windows address discovery | **not-run** | the runtime there binds the published port on this machine, so the answer is loopback and the behaviour is **unchanged** from `DnsRun::from_paths`; the property is pinned by a test on all platforms, but only the macOS path was measured end to end |

### 6.1 The live machine, measured

Run on the working machine after the user's own sequence: **enable → TUN on/off → resolver off → resolver
on**. Every row below is a command that was executed, and the whole set is what §6's `not-run` marks were
cleared against.

| What was asked | Command | Result |
|---|---|---|
| The resolver's own state | `nekotui dns status` | **`On`**, endpoint `192.168.64.2:53`, **coverage 5/5**, **canary pass**, no incident |
| Its upstreams | the same | `tls://1.1.1.1`, `https://1.1.1.1/dns-query`, `tls://9.9.9.9`, `tls://8.8.4.4`, `https://8.8.4.4/dns-query` |
| Is the machine actually using it? | `scutil --dns` | resolver **#1** is `nameserver[0] : 192.168.64.2` |
| Every interface, not just the first | `networksetup -getdnsservers <svc>` | `Wi-Fi`, `iPhone USB`, `ProtonVPN`, `V2BOX`, `incy` → `192.168.64.2`; `Thunderbolt Bridge` → none set (it holds no IPv4 address) |
| Does the OS path resolve? | `nslookup example.com` | `Address: 192.168.64.2#53`, real addresses returned |
| The canary, all eight questions | `nekotui dns doctor` | **6/6 direct probes `ok`** (including `discord.com/AAAA` as an honest `NoData`) **and 2/2 system probes `ok`** — this is step 4 *and* step 8 of the transaction |
| Is the cacher caching? | two `dig` for the same name | **64 ms → 9 ms** |
| Are blocked sites resolved? | `dig @192.168.64.2 <site> A` | `www.youtube.com` 8 answers, `discord.com` 5, `x.com` 1, `telegram.org` 1 — all `NOERROR` with real addresses |
| The off→on cycle | `docker ps` + the mirror file | `nekotui-dns` **Up 27 s** (freshly restarted), the mirror's `generation` is **2**, and the journal carries **no incident** |
| The guard's mirror (ADR-0068) | `dns-snapshot.json` | `intent: true`, `enabled_by_us: true`, and — the part that matters — the pre-apply snapshot records **all five services with `"servers": []`**. The machine had no DNS servers set before we applied, so "put it back exactly as it was found" is a real restore here and not a no-op |
| The container's own policy | `docker inspect nekotui-dns` | `unless-stopped`, mounting `…/NekoTUI/dns/conf` and `…/NekoTUI/dns/work` — ADR-0067's two deliberate opposites of an exit |
| The UI password file | `ls -l dns-ui-password` | `-rw-------` (0600), as ADR-0066 requires |
| **zapret is undisturbed** | `docker ps`, `nc -z 127.0.0.1 2081` | `nekotui-zapret-exit-2081` **Up 12 h**, `127.0.0.1:2081->1080/tcp`, port **open** — its own dedicated SOCKS slot, untouched by the whole DNS sequence |
| zapret's errors are not ours | `docker logs --timestamps` | its last errors are stamped **18:02**, an hour before the DNS container started at **19:16:30**. It has trouble of its own with `1.1.1.1:853` and resolves `www.workbuddy.ai` to `0.0.0.1` — that is the exit's *own* resolver, which ADR-0069 deliberately left alone |
| **No TUN residue, routes** | `netstat -rn -f inet` | **no route is pinned to any `utun`**, and there is **no `0/1` + `128.0/1` split-default** — the two things a TUN that failed to come down leaves behind |
| No TUN residue, interfaces | `ifconfig utun0…6` | the interfaces exist but **not one of them holds an IPv4 address**, so none is a TUN session |
| The teardown itself | the product's log | `about to apply the TUN slot desired_tun=false` → `the TUN slot apply returned tun_up=false error=None` — a clean stop with no error |
| **The resolver's egress during the TUN test** | the product's log | while the TUN was up, sing-box carried `192.168.64.2 → 9.9.9.9:853`, `1.1.1.1:853`, `8.8.4.4:853`, `1.1.1.1:443` and `8.8.4.4:443`. Those are the resolver's DoT/DoH upstream queries, **inside the tunnel** — ADR-0069's claim, measured for the first time rather than argued |

Two things did **not** hold up, and both are in §2.9 as defects 5 and 6: `nekotui dns guard --once`
reported `Ready` and "the system resolver is not pointed at us" on a machine that `dns status` described,
two seconds later, as `On` at `192.168.64.2:53`. Both are fixed.

One thing is still open and is a recorded decision rather than a defect: **the boot-guard unit is not
installed.** `~/Library/LaunchAgents` holds `app.nekotui.nekotuid.plist` and `com.nekotui.daemon.plist` and
no `app.nekotui.dns-guard.plist`, so after a reboot the periodic re-arm is `nekotuid`'s and the one-pass
guard never runs at login. That is exactly the open question `project.json` carries as its next
iteration's item 3.

### 6.2 The filter catalog, measured on a second container

The claim ADR-0075 rests on — a disabled list is never downloaded, never refreshed and never loaded — was
read out of the pinned image's `filter.go`, and then checked rather than believed. The golden config was
extracted from `spec.rs`'s own test into a scratch conf directory under `$HOME` (not `/tmp`: Colima shares
only `$HOME`, and a `/tmp` bind mount silently becomes an *empty directory*, on which AdGuard Home serves its
install wizard and looks healthy while loading nothing), a second container `nekotui-dns-catalog-check` was
started from it, and it was asked what it had loaded.

| What was asked | Result |
|---|---|
| `GET /control/filtering/status` | **all nine** entries, `enabled` true for ids 11 and 30 and false for the other seven |
| `rules_count` | **3 173** and **38 206** for the two enabled lists, **0** for every disabled one |
| `<work>/data/filters/` | exactly **two** files, `11.txt` and `30.txt` — none of the seven disabled ids |
| `11.txt` vs the registry's `filter_11.txt` | same rule count (3 173); the container's copy is 322 B smaller, which is the `!` comment header AdGuard Home strips |
| a URLHaus-only domain in `11.txt` | present (`0.232.205.92.host.secureserver.net`) |
| an ad-only domain in `11.txt` | absent (`affectionatestorage.com` is in `filter_1.txt`, not in `filter_11.txt`) |

The same inspection was then run against the **live** container, and it is where the id defect of §2.10 was
found: `docker exec nekotui-dns` showed `id: 1` on the entry whose URL is `filter_11.txt`, and the cache held
`1.txt` at 177 968 lines beginning `||affectionatestorage.com^` — the AdGuard DNS filter, an ad list —
answering `dig @192.168.64.2 affectionatestorage.com A` with `0.0.0.0`. Both containers were removed and the
scratch directory deleted after the measurement; the live one was left running and is limitation 15.

## 7. Known limitations

1. **The whole transaction has now run, but not from *this* process.** The user enabled the resolver from
   the TUI on the working machine, cycled the TUN, and turned the resolver off and on again; §6.1 records
   what that left behind, and it is all correct — `On`, coverage 5/5, the machine's resolver #1 at
   `192.168.64.2`, a clean restore snapshot, and no TUN residue. What was **not** run from here is steps
   7–9 driven by this checkout: pointing the operating system at the resolver needs elevation, and this
   shell has neither passwordless `sudo` nor a terminal. So the transaction is now *observed to have
   happened*, and its argv and its order are tested; what is still missing is a scripted run of it.
2. **The boot-guard unit is not installed** (§6.1). After a reboot the periodic re-arm is `nekotuid`'s, and
   the one-pass guard never runs at login, so a machine whose container runtime is not up yet has nothing
   putting its resolver back until the next tick. This is the decision `project.json` carries forward
   rather than an oversight — installing a second root-adjacent unit is a choice, not a default.
3. **The §D9 disclosure is a transient flash.** Recorded in the roadmap's §10.2 as a weakening; a permanent line in the
   panel is the candidate fix.
4. **`DNS_STATUS_PATH` is declared but not registered.** The state rides in `StatusSnapshot` so the header
   cannot draw three subsystems from three different moments. The path is pinned by a test so that a
   rename breaks the client loudly instead of turning a `404` into "off".
5. **The `unused_async_trait_impl` allow is an allow.** It is one attribute on one block with its reason
   written down, and the trait's signatures are not the double's to change — but it is still an
   allowance, and a future reader should know it was chosen over rewriting the double as synchronous,
   which would have stopped it being a stand-in for the type the saga is written against.
6. **Three pre-existing clippy warnings in `carrier.rs` were left in place**, deliberately: they are in
   WSL-invocation code that cannot be executed here.
7. **The Windows half of the distribution work is unexecuted.** `install-zapret.ps1`, `zapret-ctr.ps1`
   and the `schtasks` line were reviewed and follow the file's existing conventions, but no PowerShell was
   available to run them.
8. **`nekotui doctor` / `self-check` count the zapret storage partition in `{n} groups`** — a known
   cosmetic inconsistency that predates this iteration and was not touched.
9. **A resolver that suppresses `AAAA` by answering `NoData` is not caught by the `AAAA` probe**
   (ADR-0073). The forgery the probe was added for — a fabricated `AAAA` — is still caught, because that
   is a bogon address or `NXDOMAIN` with `aa`. The suppression case is caught elsewhere: the control must
   still return real addresses, and step 8 resolves both positive names through the operating system,
   where a `NODATA` for `www.youtube.com` fails the transaction. The gap is real and one case wide.
10. **The negative control exercises only one of the two shapes of honest negative answer.** It asks a name
    under `example.com`, which answers an empty `NOERROR` with a SOA and never `NXDOMAIN`. A name under
    `.invalid` (reserved by RFC 6761, measured to return `NXDOMAIN`) would exercise the other. Both shapes
    are now accepted, so the control's job — catching a resolver that *invents* an answer — is unchanged;
    the missing coverage is of the `NXDOMAIN` branch of `judge_negative`.
11. **The stale incident is not cleared by a successful probe.** `dns doctor` and `dns status` print the
    journal's `last_incident`, which survives until the next successful `enable` clears it. After the
    canary fix, a user who had pressed `Z` before still sees the old `canary_failed` line until they press
    `Z` again — accurate as history, confusing as a status line. On the live machine the incident **is**
    clear, because the enable that followed succeeded.
12. **A filter list that drifts into blocking a canary name would make the resolver un-enableable**
    (ADR-0074). The canary is step 4 *and* step 8 of the transaction, so the enable fails closed and refuses
    rather than pointing the machine at a resolver that cannot pass its own health check — the failure names
    the blocked name, so it is diagnosable, but the cause is a list changing under the product rather than
    anything the user did. Both lists were measured not to block `example.com`, `www.youtube.com` or
    `discord.com`, and no allow-list guards against drift here: the canary's names live in `neko-control`,
    which `neko-runtime` may not depend on, so an allow-list would mean moving the names down a crate.
13. **The container must reach `adguardteam.github.io` to fetch the lists, and the product does not report
    whether it did.** If the fetch fails, AdGuard Home starts with no rules and logs it — the degradation is
    "filtering is off", which is the safe direction, but `nekotui dns doctor` does not yet report the loaded
    rule count, so the state is invisible from the product's side.
14. **The filtering scope is verified statically, not against a live list.** The catalog's enabled set and
    its properties are pinned in `verify-static.py`, and the canary-safety measurement in §2.10 was taken by
    hand against the lists as they stood on 2026-10-04. A test cannot re-take it: the lists change, and the
    repository has no network in its test suite. What protects the enable path is the canary itself, which
    fails closed (limitation 12).
15. **A resolver already running on the old numbering stays ad-blocking until it is re-enabled.** §2.10
    found the live container loading `filter_1` (an ad list) under the label "URLHaus", because ADR-0074's
    config gave that entry `id: 1` and AdGuard Home caches by id. The fix is in the generator, but the
    container's config file is written **on activation** — so a machine that already has the resolver on
    keeps the old file, and therefore the old list, until `Z` is cycled off and on again. Nothing here
    restarted it: pointing the operating system's resolver needs elevation, and doing it unasked would
    change a working machine's DNS. The stale cache files are unreferenced rather than deleted, so they cost
    disk until the work directory is cleaned.
16. **A catalog entry cannot be changed without a rebuild, and `id` cannot be changed at all without a
    re-download.** Both files are `include_str!`-embedded, which is the trade ADR-0075 records: an
    editable-at-run-time file that decides what a resolver refuses is one an attacker with write access to
    the install directory can turn into an allow-list. And because the id names the cache file, renaming an
    entry's id re-downloads it under a second name and leaves the first behind.

## 8. What the iteration fixed in the repository itself

Most of the diff is the DNS subsystem. This section is the part of it that is not, and §4 points here
twice — once for the missing `--exclude` and once for the clean `cargo check`.

1. **`nekotui-win-helper` compiles on every platform, so `--exclude` is gone.** The crate's
   implementation moved from `main.rs` into `windows.rs`, and the new `main.rs` is the entry point
   everywhere: `#[cfg(windows)] mod windows;`, plus a `main` that off Windows refuses **by name** —
   `"{EXE_NAME} is the Windows TUN helper and this is not Windows"`. Before this, the seven `E0425`s it
   produced on macOS and Linux forced `cargo check` and `cargo test` to carry
   `--exclude nekotui-win-helper` for the life of the repository, which is a gate with a hole in it. Both
   commands now run over all thirteen members with no exclusion, and all three CI platforms build the
   binary. The off-Windows arm is a refusal rather than an empty success on purpose: a Windows package
   that forgot to ship the real `.exe` would otherwise exit 0 and read as a helper that had done its job,
   and the exit status is the only thing the caller has to go on.
2. **`supervisor.rs`: two warnings, fixed substantively rather than silenced.** The Unix arm of the stop
   path destructured `SlotProcess` with a `let … else` whose `else` was `unreachable!()`, and the portable
   fallback used an `if let` over the same single-variant enum. Both are now what they should have been:
   the Unix path is a **plain binding** — a refutable pattern is a compile error, so a future Unix variant
   stops the build instead of panicking on a machine nobody is watching — and the fallback is an
   exhaustive `match`, so a new variant cannot be silently skipped on Unix either. This is the change that
   makes `cargo check --workspace --all-targets --all-features` report **zero** warnings; it had never
   been clean before this iteration.
3. **`clipboard.rs`: one of the three pre-existing `neko-platform` failures was a test asserting that
   macOS is Windows.** `windows_file_url_round_trips_through_the_importer_parser` fed `C:\…` through
   `Url::parse` and then through `Url::to_file_path`, which is *defined* per platform — on macOS the same
   URL yields `/C:/…`. The platform-independent half now runs everywhere (the URL parses at all, and its
   scheme is `file`), and the round trip sits behind `#[cfg(windows)]`. So the three failures §5
   decision 9 measured are now **two**, and the two that remain are the `identity` tests that cannot spawn
   `/bin/ps` on this host.

## 9. Next

1. **Install the boot-guard unit, or decide not to.** It is the one piece of §D8 that is built and never
   runs: `packaging/macos/launchd/app.nekotui.dns-guard.plist.in` lints, the systemd and Task Scheduler
   halves are written, and none is installed (limitation 2, §6.1). The question is not mechanical — it is
   whether a second root-adjacent unit that writes the machine's resolver is worth closing the
   login-vs-boot window on macOS and Windows, and `nekotuid` already covers the periodic half.
2. **Drive the transaction from a script once, on a machine with elevation.** The user has now run it by
   hand and §6.1 records the result; what is still missing is a repeatable run — `enable`, `disable`,
   `enable` — that asserts the machine's resolver is put back to exactly the snapshot the mirror holds.
   That is the last untested edge of "put it back exactly as it was found".
3. **Run G2 and G4** — a reachable `tls://` upstream, and `systemd-resolved` on a Linux host, including a
   NetworkManager reconnect. Both remain `not-run`, and both need a machine this one is not.
4. **Integration tests behind the `extended.yml` flag**: `docker kill` → the guard rolls back; TUN on/off
   ×10; a busy port 53; an IPv6 leak; a simulated reboot through `guard --once`.
5. **Move the negative control to a name under `.invalid`** (ADR-0073, limitation 10), so that the
   `NXDOMAIN` branch of `judge_negative` is exercised by something. The measured evidence is in §2.9;
   both shapes are accepted, so this is coverage rather than a fix.
6. **Consider clearing `last_incident` when a direct canary pass succeeds** (limitation 11), or labelling
   it as history in the two commands that print it. A stale incident that names a fault which has been
   fixed is the one thing in this subsystem that reads as a live status.
7. **Consider replacing the §D9 flash with a permanent panel line**, since a transient disclosure is the
   one place the privacy promise is weaker than intended.
8. **Write the `ExitNetwork.resolver` note into `zapret-open-work.md`**: the zapret exit's resolver also
   needs a list of alternatives for when 853 is blocked. Out of scope here; the document's §1 raised it.
9. **§D10 (the tunnel tier) stays unbuilt**, as the document requires: its trigger is G2, and G2 is
   `not-run`.

**Answered rather than carried forward.** "Decide G3's fallback — if `127.0.0.1:53` cannot be published on
macOS, `pf rdr` under an anchor" was the previous version's third item. The answer is **no**: the port was
never the variable, the address is, and the `pf` anchor was withdrawn along with `--port-forwarder grpc`
(ADR-0071, §5 decision 11).
