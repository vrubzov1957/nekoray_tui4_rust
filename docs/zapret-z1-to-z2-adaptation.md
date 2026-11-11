# Porting a zapret1 strategy to zapret2 — the adaptation contract

**Status:** implemented; §5.1 is the measured z1↔z2 parity and §5.2 the two defects that run found in
the design, §6 is the checklist a port has to satisfy, §7 lists the deviations the vendored corpus
already carries, §8 is what this document does **not** establish, §9 records the one correction we made
to the corpus and why the ports stay in the community's dialect instead of being rewritten.
**Date:** 2026-11-11 (iteration 70).
**Scope:** how a strategy written for `nfqws` (zapret1) becomes a strategy for `nfqws2` (zapret2), what
must be true for the two to behave the same, and where the difference between them is a mechanism
rather than a translation. It does not describe the IR (`docs/architecture/`) or the exit bundle
(`zapret-dev-runbook.md`); it describes only the mapping.

## 1. The two engines this document is about

Every claim below is about these exact versions. A rule quoted from a different release is a different
rule — the `tcp_ts_up` story in §4.1 exists precisely because zapret2 changed behaviour between
`nfqws` and `nfqws2` while keeping the same flag names.

| | zapret1 | zapret2 |
|---|---|---|
| Engine binary | `nfqws` | `nfqws2` |
| Pinned version | **`v72.13`** (`upstream/zapret.toml`) | **`v1.0.6`** (`upstream/zapret2.toml`) |
| Repository | `github.com/bol-van/zapret` | `github.com/bol-van/zapret2` |
| Licence | MIT | MIT |
| Strategy language | C, fixed set of `--dpi-desync` modes | Lua, `--lua-desync=<function>:<args>` |
| Lua ABI | — | `lua_compat = 6` (`upstream/zapret2.toml` `[lua]`) |
| Vendored lua | — | six modules pinned by SHA-256 (`zapret-lib`, `-antidpi`, `-auto`, `-obfs`, `-tests`, `-pcap`) |
| Corpus we ship | Flowseal `zapret-discord-youtube` | `zapret2-youtube-discord` **`2.11 / 7d5aec1`**, plus `bobr-1` (`upstream/zapret2-youtube-discord.toml`, `upstream/bobr.toml`) |

The corpus and the engine are two different pins and both matter: a preset is only faithful for the
engine it was written against, and a preset corpus that pins a revision is reproducible while one that
does not is a moving target. `upstream/zapretgui.toml` (`21.1.1.7 / 4ee81652`) is the third supplier and
the only one that ships zapret2 presets of its own rather than a port of Flowseal's z1 `.bat` files:
its two `general ALT9 1.9.4/1.9.5` presets carry ZapretGUI's own Lua modules, prose `--name` lines
and `BuiltinVersion: 2.25`. "Of its own" is about authorship, not about being unrelated — at
command-line level they are the same ALT9 family, and
`packaging/zapret-pack/known-duplicates.toml` (`ADR-0198`) records exactly how close each pair is.
No strategy in the shipped catalogue is a strict near-duplicate of a Flowseal one.

## 2. Why the two engines cannot share one IR

This is the fact that makes the whole document necessary, and it is architectural rather than
cosmetic.

A zapret1 strategy is **translated**: `neko-import` parses the `.bat`/profile, projects each
`--dpi-desync` mode onto a `Technique` variant, and `neko-runtime`'s argv compiler renders that IR back
into an `nfqws` command line. The IR is a *model* of what the strategy means, and the compiler is free
to emit it in any order the engine accepts (which is why ADR-0191 exists — see §4.2).

A zapret2 strategy is **carried**: `Nfqws2Program` (`crates/neko-domain/src/zapret.rs:283`) holds the
preset's own `--blob` declarations, its own `--lua-init` modules and its own per-profile
`--lua-desync` calls, and `compile_nfqws2.rs` re-emits them in order. There is no `Technique` on that
path at all.

The reason is that the zapret2 vocabulary is open: `--lua-desync` names a **Lua function**, and the
pinned lua defines 235 of them (`packaging/zapret-pack/lua-index.txt`), with arguments that are the
function's own (`pos`, `seqovl`, `blob`, `tcp_ts`, `ipfrag_disorder`, …). A `Technique` enum that
modelled them all would be a second, lossy copy of the engine. So the product models zapret2 strategies
as programs and zapret1 strategies as techniques, and **a z1→z2 port is a rewrite of the program, not a
conversion of the IR**.

Consequence for this document: the parity rules below are rules for a *person* (or a script) writing
the zapret2 program, not rules a compiler can enforce. What the product can enforce is that the
program is loadable and that its references resolve — which is what
`lab/z2/z2_bundle_audit.py` checks, and what §8 records the result of.

## 3. The parity contract

