# neko-zapret — Bootstrap Z2 record (`IR → TOML` compiler for `zapretd`)

**Status:** implemented, verified.
**Date:** 2026-09-26.
**Scope:** `docs/architecture/zaprs-implementation-foundation-handbook-v1.md` §4 «Bootstrap Z2 — компилятор
`IR → TOML` (macOS target, без живого macOS-хоста)». Nothing from Z3–Z6 is included; `neko-platform`,
`neko-control`, `neko-api` and `neko-tui` are untouched, and `neko-runtime` gained one module tree.

This document is the audit trail for Z2. It records the consumer contract that made the compiler a
*transcription* rather than a design, the corpus mismatch that turned one golden test into three, the two
places where the TOML schema is genuinely narrower than the IR and what the compiler does about each, and
the one point of the §4 list that Z2 deliberately did **not** fill. The code is the source of truth; this
file records *why* it is shaped the way it is.

---

## 1. Exit criterion

> **Выходной критерий Z2:** для каждой сконвертированной в Z1 стратегии (ALT2..ALT12, SIMPLE FAKE, FAKE TLS AUTO,
> EXP — все 15+ вариантов из архива заказчика) компилятор выдаёт TOML, побайтово (после нормализации
> форматирования TOML, не строкового сравнения) эквивалентный опубликованному `zapret-for-mac`-файлу для тех
> же стратегий, где такой файл существует, и разумный TOML для тех, где не существует.

Satisfied, with the measurement in §4. Note that the test is **stronger** than the criterion asks: it parses
both documents into a `toml::Value` tree and compares them structurally, which is exactly "byte-equivalent
after formatting normalisation" and also catches a key that moved between tables.

The criterion's "where such a file exists" clause is not a small print here — §4 shows that the published
corpus and the corpus Z1 converts are **not** the same revision of Flowseal, so this clause had to be
resolved by measurement rather than by assumption.

---

## 2. What Z2 added

| File | Lines | Responsibility |
|---|---|---|
| `crates/neko-runtime/src/zapret/mod.rs` | 22 | the backend module tree; declares the output half of the zapret track |
| `crates/neko-runtime/src/zapret/compiler.rs` | 1365 (787 production, 578 tests) | `to_toml`: IR → `zapretd` strategy file, plus the serde mirrors of the consumer's schema |
| `crates/neko-runtime/tests/zapret_toml_golden.rs` | 449 | the golden parity test and the corpus guards |
| `fixtures/zapret/toml/*.toml` | 22 files | the published `zapret-for-mac` `v0.2.0` corpus, verbatim, with a provenance header |
| `fixtures/zapret/bat-parity/*.bat` | 21 files | the Flowseal revision those 22 documents were generated from |
| `fixtures/zapret/assets/quic_initial_4pda.to.bin` | 1 file | the one blob the parity revision needs and `1.10.3` had renamed |

`neko-runtime` also gained `toml.workspace = true` and one dev-dependency on `neko-import`, which is what
lets the golden test drive the *whole* pipeline (`.bat` → IR → TOML) instead of hand-building IR. `neko-import`
depends on `neko-domain` alone, so that edge adds no cycle and nothing to the production graph.

`neko-domain` gained one item: `Fooling::as_str`, the wire spelling table, with a test that keeps it equal to
the serde spelling (`fooling_as_str_matches_the_serde_spelling`). The compiler needs the token as a `&str`,
and routing that through `serde_json` would make an infallible conversion look fallible.

---

## 3. The consumer contract

`zapretd`'s loader is `github.com/BurntSushi/toml`, and `internal/strategy/load.go` inspects
`MetaData.Undecoded()`: **any key the Go structs do not declare makes the file fail to load.** This is the
single constraint that shaped the module, and it has three consequences that are all load-fatal rather than
cosmetic:

1. Every emitted key must be in `internal/strategy/types.go`. The only free-form table is `OpSpec.Mod`
   (`map[string]string`) — and even its keys are whitelisted per-op by `checkModKey` against `modKeyOps`.
2. Every `op` name must be in the registry (`internal/desync/registry.go`), which is why an
   `IR → TOML` compiler cannot pass an unknown technique through the way a plain serialiser could.
3. A knob attached to an op that does not read it is an error, so the compiler has to know *which* op reads
   *which* knob — the `mod` keys are per-op, and `checkOpNeeds` rejects `ip_id` without a mode, `wssize`
   without a size, and `tamper` without a mod key.

