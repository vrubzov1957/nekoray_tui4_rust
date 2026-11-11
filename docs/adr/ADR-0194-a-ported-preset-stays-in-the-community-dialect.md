# ADR-0194 — a ported preset stays in the community's dialect, and its structure is checked

**Status:** Accepted (iteration 70).
**Date:** 2026-11-11
**Related:** `ADR-0081` (the vendored pack's source), `ADR-0186` (a strategy-owned Lua module is IR
data), `ADR-0191`…`ADR-0193` (the three compiler defects), `docs/zapret-z1-to-z2-adaptation.md` §6/§9,
`scripts/zapret-z2-port-lint.py`, `fixtures/zapret2/README.md`.

---

## Context

The zapret2 strategies this project ships are **not** translations it made. They are 19 `general*`
presets copied verbatim from `zapret2-youtube-discord@7d5aec1`, a third-party corpus that ports
Flowseal's zapret1 strategies to `nfqws2`. The maintainer's question was whether those ports are
faithful — some strategies work on zapret1 and not on zapret2, and "the vendor translated it wrong" is
one of the two possible answers.

The evidence gathered in iteration 70:

* Three defects that made strategies **unable to launch** were ours, in the zapret1 argv compiler, and
  are fixed (`ADR-0191`…`ADR-0193`). They explain the `unusable` rows and none of the `harmful` ones.
* The zapret2 **load** path is clean: 21 of 21 exported bundles resolve every `--blob`, hostlist,
  `--lua-init`, `--lua-desync` function name and queue number. A "blue" row is not a loading defect.
* Measured z1↔z2 parity on real video, in a wave-aware block design: the z2 port of `ALT13` and the two
  hand-ports of `SIMPLE FAKE` behave like their zapret1 sources, with no systematic loser
  (`docs/zapret-z1-to-z2-adaptation.md` §5.1).
* **One** real port defect exists in the corpus we ship: `general FAKE TLS AUTO v2` forged `tcp_ack` on
  twelve steps without `tcp_ts_up`, which `nfqws2` requires and `nfqws1` did not (§9.1).

So the corpus is largely faithful, with one rule violation. The question was what to do about that:
rewrite the nineteen ourselves, generate them from the zapret1 corpus on the fly, or keep them and
check them.

## Decision

**1. The presets stay text, in the upstream `--lua-desync` dialect.**

No IR, no renderer, no generator. A zapret2 preset is stored and shipped as the text its authors write,
and a correction is an edit to that text.

The reason is maintainability, not effort. The people who develop these strategies read and edit
`--lua-desync=<function>:<args>` with `--blob=`, `--lua-init=` and `--filter-tcp=`. A generated form
would be a corpus only this project can regenerate: the next Flowseal release could not be ported by
anyone else, and the community's work would become our fork. A generator would also have to re-derive
the whole strategy language, and the failure mode of getting it subtly wrong is precisely the defect
found in §9.1 — silently, in one of nineteen.

**2. A port's *structure* is machine-checked; its *meaning* is measured.**

`scripts/zapret-z2-port-lint.py` enforces the four rules of the porting contract that are decidable
from the text: no zapret1 flag in a zapret2 preset, `tcp_ts_up` on every step that forges `tcp_ack`,
every `blob=` reference resolves, `zapret-lib` loads before the modules that call it. It runs over the
committed corpus, and over a fresh checkout **before** a re-vendor, so a defect of the §9.1 class fails
a command rather than shipping.

The remaining rules of the contract are about meaning — whether the port desynchronises what the
original did — and cannot be decided from text. They stay measured against the zapret1 source in a
paired block design (§5), because this network's block moves in waves and a sequential sweep compares
the wave with itself.

**3. A local correction is a documented deviation, not a silent edit.**

When a preset is corrected, three things move together: the preset, a row in
`fixtures/zapret2/README.md`'s correction table with the new digest (so the corpus README's "verbatim"
claim stays true), and the pack's `pack_id`. The id moves because `pack_install` reconciles by slug —
with an unchanged id, a catalog holding the previous bytes is told "19 unchanged" while the artifact in
hand says something else.

**4. No zapret1 equivalent is written for a zapret2 Lua module.**

`nfqws` has no Lua, so a module has no zapret1 form to write; inventing one would produce a strategy
that is not the community's, in a language zapret1 cannot execute. What a port owes is the opposite
guarantee: a strategy-owned module is declared, carried in the bundle and hashed (`ADR-0186`), and every
module name a preset calls is checked against the pinned Lua index.

## Consequences

* The vendored corpus remains reproducible from a pinned revision plus a short, enumerated list of local
  corrections — a `git diff` against a fresh checkout shows exactly those and nothing else.
* A re-vendor is one command plus one check, and the check names the rule that fired and the profile it
  fired in.
* The corpus stays editable by the people who write it. A community contributor can fix a strategy
  without this project's toolchain.
* A port can still be *semantically* wrong while satisfying every structural rule. That gap is
  acknowledged and covered by measurement, not by the lint — the lint says "this cannot work", never
  "this works".
* `tcp_ts_up` as the sole cause of a measurable difference is still unmeasured: the pair designed to
  isolate it did not exercise it (§5.2). The strategy that does is the one corrected here, and pairing
  it against its uncorrected form is the next run's job.