One row per zapret1 knob that a strategy in our corpus actually uses, with the zapret2 spelling and the
source of the claim. "Corpus use" is the count of exported bundles that carry the flag
(`tmp/z2-audit`, 186 bundles: 165 `nfqws`, 21 `nfqws2`).

| zapret1 (`nfqws`) | zapret2 (`nfqws2`) | Corpus use | Evidence |
|---|---|---|---|
| `--dpi-desync=fake` | `--lua-desync=fake:blob=…` | 2953 `--dpi-desync` | `lua/zapret-antidpi.lua` `fake` |
| `--dpi-desync=multisplit` | `--lua-desync=multisplit:pos=…:seqovl=…` | | `zapret-antidpi.lua` `multisplit` |
| `--dpi-desync=multidisorder` | `--lua-desync=multidisorder:pos=…` | | `zapret-antidpi.lua` `multidisorder` |
| `--dpi-desync=fakedsplit` | `--lua-desync=fakedsplit:pos=…:pattern=…` | 51 `fakedsplit-pattern` | `zapret-antidpi.lua` `fakedsplit` |
| `--dpi-desync=hostfakesplit` | `--lua-desync=hostfakesplit:host=…:altorder=…` | 86 `hostfakesplit-mod` | `zapret-antidpi.lua` `hostfakesplit` |
| `--dpi-desync=syndata` | `--lua-desync=syndata:blob=…` | 22 `fake-syndata` | `zapret-antidpi.lua` `syndata` |
| `--dpi-desync-fake-tls=@f` | `--blob=name:@f` + `fake:blob=name` | 1124 | `manual.md:721` |
| `--dpi-desync-fake-tls=0x…` | `--blob=name:0x…`, or `fake:blob=0x…` directly | | `manual.md:721`; `zapret-lib.lua:530-543` |
| `--dpi-desync-fake-tls=!` | `fake:blob=fake_default_tls` | | `nfq2/nfqws.c:1971` registers it |
| `--dpi-desync-fake-http=!` | `fake:blob=fake_default_http` | | `nfq2/nfqws.c:1972` |
| `--dpi-desync-fake-quic` (default) | `fake:blob=fake_default_quic` | | `nfq2/nfqws.c:1977` |
| `--dpi-desync-repeats=N` | `repeats=N` on the step | 2175 | `manual.md` `fake` args |
| `--dpi-desync-split-pos=P` | `pos=P` | 954 | `manual.md` split family |
| `--dpi-desync-split-seqovl=N` | `seqovl=N` | 704 | |
| `--dpi-desync-split-seqovl-pattern=@f` | `seqovl_pattern=name` | 481 | |
| `--dpi-desync-fakedsplit-pattern=@f` | `pattern=name` | 51 | |
| `--dpi-desync-fake-tls-mod=m` | `tls_mod=m` | 451 | |
| `--dpi-desync-fooling=ts` | `tcp_ts=<increment>` | 1331 `fooling` | `darkmagic.c:176`; `zapret-lib.lua:920` |
| `--dpi-desync-fooling=badseq` | `tcp_seq=<badseq_increment>` | | `params.h:28` `-10000` |
| `--dpi-desync-fooling=badsum` | `badsum` | | |
| `--dpi-desync-fooling=md5sig` | `tcp_md5` | | `darkmagic.c:160-168` |
| `--dpi-desync-fooling=datanoack` | `tcp_flags_unset=ACK` | | `darkmagic.c` `FOOL_DATANOACK` |
| `--dpi-desync-ttl=N` | `tcp_ttl=N` | 220 | |
| `--dpi-desync-autottl=…` | `tcp_autottl=…` | 396 | |
| `--dpi-desync-udplen-increment=N` | `udplen_increment=N` | 34 | |
| `--dpi-desync-udplen-pattern=@f` | `udplen_pattern=name` | 25 | |
| `--ip-id=<mode>` | `ip_id=<mode>` | 63 | |
| `--dpi-desync-any-protocol=1` | **nothing** — it is the default | 373 | `manual.md:3952` |
| *no* `--dpi-desync-any-protocol` | `--payload=tls_client_hello,http_req` | | `manual.md:3952`, §4.3 |
| `--dpi-desync-cutoff=<tok>` | `--out-range=<tok>` | 415 | |
| `--hostlist`, `--ipset`, `--hostlist-domains`, … | unchanged | 2171, 693, 136 | same engine family |
| `--wf-tcp=…` (window) | **not an engine flag** — an nftables rule | 186 bundles | `packaging/zapret-ctr/entrypoint.sh` |

Three rows in that table are not translations but *decisions*, and each of them is where a naive port
silently changes behaviour. They are §4, which carries two further differences the measurements of
iteration 70 added: the real-payload rule (§4.5) and the fake's sequence shift, which is the same
section's second half.