So the compiler's serde structs are a **transcription** of `types.go`, field for field, and
`every_key_the_serialiser_can_emit_is_one_the_consumer_declares` asserts the emitted key set against a second
transcription of the same file. The guard was verified to have teeth by renaming one key in the table and
confirming the test fails; it is not a check that passes because both sides are empty.

Three op spellings that a plausible guess would get wrong, and that the registry settles:

| IR | Emitted `op` | Why not the obvious spelling |
|---|---|---|
| `Technique::Rst { ack: true }` | `rstack` | the registry has no `rst_ack`; `winws`' `--dpi-desync=rst_ack` is registered as `rstack` |
| `Technique::Fake` | `fake` | — |
| `Technique::HostFakeSplit` | `hostfakesplit` | — |

---

## 4. The two corpora, and why the golden test has three fixtures

`zapret-for-mac` `v0.2.0` does not record which Flowseal revision its `strategies/*.toml` came from, and the
tag the project pins — `1.10.3` — is **not** it. Two measurements establish that, and neither is an
assumption:

1. Running upstream's own `cmd/batconv` over the pinned `1.10.3` corpus **fails to parse**:
   `general-alt.bat:37: --dpi-desync-fake-unknown=stun.bin: unknown winws flag`. The reference converter has
   no `case` for `--dpi-desync-fake-unknown` (only `-fake-unknown-udp`), and `a588c78` introduced that flag
   into the corpus. So `batconv` provably never produced the published documents from this corpus.
2. Running the same unmodified `cmd/batconv` over the upstream tree at `3b6023c` — the parent of `a588c78` —
   reproduces **all 21** published documents exactly.

Hence `fixtures/zapret/bat-parity` (Flowseal `3b6023c`, 21 files) is the matched pair, and the parity test
over it is the exhaustive one. The pinned `1.10.3` corpus is still compared, because it is the corpus the
product actually ships.

| Corpus | Strategies | Profiles | Ops | Reproduces the published document |
|---|---|---|---|---|
| `bat-parity` (`3b6023c`) | 21 | 186 | 256 | 20 of 21 — the one exception is §5 |
| `bat` (`1.10.3`) | 22 | 195 | 269 | 18 of 22 — three are Flowseal input drift, one has no published counterpart |

The corpus guard `the_corpora_are_the_shape_they_claim` pins the exact relationship, so a refresh cannot
silently change what "parity" means:

- `bat-parity` ⊂ published: the only published document without a `.bat` counterpart is `cloud-gaming`.
- `bat` = `bat-parity` + `general-alt13`, which `1.10.3` added and `3b6023c` does not have.
- The two deviation tables are disjoint, because they are consulted in order and a stem in both would take
  the first table's paths while the second table's reason went unchecked.

### 4.1 The deviation tables

A difference against a published document is a failure **unless** it is listed by path. Both tables are in
the test file; `general-exp` and `general-simple-fake` are drift, and the paths name the exact leaves:

| Strategy | Table | Cause |
|---|---|---|
| `general-exp` | drift | Flowseal edited it after `3b6023c`: `1b8bbbb`, `e5fde17` (which also renamed the `quic_initial_4pda.to.bin` blob) and `2dcb574` |
| `general-simple-fake` | drift | Flowseal replaced that profile's `fake` with `hostfakesplit` (`a588c78`, `1b8bbbb`) |
| `general-fake-tls-auto` | converter disagreement | §5 |

The drift entries exist so that "known input drift" can never be silently re-read as "unknown compiler
bug": the test fails if the difference set changes in *either* direction.

`description` is the one key excluded from the comparison, because the two producers name themselves
differently. That exclusion is not allowed to hide anything: `the_description_delta_against_upstream_is_deliberate_and_pinned`
asserts both texts verbatim and asserts that both name the same upstream `.bat`.

---

## 5. The one place we disagree with the reference converter, on purpose

`winws`' `!` fake means "the engine's own built-in ClientHello". `batconv`'s `blobRef` maps it to the empty
string — with the comment "`!` selects nfqws' built-in fake; our FakeSpec spells that 'unset'" — which
**drops the fake entirely**. We write `"!"`, which `zapretd`'s `LoadFake` resolves to the built-in hello.

