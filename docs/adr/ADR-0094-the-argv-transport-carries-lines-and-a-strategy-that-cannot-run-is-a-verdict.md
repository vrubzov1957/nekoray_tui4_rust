# ADR-0094 — The argv transport carries lines; a strategy that cannot run is a verdict, not the end of a sweep

**Status:** Accepted
**Date:** 2026-10-07
**Introduced by:** iteration 34. The user reported two shapes of the same failure: some strategies "совсем
не верно работает — останавливая тестер не позволяя перейти к иным, и даже не написано error в
результатах теста" (`2:general ALT9 1.9.4`, `2:general ALT9 1.9.5`), and some "пишет error но
восстанавливается" (`1:general FAKE TLS AUTO 1.9.9a game filter`, `1:original_bolvan_v2_badsum_3`). The
first message the user saw was `a token in the compiled command line cannot be handed to a container`.
**Rules invoked:** §22 п.26 (an unconfirmed thing is marked explicitly), §6.1 (the verdict vocabulary is
a contract), §25 (no optimistic reporting), ADR-0076 (which engine runs is stated by the bundle), ADR-0092
(a run that reached no endpoint is not a verdict).

---

## Context

Two facts about the container exit, both of them written down in the code before this iteration and both
of them wrong in the same direction.

**1. `argv.txt` is documented as one token per line, and was read by word-splitting.** `exit.rs` said so
in its module docs; `packaging/zapret-ctr/entrypoint.sh` read the file with `$(cat …)`. That is not a
stylistic difference. `$(cat …)` unquoted performs **word splitting** and then **pathname expansion**, so:

* a token containing whitespace arrived as several arguments;
* a token containing `*`, `?` or `[` was expanded against the engine's **working directory**, which is
  the directory holding the strategy's own assets.

`exit::write` compensated with `check_tokens`, which refused any token containing whitespace. That
refusal was correct about the reader and wrong about the world: it made a strategy unrunnable rather than
making the reader match its own documentation.

**2. The refusal travelled back as a failure, and a sweep ends on a failure.** `ZapretService::test`
returned the error, `run_zapret_sweep` broke out of its loop on it, and the strategy's row was left
`unknown` with `0/0` — the one state a reader cannot tell apart from "nobody has tried this yet".

**What made it fire.** ZapretGUI's own zapret2 presets name their profiles in prose. From
`fixtures/zapret2/presets/zapretgui/general ALT9 1.9.4.txt`:

```
--name=Исключения (RU сайты)
--name=Все сайты (айпи)
--name=Голосовые звонки/чаты
--name=googlevideo.com (CDN сервера)
```

Every one of those is a token containing whitespace, and the compiler emits `--name=<profile.name>`
verbatim. So `2:general ALT9 1.9.4 [zapretgui]` and `2:general ALT9 1.9.5 [zapretgui]` — two of the
shipped zapret2 presets — could not be exported at all, and a sweep that reached one of them stopped
there. In the production catalogue they were the only two rows of 192 reading `unknown`, and every
strategy sorted after them was unmeasured.

## Decision

**1. `--name` is canonicalised at the compile boundary, and it is the only token that is.**

`compile_nfqws2` emits `--name=<canonical_label(profile.name)>`. The rules are a canonical slug's:
transliterate to ASCII, fold to lower case, keep `[a-z0-9]`, map every other run to a single `-`, trim,
and fall back to `profile` when nothing survives. `Все сайты (айпи)` becomes `vse-sayty-aypi`.

The canonicalisation is applied to the label **and to nothing else**, because `--name` is the only token
in an nfqws2 program that is prose rather than a network fact. Every other token is something the engine
acts on, and rewriting one would change what the strategy does rather than what it is called. The engine
uses the label for exactly two things — `dp->name` in its own log lines, and the `profile_name` field of
the table it hands a Lua function — and `grep -r profile_name lua/` over the pinned corpus returns
nothing, so no desynchronisation decision can depend on the spelling.

**2. Totality is a rule, not a table.** `transliterate` has three layers, in this order:

1. ASCII letters and digits pass through.
2. A **table** for Cyrillic and accented Latin. It exists for readability: a preset written in Russian
   should read as `vse-sayty-aypi` in an engine log, not as six escape sequences. A transliteration table
   cannot be derived from Unicode data, so every transliterator has one.
3. Any **other** character Unicode calls alphabetic or numeric becomes `u` plus its code point in
   lowercase hex; everything else (punctuation, whitespace, symbols, emoji, control characters) becomes
   the separator the slug collapses.