## 4. The mechanism differences

### 4.1 TCP option order — `tcp_ts_up`

This is the difference the previous developer was pointing at with "ts must be set correctly", and it is
documented by the engine's own author rather than inferred:

> `tcp_ts_up` — a very strange phenomenon discovered while testing nfqws2. It turns out that if a TCP
> timestamp option is present, linux stably discards packets with a valid seq and an invalid ack **only
> if the option comes first**. *nfqws1* did not respect the order of TCP options, the timestamp was
> always first. So it turned out the old version works stably and the new one does not. `tcp_ts_up`
> duplicates the old behaviour — it moves the timestamp to the very top.
> — `zapret2/docs/manual.md:3629` (translated)

and in the Lua that implements it:

> `tcp_ts_up` — move the timestamp tcp option to the top if it's present. this allows linux not to accept
> badack segments without badseq. this is very strange discovery but it works.
> — `zapret2/lua/zapret-lib.lua:924`

**The rule.** Every zapret2 step that forges a **bad acknowledgement** — any `--lua-desync` step whose
arguments contain `tcp_ack=` — must also carry `tcp_ts_up` on that step. Without it the forged segment
is *accepted* by the peer's TCP stack instead of being discarded, which is the opposite of what the
forge is for: the split it is meant to protect is defeated, and the strategy reads as "worse than the
z1 original" or as a broken handshake.

Two details that make the rule wider than it looks:

* **It binds to split functions too.** `rawsend_dissect_segmented` applies the step's own arguments as
  fooling when no explicit set is passed (`lua/zapret-lib.lua:1235-1236`), so a `multidisorder` step
  carrying `tcp_ack=-66000` forges the ack on every segment it sends, and needs `tcp_ts_up` exactly as
  a `fake` step does.
* **It does not bind to `tcp_seq` or `tcp_ts`.** Those forge a *value*, not the ack; the mechanism above
  is about the ack being invalid while the seq is valid. The vendored corpus forges `tcp_seq=2`,
  `tcp_seq=1000` and `tcp_ts=-600000` on dozens of steps without `tcp_ts_up`, and that is correct.

The canonical fooling list the engine's own test harness uses shows the shape:

```
FOOLINGS46_TCP="tcp_md5 badsum tcp_seq=-3000 tcp_seq=1000000 tcp_ack=-66000:tcp_ts_up tcp_ts=-1000 tcp_flags_unset=ACK tcp_flags_set=SYN"
```

— `zapret2/blockcheck2.d/standard/def.inc:1`. Note that `tcp_ts_up` is attached to the **ack** option
(`tcp_ack=-66000:tcp_ts_up`) and that `tcp_ts` is a separate, optional forge of the timestamp value.

**What the value must be.** `--dpi-desync-fooling=ts` in `nfqws` adds `ts_increment` to TSval
(`nfq/darkmagic.c:176`), and `ts_increment` defaults to **`-600000`** (`nfq/params.h:32`). The corpus
never overrides it (0 of 186 exported bundles carry `--dpi-desync-ts-increment`). A faithful port
therefore writes `tcp_ts=-600000`, and **the Flowseal ports do**: all 80 `tcp_ts` occurrences in
`fixtures/zapret2/presets/flowseal/` are `-600000`. The `-1000` that §7.1 records belongs to the two
other suppliers (`bobr`, `zapretgui`), not to the corpus we ship.

**How the rule is enforced.** `scripts/zapret-z2-port-lint.py` rule P2. It found one violation in the
shipped corpus — see §9.

### 4.2 `--dpi-desync` is one assignment, not a list

`nfqws` assigns the three desync slots on every occurrence:

```c
dp->desync_mode0 = desync_mode_from_string(mode);
...
dp->desync_mode  = desync_mode_from_string(mode);
dp->desync_mode2 = desync_mode_from_string(mode2);
```

— `nfq/nfqws.c:2602-2615`. A second `--dpi-desync` in one profile therefore **replaces** the first; it
does not extend it. A fourth token is fatal (`invalid desync combo`).

`nfqws2` has no such slots: a profile is a sequence of `--lua-desync` steps, executed in order. This is
the one place where the zapret2 model is *more* expressive, and it is why a two-stage z1 strategy
(`--dpi-desync=fake,multisplit`) ports to **two** `--lua-desync` lines rather than one.

**The rule.** A z1 profile whose `--dpi-desync` appears more than once has exactly one effective value:
the last one. Port that value. (Our own importer had this wrong and produced `multidisorder,multisplit`,
which the engine refuses — iteration 70, ADR-0192.)

### 4.3 `--dpi-desync-any-protocol` became the default

> In nfqws2, by default, incoming transmission is forbidden (`--in-range=x`), outgoing is unlimited
> (`--out-range=a`) and **any payloads are passed** (`--payload=all`), which corresponds to nfqws1's
> behaviour with the `--dpi-desync-any-protocol` option.
> — `zapret2/docs/manual.md:3952` (translated)