That is a real behavioural difference, it is one strategy out of the 21 in the matched corpus, and it is
pinned by path rather than hidden. The alternative — matching `batconv` byte for byte by dropping the fake —
would make our output silently mean something else than the source, which is exactly the failure mode
handbook §11.2 forbids. The deviation is recorded in `PARITY_DEVIATIONS` with its reason, and the test
fails if the difference set changes, so the choice cannot decay into an accident.

---

## 6. Losses and refusals

The TOML schema is narrower than the IR in two places, and both are the consumer's own design decisions.
Rather than choosing one behaviour and hiding it, the compiler distinguishes three outcomes:

**Recorded in `CompiledToml::losses`** (the document is written, the drop is reported):

| IR | Schema | What happens |
|---|---|---|
| `FakePayloads::tls`/`http`/`quic` hold every value the source passed | `FakeSpec` keeps one `String` per kind | the **last** value wins, matching the reference converter; the count and the dropped values go into a loss line |
| `FakePayloads::unknown` | no key at all | dropped, and reported |

**Refused with `ErrorCode::ZapretIncompatibleField`** (no document at all):

| Input | Why refusing beats emitting |
|---|---|
| `Technique::Unknown` | the op name is not in the registry, so the file would not load |
| bare `Technique::Tamper` | `checkOpNeeds` rejects a `tamper` op with no mod key, and IR v1 has nowhere to put one |
| `WsSize` size 0, size > 65535, scale > 255 | `parseWSSize` and `checkOpNeeds` would reject the file |
| `badseq_increment` > `i32::MAX` | the schema field is an `int32`; a wrap would make the engine read a different number |
| a `host_mod` key `hostfakesplit` does not read, or `altorder` outside 0..=1 | `checkModKey`/`checkAltOrder` would reject the file |
| a `FakePayload::Literal` not spelled `0x…` | the loader would read it as a *file name* and look for a blob that does not exist |

A refusal carries the strategy, the profile index and the op index in the message and the offending knob in
the detail, so the failure points at the strategy rather than at a TOML file the user never wrote.

`is_lossless()` is the caller-facing summary: `true` means the engine will run exactly what the IR says.

### 6.1 Measured on the shipped corpus

| Corpus | Strategies | Lossy | Loss lines |
|---|---|---|---|
| `bat` (`1.10.3`) | 22 | 16 | 45 |
| `bat-parity` (`3b6023c`) | 21 | 10 | 30 |

Every loss line is one of the two schema gaps above, and every one of them was cross-checked against the
source `.bat` rather than assumed to be a converter artefact. The check that mattered: `general-alt`'s last
profile reports the *same* two payloads as both `--dpi-desync-fake-tls` and `--dpi-desync-fake-unknown`
values, which looks like a duplication bug in Z1's converter. It is not — that profile really does pass both
flags twice with both values.

### 6.2 What the compiler has no refusal for, and why that is not a gap

`neko-import` already refuses the `winws` flags whose knobs IR v1 does not model
(`--dpi-desync-fakedsplit-mod`, `--dpi-desync-udplen-increment`, `--dpi-desync-ipfrag-pos-*`,
`--wssize-cutoff`, `--dpi-desync-fake-syndata`, `--skip`). Those knobs therefore cannot arrive at the
compiler, so adding a refusal for them would be dead code pretending to be a safety net.

The corresponding schema fields are still **declared** in the mirrors and left at `None`, because the mirror
is the contract: a partial transcription would make the schema guard meaningless.

---

## 7. Two behaviours worth keeping

- **`any_protocol` spreads over the whole profile.** `winws` gates `--dpi-desync-any-protocol` on the profile
  while the schema carries it per op. The compiler computes the profile's value once and copies it onto
  every op, which is what both `winws` and the reference converter do. It matters: an `ip_id` op sitting next
  to an any-protocol `fake` has to carry the flag too, or the compiled profile matches strictly less than
  the source did.
- **Absent stays absent.** Every optional field is skipped when unset rather than written as a zero, so
  "the source did not say" remains distinguishable from "the source said zero" all the way to the file — the
  same rule Z0 recorded for the IR itself.

---

## 8. Point 3 of the §4 list: the capability matrix

§4's Z2 item 3 asks for `CapabilityMask`/`EngineCompat` to be filled from the `v5` §2.3 capability matrix.
That work landed in the **Z0 slice**, in the same `crates/neko-domain/src/zapret.rs`, and Z2 leaves it as it
is:

- `CapabilityTier` (`capability_tier()`) and `PlatformMask` (`derived_platforms()`) are **derived** from the
  technique set, not stored, so they cannot go stale against the ops. `WINDOWS`, `LINUX` and `MACOS_DIVERT`
  are set for every strategy — between them `winws`, `nfqws` and `zapretd`'s `divert` transport cover the
  whole technique surface this IR can express — and `MACOS_PROXY` is added only when no profile needs
  injection, sequence manipulation, an unknown technique or whole-protocol matching. That is the
  `limits.md` table transcribed as code, and it is covered by the `capability_tier`/`derived_platforms`
  tests in `zapret.rs`.
- **`EngineCompat` stays empty, deliberately.** A strategy converted from a Flowseal `.bat` makes no version
  claim: the `.bat` files invoke `winws.exe` with flags and never name a build. Filling `version_req` would
  mean inventing a number that nothing can check. The engine version floors this product actually has are
  the **upstream pins**, and they belong to the engine layer rather than to the compiler: Z3 fixes
  `bol-van/zapret` `v72.13` for `nfqws`/`winws` and Z4 fixes `naladwepo/zapret-for-mac` `v0.2.0` for
  `zapretd` — see `upstream/zapret.toml`, `upstream/zapret-for-mac.toml` and
  `docs/adr/ADR-0028-zapret-engine-acquisition.md`. Those pins are enforced where they *can* be, by
  `ZapretEngineResolver` (§11.3) probing the engine it actually resolved, not by `version_req`: no compiler
  can evaluate a version requirement, because no compiler ever sees the local engine. `EngineCompat` is
  honoured where a strategy does carry it (imported `zapret://` links), and refusing a strategy whose
  requirement the local engine fails remains the engine layer's job.

---

## 9. Tests

`crates/neko-runtime/src/zapret/compiler.rs` (12):

- The schema guard: `every_key_the_serialiser_can_emit_is_one_the_consumer_declares`.
- Fake payload spellings: `the_three_fake_payload_spellings_reach_the_document_verbatim`,
  `a_fake_literal_that_is_not_hex_is_refused`.
- Losses: `a_multi_valued_fake_keeps_the_last_and_reports_the_rest`,
  `a_lossless_projection_reports_no_losses`.
- Refusals: `an_unknown_technique_is_refused_rather_than_written_under_a_name_zapretd_lacks`,
  `a_bare_tamper_is_refused`, `a_wssize_the_loader_would_reject_is_refused_here_instead`,
  `a_badseq_increment_that_does_not_fit_the_schemas_int32_is_refused`,
  `a_host_mod_entry_hostfakesplit_does_not_read_is_refused`.
- Behaviour: `rst_with_ack_is_spelled_rstack`, `the_any_protocol_flag_spreads_over_every_op_in_the_profile`.

`crates/neko-runtime/tests/zapret_toml_golden.rs` (7): `the_parity_corpus_reproduces_the_published_documents`,
`the_pinned_corpus_matches_except_where_flowseal_moved_the_input`,
`the_corpora_are_the_shape_they_claim`, `the_strategy_upstream_never_published_still_compiles`,
`the_description_delta_against_upstream_is_deliberate_and_pinned`,
`the_published_corpus_covers_every_op_the_compiler_emits`, `compiling_a_strategy_is_deterministic`.

The last two are cheap guards on the *fixtures* rather than on the code, and both earned their place: the
op-coverage guard is what caught `corpus_stems` hard-coding a `.bat` suffix and silently iterating an empty
list for the published corpus.

Nothing in either file touches the network or a `zapret-for-mac` checkout — every input is a committed
fixture, per handbook §19.

---

## 10. Explicitly not done

- **No `IR → argv` compiler and no engine.** Z2 is the macOS/`zapretd` output format only. A strategy can now
  be compiled to a loadable file but not yet started, so there is still no engine supervisor, no tester and
  no `neko-control`/`neko-api`/`neko-tui` surface for zapret.
- **No `just`/`xtask` engine recipes.** §18's init/download/build recipes remain Z3+ work, as Z1's record
  already stated. `fixtures/zapret/README.md` names the manual refresh procedure; no recipe automates it.
- **No `ADR-0027-zapret-raw-tier-planes.md`.** It is required **before Z3** and was not needed for Z2, so it
  was not created. `ADR-0028` is required before Z4.
- **No macOS host was needed or used.** The slice was designed to be golden-testable without root, which is
  why macOS starts earlier than its Z4 position in the engine order would suggest.