Layer 3 is what makes the function total, and it is the answer to "the table is hardcoded, what about
Arabic, CJK, emoji". The table may be as incomplete as it likes: `اسم` becomes `u627u633u645`, `中文`
becomes `u4e2du6587`, `😀🎉` becomes `profile`, and nothing reaches the transport unmangled. No new
upstream alphabet can break the product the way an unknown Cyrillic name did. A `unicode-normalization`
dependency was considered and rejected: `NFKD` would fold accented Latin without a table but would not
touch Cyrillic — the script that actually needs folding here — so the table stays either way.

**3. The entrypoint reads the file as the format says it is written.** One `IFS= read -r` per token, each
handed on with `"$@"`. No word splitting, no pathname expansion, no quote removal.

**4. `check_tokens` refuses what a line cannot carry, and only that.** A token holding `\n` or `\r`, and
an empty token. Whitespace is no longer on the list, because the reader no longer mangles it.

**5. A strategy that cannot be put in the path is recorded as `TestOutcome::Unusable` and the sweep
walks past it.** `ZapretService::test` classifies the route-planning failure: if it is a property of the
strategy — `ZapretIncompatibleField`, `ZapretLuaUnknownFunction`, `ZapretAssetMissing` — it records the
observation and returns a report whose verdict is `unusable`; if it is a property of the machine, it is
still returned as a failure and still ends the sweep. `check_tokens`' refusal was moved from
`InvalidArgument` to `ZapretIncompatibleField` so that this classification is about the strategy rather
than about which function happened to notice.

`Unusable` carries an **empty degree** for the same reason `Error` does (ADR-0092): `0/9` would claim
nine endpoints were exercised against a strategy that was never started.

## Rejected alternatives

* **Refuse the strategy and keep the sweep stopping.** This is what the code did. It costs a whole
  catalogue run for two upstream presets, and it hides the reason behind a row that reads `unknown`.
* **Drop `--name` from the compiled argv.** It would have worked on every image with no rebuild, and it
  is a lie: `verify-z2-apply.py` exists to prove the argv is upstream's, and deleting a token to make the
  transport happy is the class of silent divergence ADR-0089 was written against.
* **Keep `$(cat …)` and encode the token.** Any encoding the *engine* would have to decode is a change
  to the engine's command line; any encoding the *entrypoint* decodes is a reader fix with extra steps,
  and it leaves the pathname-expansion hole open.
* **Add a `unicode-normalization` dependency.** See decision 2.
* **Probe the image for the new reader and keep the strict refusal when it is absent.** Considered and
  dropped: after decision 1 the product emits no whitespace token, so the strict refusal would have no
  shipped case to protect, while the capability probe would add a `docker image inspect` to the hot path
  and a version handshake to maintain. The residual risk is bounded and is recorded under Consequences.
* **Deduplicate colliding slugs with a numeric suffix.** `Roblox TCP` and `Roblox-TCP` both become
  `roblox-tcp`. A suffix that depends on the preset's profile order would change the label of an
  unrelated profile every time upstream adds one, which is worse than two log lines that read alike.

## Consequences

* `2:general ALT9 1.9.4 [zapretgui]` and `2:general ALT9 1.9.5 [zapretgui]` export and run. The profile
  names in the engine's log are ASCII slugs rather than the Russian prose upstream wrote; the catalogue,
  the IR and the UI keep upstream's spelling, and only the token on the command line is canonicalised.
* A sweep no longer stops on a strategy it cannot run, and no strategy is left reading `unknown` because
  of one.
* The `test` cell can now read `unusable`, and the sweep's progress line counts it separately from
  `error`: `9 ok · 4 partial · 2 unusable · 0 error`.
* **The image must be rebuilt** (`just zapret-ctr-build`) for decision 3 to take effect. An image built
  before this iteration still word-splits and still expands globs; what changes is that the product no
  longer emits a token that either would mangle, and that a refusal no longer ends a sweep. This is the
  one consequence a user has to act on, and it is why `zapret-ctr status` reports an image that carries
  no stamp from this repository.
* `TestOutcome` gained a variant, so `test_outcome` gained a value: `unusable`. **The `CHECK` constraint
  did not admit it** — `0004` wrote `IN ('unknown','testing','reachable','unreachable','error')` and
  nothing widened it, so the write would have failed with `CHECK constraint failed` the first time a
  strategy was actually unusable. It did not, because the sweep stopped on the very bug `Unusable` exists
  to report, which left the arm unexercised. Fixed by migration `0014`, together with `harmful`; see
  ADR-0095. A reader of the database that predates that migration sees an unknown string;
  `test_outcome_from_db` maps it to `None` and the row reads `untested`, which is the pre-existing
  behaviour for any unrecognised value.
* The entrypoint now resolves **which engine runs** before it starts anything. A bundle naming an engine
  the image does not have used to leave a `sing-box` running behind the refusal — a SOCKS listener on a
  netns nothing steers. That was invisible inside a container, where the entrypoint's exit takes the child
  with it, and the contract test found it.