So `--payload=all` is the default and needs no flag. The interesting half is the other one: a zapret1
profile **without** `--dpi-desync-any-protocol` desynchronises only the protocols it recognises, and the
faithful zapret2 port must say so explicitly, because the default would desynchronise everything:

| zapret1 profile | zapret2 |
|---|---|
| `--dpi-desync-any-protocol=1` | nothing (default) |
| no `--dpi-desync-any-protocol`, TLS ports | `--payload=tls_client_hello` |
| no `--dpi-desync-any-protocol`, 80+443 | `--payload=tls_client_hello,http_req` |
| no `--dpi-desync-any-protocol`, QUIC | `--payload=quic_initial` |

`--payload` is **sticky within a profile** — it is a profile-level filter, not a per-step argument — so
one line covers the steps after it, and a later `--payload=` narrows further.

A port that omits this makes the strategy desynchronise packets the source never touched. On a network
where the block is protocol-specific that usually *looks like* it works, which is why the defect
survives; on a network where it is not, it corrupts unrelated traffic.

### 4.4 The capture window left the engine

`nfqws` on Windows takes `--wf-tcp=`/`--wf-udp=`; on Linux those flags do not exist at all
(`#ifdef __CYGWIN__` in `nfq/nfqws.c`) and the window is an nftables rule the host installs. Our exit
container renders it as `rule.nft` and the entrypoint installs it before starting the engine
(`packaging/zapret-ctr/entrypoint.sh:86-94`).

**The rule.** A port has nothing to do with the window — it is the *same* window, expressed as a rule.
What a port must not do is change the ports: `rule.nft` queues `tcp dport { 443 }` because the source
said `--wf-tcp=443`, and a profile that filters `80,443` inside that window still only ever sees 443.

### 4.5 Fooling belongs to fakes — the real-payload rule

This is the difference that made six of the nineteen `nfqws2` rows measure `harmful` while every
`nfqws1` row measured something sane (`ADR-0199`). It is not a difference of *meaning* between the two
engines so much as a difference in what the step is allowed to touch, and `nfqws2` states it in code:

```lua
-- lua/zapret-lib.lua:1233, rawsend_dissect_segmented
options = options or desync_opts(desync)      -- a step that passes no options inherits ALL fooling
```

So the desync functions split into two kinds, and the corpus's own comments say which is which:

| Kind | Functions | Sends | Fooling |
|---|---|---|---|
| fake | `fake`, `fakedsplit`, `hostfakesplit` | a forged payload | belongs here — `tcp_ts`, `tcp_ack`, `tcp_seq`, `tcp_md5`, `repeats` |
| real | `multisplit`, `multidisorder`, `split`, `disorder` | `desync.dis.payload` | must be **empty** |

`fakedsplit` is the reference implementation: it builds `opts_orig` with only `tcp_ts_up` and passes it
for the real parts, and its comment is «do not apply fooling to original parts except tcp_ts_up»
(`lua/zapret-antidpi.lua:826`). `hostfakesplit` heads its body with «FOOLING AND REPEATS APPLIED ONLY
TO FAKES» (`:699`). `multisplit` (`:483`) passes nothing at all, so whatever the step's arguments say
reaches the real ClientHello.

**What that costs, measured.** `general ALT11` and `general FAKE TLS AUTO ALT3` carried
`repeats=8:tcp_ts=-600000` on six `multisplit` steps: the real ClientHello went out with a rewritten
timestamp. `general FAKE TLS AUTO v2` carried `tcp_ack=-66000:tcp_ts_up:repeats=11` on six
`multidisorder` steps: the real segment's acknowledgement was forged. All three measured `harmful 0/9`
and all three answered `google 200` once that one argument was removed.

**`repeats` is not part of the rule, and that is a measurement.** Duplicating a real segment at the
same sequence number is wasteful and the receiver de-duplicates it: `general FAKE TLS AUTO ALT2`
carries `repeats=8` on six `multisplit` steps and measures `reachable 9/9`, and `general ALT11` with
`repeats=8` kept and only `tcp_ts` removed answered `200` three times. A lint that refused `repeats`
would have failed a preset that works.

**The second half of the rule is about `tcp_seq` on a fake.** A TCP receiver keeps whichever segment
arrives first, so a fake shifted by `N` bytes overlaps the real payload for all but `N` bytes and *is*
the payload — the peer reads a TLS record whose length field is off by `N` and resets the connection.
The corpus uses exactly two values, and they split perfectly: `tcp_seq=2` in `general ALT8`,
`general FAKE TLS AUTO ALT` and `general SIMPLE FAKE ALT` (all three `harmful`), `tcp_seq=1000` in
`general ALT4` and `general FAKE TLS AUTO ALT2` (both `reachable 9/9`). The rule is therefore "not a
small shift", enforced as `>= 1000` by lint rule **P6**; `tcp_ts` is the other way to make the peer
drop a fake (`general SIMPLE FAKE ALT2`) and passes by not using `tcp_seq`.

**The rule for a port.** Fooling and `repeats` go on the step that sends the fake; a step that sends
the real payload carries none of `tcp_ts`/`tcp_ack`/`tcp_seq`/`tcp_md5`. Lint rules **P5** and **P6**
refuse both violations, and `scripts/zapret-z2-port-lint.py` documents the measurement behind each.

## 5. How parity is measured

The tester's nine endpoints (`MVP_TARGETS`) answer "is this name reachable through the exit". They do
not answer "does video play", because YouTube's *metadata* hosts and its *video-serving* hosts are
blocked independently — the finding `docs/youtube-zapret-investigation-2026-11-10.md` §1 was written
about. So parity is measured on a real download.

Two properties of this network force the design:

1. **The block moves in waves.** Minutes to hours. Two arms measured twenty minutes apart are two
   different networks, so a sequential sweep compares the wave with itself.
2. **A closed wave makes every arm look broken.** Measured, iteration 70: 34 consecutive media fetches
   through five arms returned zero bytes while `yt-dlp -g` succeeded through all of them in ~4 s.

So `lab/z2/arm_compare.py` is a **block design with a window gate**:

* One block = one video × all arms, in randomised order, inside a couple of minutes. Every conclusion
  is drawn *within* a block (paired), never between blocks.
* **The media URL is resolved once per block and handed to every arm.** `yt-dlp -g` is answered by a
  load balancer that picks an `rrN---sn-…` node per request, and the wave blocks *nodes*; resolving per
  arm compares nodes rather than strategies. This was a measured defect of the first version of the
  harness — run 2, block 2: the reference and two arms timed out on `rr3---sn-4g5lznsl` while two arms
  delivered from `rr4---sn-1giz7n7l` in the same minute. All arms egress from one host, so they share a
  public address and a URL minted through one of them is valid for all.
* Before spending a block, the script probes one **reference** arm. A failed probe means the media path
  is shut: the block is logged as `"window": "closed"`, nothing else is run, and the script waits.
* A block counts as open when **any** arm delivered inside it, not when the reference did. The probe is
  a cheap gate, not a verdict: run 2, block 2 is exactly the case where the reference failed and two
  arms succeeded, and counting that block as closed would have thrown away the only discriminating
  observation of the run.
* Per arm, per block: `curl -r 0-N` of that one URL through the arm. The per-arm `yt-dlp -g` was dropped
  from the timed path for the reason above; the metadata path is still exercised by the probe.

The arms used for the z1↔z2 question:

| arm | port | what it is |
|---|---|---|
| `alt13z1` | 2082 | `general ALT13 [flowseal]` — zapret1, the reference |
| `bobr` | 2084 | `general ALT13 mod+TIMER [bobr]` — the vendored zapret2 port of the same strategy |
| `sfz1` | 3010 | `general SIMPLE FAKE [flowseal]`, zapret1 |
| `sfz2` | 3020 | the same strategy hand-ported to zapret2, with `tcp_ts_up` |
| `sfz2nots` | 3021 | the same port with `tcp_ts_up` stripped |

`sfz2` vs `sfz2nots` is the only pair that differs in exactly one token. It was designed as the §4.1
experiment and it is **not one** — see §5.2, which is the correction this run produced about the
experiment rather than about the ports.

### 5.1 The result

Run 3, 2026-11-11 19:2x–19:5x MSK: 16 blocks, **10 open** and 6 refused by the window gate, one video
per block, one shared URL per block, randomised arm order inside each block.

| block | `alt13z1` | `bobr` | `sfz1` | `sfz2` | `sfz2nots` |
|---|---|---|---|---|---|
| b1, b2, b7, b8, b11, b13, b14 (7 blocks) | Y | Y | Y | Y | Y |
| b3 | n | n | n | **Y** | **Y** |
| b9 | **Y** | n | n | n | n |
| b15 | Y | Y | Y | **n** | **n** |
| **delivered, of 10** | **9** | **8** | **8** | **8** | **8** |

What it establishes:

* **The z2 port of ALT13 behaves like the z1 original.** They agree in 9 of 10 open blocks; the single
  disagreement (b9) is one block, and the direction is the reference winning. A port that lost
  desynchronisation would lose *systematically*, not once in ten.
* **The two hand-ports of SIMPLE FAKE behave like their z1 source.** Equal counts, and the two
  disagreements point in opposite directions (b3: the ports win; b15: the ports lose). That is the
  signature of a wave moving inside a block, not of a property of the port: a failed arm costs a 12 s
  timeout, so a block with three failures spans about a minute — long enough for the window to move.
  It is the known limit of the design and the reason every conclusion is drawn per block, never from a
  total.
* **`tcp_ts_up` changed nothing here — and it should not have.** `general SIMPLE FAKE` forges
  `tcp_ts=-600000` and no `tcp_ack` at all, and §4.1 binds to the ack. The two arms are therefore
  identical *by construction*, and their agreement in all 10 blocks is a **negative control that
  behaved as predicted**, not evidence for or against the rule. A test of §4.1 needs a strategy that
  actually forges an ack; the one that does is `general FAKE TLS AUTO v2`, and it is the strategy
  iteration 70 corrected (§9.1). Measuring it with and without the token is the experiment §5 still
  owes.

### 5.2 What this run corrected about the experiment

Two defects in the design, both found by running it, both now stated so the next run does not repeat
them.

1. **The control tested a token the strategy never uses.** `sfz2`/`sfz2nots` differ only in `tcp_ts_up`,
   and `general SIMPLE FAKE` forges no ack, so §4.1 has nothing to bind to. An arm pair has to be
   chosen from the rule it is meant to test, not from the convenience of a one-token diff.
2. **A block with failures is a block that spans longer than a wave step.** The 12 s per-arm timeout
   means a block with three failures runs for about a minute. Blocks b3 and b15 are the two
   disagreements and both are consistent with the window moving inside the block. A tighter design
   would shorten the per-arm timeout to ~5 s and repeat each video across two rounds, so that an arm
   that fails in one position and succeeds in the other is visible as such.

### 5.3 Discord, as far as it can be measured without an account

The nine-endpoint tester answers "is this name reachable", which is not "does media play". A media
*download* needs a signed URL, and a signed URL needs an account, so what follows is the reachability
half — measured through the same five arms, with a direct connection as the control.

| endpoint | direct | `alt13z1` | `bobr` | `sfz1` | `sfz2` | `sfz2nots` |
|---|---|---|---|---|---|---|
| `discord.com/api/v9/gateway` | **000** | 200 | 200 | 200 | 200 | 200 |
| `cdn.discordapp.com/` | **000** | 403 | 403 | 403 | 403 | 403 |
| `media.discordapp.net/` | **000** | 401 | 401 | 401 | 401 | 401 |

Read it carefully: `000` is a blocked connection, and **403/401 are Discord's own answers** to a request
that carries no signature — the TLS handshake and the HTTP round trip completed, and the origin replied.
So every arm unblocks the Discord API, the attachment CDN and the media host on a network where all
three are blocked without zapret, and the z1 and z2 arms are indistinguishable.

What this still does not establish: that a **media stream** flows. A 401 from `media.discordapp.net`
proves the path, not the payload. The three auxiliary strategy families in §8 are in the same position —
carried into the argv, not shown to engage.

## 6. Checklist for porting one strategy

Derived from the above; each line names the failure it prevents.

1. **One `--dpi-desync` per profile.** If the source has several, keep the last (§4.2).
2. **Every mode becomes one `--lua-desync` line**, in the source's order. `fake,multisplit` is two
   lines.
3. **`tcp_ts_up` on every step that forges a bad ack** (§4.1). Without it the peer accepts the forged
   segment.
4. **`tcp_ts` only where the source forged the timestamp**, with the source's increment — `-600000`
   unless `--dpi-desync-ts-increment` says otherwise (§4.1).
5. **`--payload=` whenever the source did not say `--dpi-desync-any-protocol`** (§4.3).
6. **Blobs: declare once, reference by name.** `--blob=name:@file` / `--blob=name:0x…`, then
   `blob=name`. The engine's own `fake_default_tls|http|quic` need no declaration
   (`nfq2/nfqws.c:1971-1977`).
7. **`--lua-init` order is lib → antidpi → anything of your own.** The pinned six are hashed in
   `upstream/zapret2.toml`; a bundle-local module goes after them.
8. **Do not re-derive the window.** The rule is the window (§4.4).
9. **Verify it loads**: `lab/z2/z2_bundle_audit.py <bundles> packaging/zapret-pack/lua-index.txt`.
   It checks that every blob/hostlist/lua reference resolves, that every `--lua-desync` names a function
   the pinned lua or the bundle defines, and that `--qnum` agrees with the nftables rule — a rule
   queueing to 201 while the engine listens on 200 is a container that is up, reachable, and
   desynchronising nothing.
10. **Measure it against the source in one block**, not one after the other (§5).

## 7. Deviations the vendored zapret2 corpus already carries

Recorded so that a future reader does not "fix" them by accident, and so that a strategy that
underperforms can be checked against this list before it is blamed on the engine.

The counts below are per supplier, because the three suppliers disagree and an earlier revision of this
document said "the corpus" when it meant one of them. They are occurrences **across the presets we
ship** for that supplier — 19 for Flowseal, 1 for `bobr`, 2 for `zapretgui` — re-counted after
`ADR-0199` corrected six Flowseal presets, which is why three of the Flowseal cells are smaller than an
earlier revision recorded.

| | Flowseal (`curated.toml`, the 19 we ship) | `bobr` (1) | `zapretgui` (2) |
|---|---|---|---|
| `tcp_ts` | 68 × `-600000` | 3 × `-1000` | 32 × `-1000` |
| `tcp_ts_up` | 30 | 3 | 0 |
| `tcp_ack` | 24 (all with `tcp_ts_up`) | 0 | 0 |
| `tcp_seq` | 37 × `1000` | 0 | 0 |
| `repeats` | 196 | 2 | 36 |

`tcp_ack` is 24 and not 12: twelve are `general FAKE TLS AUTO`'s, six are `general FAKE TLS AUTO v2`'s
`fake` steps and six are `general ALT2 + syndata`'s `syndata` steps. An earlier revision counted one
file. `tcp_ts` is 68 and not 80 because the twelve on the real-payload steps of `general ALT11` and
`general FAKE TLS AUTO ALT3` were the defect (§4.5), and `tcp_ack` lost the six on
`general FAKE TLS AUTO v2`'s `multidisorder` steps for the same reason.

### 7.1 `tcp_ts=-1000` in two suppliers, `-600000` in the one we ship

The zapret1 default the forge stands in for is `-600000` (`nfq/params.h:32`), and the Flowseal presets
— the 19 the pack carries — write exactly that, on all 80 occurrences. The `-1000` belongs to `bobr`
(3) and `zapretgui` (16). Benign in both cases: the point of the forge is that TSval goes *backwards*,
and both values do. Recorded because it is a deviation for those two suppliers, and because "the ports
are token-for-token translations" is a claim this document does not make.

### 7.2 Steps with no `--payload` in a profile that is not `all`

`general ALT2 [flowseal·z2]`'s profiles p3–p9 carry `--lua-desync=multisplit:…` with no `--payload`.
That is correct *for those profiles* — none of them sets `--payload` anywhere, so they inherit the
profile default `all`, which is what `--dpi-desync-any-protocol=1` meant. It becomes a defect the moment
a profile sets `--payload` on one step and expects a later step to be unaffected.

### 7.3 The corpus is a rewrite, not a translation

`general ALT13 [flowseal·z2]` does not exist; only `general ALT13 mod+TIMER [bobr]` does. The
`zapret2-youtube-discord` corpus at `7d5aec1` has no `ALT13`, so the pair the maintainer compares
(port 2082 vs port 2084) spans **two suppliers** as well as two engines. That the two behave alike on
YouTube is therefore evidence about the *bobr* port, not about Flowseal's.

## 8. What this document does not establish

* **Discord media.** §5.3 shows every arm unblocks the Discord API, the attachment CDN and the media
  host on a network where all three are blocked without zapret, and that the z1 and z2 arms are
  indistinguishable there. It does **not** show a media stream flowing: that needs a signed URL, and a
  signed URL needs an account.
* **The auxiliary strategies.** `fake quic ×11`, `fake + hostfakesplit mail.ru`, `fake unknown-udp ×10`
  appear in the presets and are carried into the argv, but no measurement here shows they engage at all
  on this network.
* **Which z2 rows are "blue" because of the port and which because of the wave.** The catalog's
  `YouTube` partial group is exactly the group the wave closes, so a `partial` verdict recorded during a
  closed window says nothing about the strategy. §5's gate is what separates the two, and it has to be
  run *while* the window is open.
* **`tcp_ts_up` as the sole cause of a difference.** The pair designed to isolate it (`sfz2` /
  `sfz2nots`) turned out not to exercise it at all (§5.2), and the strategy that does exercise it has
  not been measured in that pairing yet.
* **The corpus authors.** Nothing here claims bol-van wrote the `general ALT*` zapret2 presets; his tree
  contains no such preset (`zapret2/config.default` is the only strategy file upstream ships), and the
  presets come from `zapret2-youtube-discord`. What bol-van did write is the *explanation* of the
  mechanism they depend on — §4.1 quotes it.

## 9. What we changed, and why the ports stay in the community's dialect

### 9.1 The one defect the contract found in the corpus we ship

`general FAKE TLS AUTO v2` forged `tcp_ack=-66000` on twelve steps and carried no `tcp_ts_up`, while its
sibling `general FAKE TLS AUTO` carries it on all twelve. The golden IR said the same thing in one line:
the sibling has `tcp_ack: 12, tcp_ts_up: 12`, `v2` has `tcp_ack: 12`.

That is the §4.1 rule broken, in a strategy the pack ships, on the one fooling that needs it. The
correction is twelve `:tcp_ts_up` tokens in the preset — no other flag touched — and it is recorded in
`fixtures/zapret2/README.md` with the new digest, because that file's "verbatim" claim has to stay true.
The pack revision moved `2026.10.6` → `2026.11.2` for the same reason: `pack_install` reconciles by
slug, and with an unchanged id a catalog holding the old bytes would be told "19 unchanged".

Verified end-to-end, not by reading: `nekotui zapret export` of the corrected strategy writes
`tcp_ack=-66000:tcp_ts_up` on all twelve steps of the `argv.txt` a container is started from.

**What this does not establish.** That the corrected strategy now works better on this network. The
correction follows from the engine's own source; whether the difference is observable in a download is
the measurement §5.2 says is still owed. It is stated as a correction of a *rule violation*, not as a
performance fix, because a rule violation is a thing we can know without a wave.

**The five that came after it.** This section originally said «one defect». Iteration 70's measurement
wave found five more, in two classes that §4.5 now states, and they were corrected the same way: the
smallest edit the measurement names, a new digest, a new `pack_id` (`2026.11.3`), and a lint rule that
refuses the shape. The endpoint half of "does it work now" is measured and in the report —
`general FAKE TLS AUTO v2`, `general FAKE TLS AUTO ALT` and `general FAKE TLS AUTO ALT3` moved from
`harmful 0/9` to `reachable 9/9`, and `general ALT11`, `general ALT8`, `general SIMPLE FAKE ALT` to
`unreachable 7–8/9`; the download half is still owed, and it is still §5.2's job.

### 9.2 Why the presets stay text, and what replaces a rewrite

The option considered was to rewrite the 19 ports from scratch — either detaching the pack from
`zapret2-youtube-discord` or generating the zapret2 presets from the Flowseal `.bat` corpus on the fly.
Both were rejected, and the reason is maintainability rather than effort:

* **The presets are written in the dialect their authors edit.** `--lua-desync=<function>:<args>` with
  `--blob=`, `--lua-init=` and `--filter-tcp=` is what the people who write these strategies read and
  change. A generated form — our IR, or a Rust renderer — would be a corpus only this project can
  regenerate, so the next Flowseal release could not be ported by anyone but us. The community is the
  upstream here; a translation layer we own makes it a fork.
* **A generator would have to re-derive the whole strategy language**, and the failure mode of getting
  it subtly wrong is exactly the class of defect §9.1 found — silently, in one of nineteen.
* **The evidence does not support a rewrite.** After the three compiler defects were fixed
  (ADR-0191…0193), the zapret2 load path resolves every reference in 21 of 21 bundles, and the measured
  z1↔z2 parity is 9 of 10 blocks with no systematic loser (§5.1). One preset had one rule violation.
  Rewriting nineteen to correct one token is not a proportionate response, and it would discard the
  provenance that makes the corpus reproducible.

What replaces it is a check: `scripts/zapret-z2-port-lint.py`, which enforces the four *structural*
rules of §6 — no zapret1 flag in a zapret2 preset, `tcp_ts_up` on every forged ack, every `blob=`
resolves, `zapret-lib` loads first. It runs over the committed corpus in CI terms and over a fresh
checkout **before** a re-vendor, so a defect of the §9.1 class fails a command instead of shipping.
The remaining six lines of §6 are about meaning and stay measured, not linted.

That split is the answer to "how should adaptation be done": the **format** stays the community's, the
**structure** is machine-checked, and the **meaning** is measured against the z1 original in a block
design. ADR-0194 records the decision.

### 9.3 On writing a zapret1 equivalent for a zapret2 Lua module

The question was whether a strategy that needs a Lua module should also get a zapret1 equivalent. The
mapping is one-way, and the direction matters:

* **zapret1 has no Lua.** `nfqws` is a fixed C implementation; there is no `--lua-desync`, so a module
  has no z1 counterpart to be written. The z1 equivalent of a technique is the C mode the community
  already uses, and if none exists the technique simply has no zapret1 form.
* **What does exist is the other direction**, and it is the one that matters for porting: a zapret1
  technique with no zapret2 builtin becomes a Lua module. `bobr`'s `stallaware.lua` is that case — a
  silence detector the C engine never had — and it is already handled as strategy-owned IR data
  (ADR-0186), with the module carried in the bundle and hashed.

So: no z1 equivalents were written, and none should be invented. Writing one would produce a zapret1
strategy that is not the community's, in a language zapret1 cannot execute. What the port owes instead
is that a module is **declared, carried and hashed** rather than assumed to exist — which is the
existing mechanism, and the reason `z2_bundle_audit.py` checks every `--lua-init` and every
`--lua-desync` function name against the pinned index.

