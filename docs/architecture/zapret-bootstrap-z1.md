# neko-zapret — Bootstrap Z1 record (`.bat` converter, `zapret://` codec, assets, detection)

**Status:** implemented, verified.
**Date:** 2026-09-25.
**Scope:** `docs/architecture/zaprs-implementation-foundation-handbook-v1.md` §4 «Bootstrap Z1 —
IR-компилятор фундамент + `.bat`-конвертер + `zapret://`» plus the §14.2/§14.3 asset contract. Nothing
from Z2–Z6 is included; `neko-runtime`, `neko-platform`, `neko-control`, `neko-api` and `neko-tui` are
untouched.

This document is the audit trail for Z1. It records the decisions the handbook leaves open (what a
converter does with a flag it cannot represent, what "version" means in a link, what a qualified path
becomes), the five defects the test suite caught while the slice was being finished, and the two
refactors that were forced by the workspace's own lint gate. The code is the source of truth; this file
records *why* it is shaped the way it is.

---

## 1. Exit criterion

> **Выходной критерий Z1:** `.bat`-файл Flowseal конвертируется в IR, IR сериализуется в `zapret://`-строку,
> строка детектируется и декодируется обратно в тот же IR (round-trip тест).

Covered by `crates/neko-import/src/zapret/batconv.rs::tests::a_converted_strategy_survives_the_zapret_link_round_trip`,
which converts the real `general (ALT11).bat` fixture, asserts the detector accepts the produced link, and
asserts the decoded spec is `==` to the converted one. `==` here is the whole IR: window, every profile's
filter, every op and every resolved `AssetRef` digest, not just the name.

---

## 2. What Z1 added

| File | Lines | Responsibility |
|---|---|---|
| `crates/neko-import/src/zapret/mod.rs` | 108 | `ZapretSource` and `detect_source` (path/`.bat`, `zapret://`, pasted-`.bat` markers) |
| `crates/neko-import/src/zapret/batconv.rs` | 2605 | the `.bat` → IR converter |
| `crates/neko-import/src/zapret/codec.rs` | 414 | `zapret://v1/<b64url(deflate(json))>#name` encode/decode |
| `crates/neko-import/src/zapret/assets.rs` | 544 | content-addressed asset store, `AssetResolver`, in-memory and catalog-backed resolvers |
| `crates/neko-import/src/zapret/test_support.rs` | 234 | fixture loaders shared by the tests (compiled only under `cfg(test)`) |
| `fixtures/zapret/bat/*.bat` | 22 files | the pinned Flowseal corpus, CRLF→LF only, each with a `::` provenance header |
| `fixtures/zapret/assets/` | 15 files, 10 382 bytes | the payload blobs and list files the corpus references |

The five files in the table above are the *only* place Z1 touches Rust. `neko-import` also gained two
branches outside the module (`detector.rs`: classify `zapret://` as `ImportFormat::Zapret`; `lib.rs`: warn
instead of fail when a strategy reaches the server importer) and `export.rs` gained
`zapret_share_uri`. `neko-domain` gained the `FakePayload` enum (§3.4) and `ImportFormat::Zapret`.

---

## 3. The `.bat` converter

### 3.1 The corpus is the specification

§1 п.10 pins the golden source, so the converter was written against the real files rather than against a
description of them. The committed fixture set measures:

| Quantity | Value |
|---|---|
| `.bat` strategies | 22 |
| `--new`-separated profiles | 195 (21 files with 9, `general (ALT5).bat` with 6) |
| distinct `--flags` | 33 |
| referenced asset names | 18 — 15 committed, 3 (`list-general-user.txt`, `list-exclude-user.txt`, `ipset-exclude-user.txt`) deliberately absent |
| desync modes in use | `fake`, `multisplit`, `hostfakesplit`, `fakedsplit`, `multidisorder`, `syndata` |
| fooling modes in use | `ts`, `badseq`, `md5sig` |

`every_pinned_strategy_converts_with_the_expected_profile_count` walks every fixture, asserts all 22
convert, asserts the per-file profile count, and asserts the provenance and schema version. The three
absent user lists are load-bearing test data, not an oversight: `service.bat`'s `load_user_lists` creates
them empty on first run, so their absence is what proves a missing asset is *reported* rather than dropped
(`golden_assets()` in `test_support.rs` adds them back).

### 3.2 Tokenisation

The converter reproduces `cmd.exe`'s rules rather than splitting on whitespace, because the corpus depends
on all three of them:

- `^` at end of line joins the next line (every file uses this — the strategy is one logical command line
  spread over ten physical lines);
- `"` groups a value, so `--hostlist="%LISTS%list-general.txt"` is one token;
- `^` outside quotes escapes the next character, which is how `general (FAKE TLS AUTO).bat` writes
  `--dpi-desync-fake-tls=^!` to mean the single value `!`.

Everything before the first `--` token in the `winws.exe` statement is the `start … "%BIN%winws.exe"`
prefix and is discarded, which is also why `%~n0` in `start "zapret: %~n0"` is not an unknown variable.
`continuations_quotes_and_escapes_are_tokenised_like_cmd_exe` asserts all of this in one command line.

### 3.3 Three verdicts, never a silent drop

The handbook's §19 rule ("no silent loss") is implemented as an exhaustive three-way classification of
every `--flag` the corpus can contain. A flag is either **represented** (it reaches the IR), **refused with
a stated reason** (`ConvertError::Unrepresentable`), or **refused as unknown** (`ConvertError::UnknownFlag`).
There is no fourth outcome and no path that discards a flag.

`UNREPRESENTABLE` is data rather than a chain of `match` arms, so each reason is written once and the
diagnostic can name the actual field the IR lacks. All 15 entries:

| Flag | Why the IR cannot hold it |
|---|---|
| `--dpi-desync-ttl` | the IR has no TTL field |
| `--dpi-desync-autottl` | the IR has no TTL field |
| `--dpi-desync-ts-increment` | the IR has no TCP-timestamp field |
| `--dpi-desync-badack-increment` | the IR has no bad-ack field |
| `--dpi-desync-start` | the IR carries a cutoff but no start counter |
| `--dpi-desync-fake-syndata` | the IR has no syndata payload field |
| `--dpi-desync-hostfakesplit-midhost` | the IR carries one raw `host_mod` string, no separate midhost field |
| `--dpi-desync-fakedsplit-mod` | the IR attaches `host_mod` to `hostfakesplit` only |
| `--dpi-desync-udplen-increment` | the IR models `udplen` without its increment |
| `--dpi-desync-udplen-pattern` | the IR models `udplen` without its pattern |
| `--dpi-desync-ipfrag-pos-tcp` | the IR models `ipfrag` without its split position |
| `--dpi-desync-ipfrag-pos-udp` | the IR models `ipfrag` without its split position |
| `--wssize-cutoff` | the IR carries a `wssize` value but no `wssize` cutoff |
| `--hostlist-auto` | the IR has no auto-hostlist field |
| `--skip` | see §3.5 |

A further rule catches a *mismatched* profile rather than an unrepresentable flag: a knob whose value
is representable but which no op in that profile reads is **passed through to the engine** as the raw
option it is, and the conversion carries an `unconsumed_knob` warning naming the knob and the modes
that do not read it. `a_knob_with_no_consuming_op_is_passed_through_with_a_warning` pins the case that
matters — `--dpi-desync=multisplit` does not read `--dpi-desync-fake-tls`, so the blob is emitted as
`--dpi-desync-fake-tls=<name>` exactly as upstream writes it and the user is told it does nothing here.

> **Changed by `ADR-0091` (iteration 31, finishing pass).** This was a refusal, on the reading that
> the profile was defective. It is not: `nfqws` parses the whole profile before anything asks which
> op reads which knob, so all eight vendored presets in this class **run**, and refusing them made the
> converter stricter than the only component that decides what executes. The rule's purpose — a knob
> must not be *dropped* — is satisfied by passing it through, which is also the one alternative that
> keeps the emitted argv identical to upstream's.

## 3.3.1 Reading a profile the way `nfqws` reads it (`ADR-0091`)

`tokenize_profile` follows the engine's own reading rather than a line-based intuition:

- a line that starts with `--` is a flag; one that starts with a single `-` is the same long option
  canonicalised (`getopt_long_only`), which is what `original_bolvan_v2_badsum_lite.txt` writes;
- a line that starts with neither **continues the previous token's value** — appended after `=` when
  the token already had one (`--ipset-exclude-ip=1.1.1.1,` + `1.0.0.1,` is the comma list
  `parse_ip_list` splits), or supplying it when it did not (`--wssize` + `1:6` → `--wssize=1:6`). This
  is `config_from_file`, which joins every line with a space before word-expanding it;
- `--hostlist=<file>,<domains>` — a value `nfqws` would open as one file name and fail on, fatally —
  is split into the hostlist asset plus `--hostlist-domains`;
- a continuation with no token to continue is still reported, so the rule cannot turn a stray line
  into an invented value.

### 3.4 `FakePayload`: the IR gap Z1 had to close

Z0's `FakePayloads` held bare `AssetRef`s, which cannot represent two of the 22 golden strategies:
`general (FAKE TLS AUTO).bat` writes `--dpi-desync-fake-tls=^!` (winws' built-in template) and
`--dpi-desync-fake-tls=0x00000000` (literal bytes), and `general (ALT).bat` writes
`--dpi-desync-fakedsplit-pattern=0x00`. Z1 therefore widened the seven `FakePayloads` fields from
`Vec<AssetRef>` to `Vec<FakePayload>`:

```rust
pub enum FakePayload {
    BuiltIn,                          // `!`
    Literal { bytes: String },        // `0x…`, kept verbatim
    Asset { asset: AssetRef },        // `@file` / `file`
}
```

This is an **additive** §6.3 deviation of the same kind Z0 recorded: no Z0 field was removed, the two
spellings that previously had no home now round-trip, and `fake_payloads_cover_every_spelling_the_corpus_uses`
asserts all three variants survive JSON. `the_builtin_and_literal_fake_spellings_are_preserved` asserts
against the real fixture that the escaped `^!` becomes `BuiltIn` and that a literal and a file coexist in
one `--dpi-desync-fake-unknown` pair.

### 3.5 `--skip` is a directive, not a flag — and it is refused, not obeyed

Upstream's `batconv` treats `--skip` as a converter directive: it drops the whole profile and writes a
comment saying how many it dropped. Z1 deliberately does **not** copy that. The IR has no way to say
"this profile was skipped", so obeying the directive means silent loss, which §19 forbids. `--skip` is
therefore reported as `Unrepresentable` with a reason that says exactly that.

Because `--skip` carries no `=value`, this needed an ordering decision inside the dispatcher: a token with
no value is either a valueless directive or a flag whose value went missing, and the useful message differs.
`apply_flag` therefore consults `UNREPRESENTABLE` *before* raising `FlagNeedsValue`, so `--skip` reports its
reason while `--dpi-desync-ttl` (also refused, but for a real reason) reports its own rather than a
misleading "needs a value".

### 3.6 `synack` is preserved, not dropped

`nfqws` accepts `--dpi-desync=synack`, but IR v1 has no variant for it. Rather than dropping the profile or
failing the whole file, `Mode::SynAck` becomes `Technique::Unknown { key: "dpi-desync", value: "synack" }` —
the same forward-compatibility escape hatch Z0 defined. `Unknown` is classified `RawRequired`, so the
capability tier stays conservative: an option the IR cannot interpret is never claimed to work on the
degraded macOS `proxy` transport.

### 3.7 Knob → op attachment

`winws` keeps every `--dpi-desync-*` knob on the profile; the IR keeps it on the individual op that reads
it. The attachment table is derived from the reference `batconv`, which derived it from zapret's
`nfq/desync.c`, not guessed. Two consequences are visible in the code:

- **A knob can attach to more than one op.** `--dpi-desync=fake,fakedsplit` legitimately puts `repeats` on
  both, so `take`/`take_vec` clone rather than move, and "claimed" is a set rather than a bool.
- **Ops keep source order.** Modes are projected in the order `--dpi-desync` listed them, then `WsSize`,
  then `IpId`. `ip_id_is_emitted_after_the_desync_modes_that_precede_it_in_the_source` pins this, because
  reordering would change what `winws` would have done.

### 3.8 Game filter

`%GameFilterTCP%`/`%GameFilterUDP%`/`%GameFilter%` expand exactly as `service.bat`'s `load_game_filter`
does: `12` (a dummy port, meaning "disabled") by default, `1024-65535` for the side(s) enabled by
`-game-filter`, and the caller may pass any range. When a side is disabled, the profile that exists only to
serve it still converts — dropping it would lose a strategy the user can re-enable — but it carries a
`ConvertWarningCode::GameFilterDisabled` note naming the placeholder port. `enabling_the_game_filter_replaces_the_placeholder_ports`
and `the_game_filter_helpers_match_service_bat` pin both halves.

### 3.9 Naming

A converted strategy is named after its source file (`general (ALT11).bat` → `general-alt11`), capped at
80 bytes on a character boundary so a long upstream name cannot produce a name that splits a multi-byte
character. Profiles are named `p{index}-{proto}-{ports|l7|all}` and capped the same way, so a profile name
cannot be a megabyte long because the port list is.

---

## 4. The `zapret://` codec

Wire format, per §1 п.3/п.9:

```text
zapret://v1/<base64url_no_pad(deflate(utf8(json(spec))))>#<percent-encoded name>
```

Three decisions worth recording:

- **The fragment is advisory.** The payload is authoritative; a fragment that disagrees is logged at
  `warn` and ignored rather than rejected, so a link pasted through a chat client that mangles the `#`
  part still imports. `the_fragment_is_advisory_and_the_payload_wins` pins it.
- **`v1` is the link version, not the IR schema version.** They are checked separately: a body with no
  version segment at all is `ParseFailed` (the link is malformed), a body declaring a version this build
  does not speak is `ApiIncompatible` (the link is fine, we are too old), and a payload whose
  `ir_schema_version` is newer than `IR_SCHEMA_VERSION` is also `ApiIncompatible` — but with a message
  naming the schema, not the link. `malformed_links_are_refused_with_a_precise_reason` enumerates all
  three.
- **Bounds are enforced before allocation.** `MAX_ENCODED_BYTES` (4 MiB) bounds the base64, and
  `MAX_DECOMPRESSED_BYTES` (64 KiB) is enforced by inflating through a `.take(MAX + 1)` ceiling, so a
  deflate bomb is refused while inflating rather than after the allocation it was trying to cause.
  `a_deflate_bomb_is_refused_by_the_output_ceiling` builds a payload that fits the encoded bound and
  asserts it is still refused.

---

## 5. Content-addressed assets (§14.3)

An asset is stored at `<catalog_dir>/assets/<hex(sha256)>` — never under its own name — so a malicious
`.bat` cannot choose where a write lands. `AssetRef` carries the digest, the display name and the size;
`resolve` fails closed with `ErrorCode::ZapretAssetMissing`, and `verify` re-checks both size and digest so
a truncated or tampered file is caught rather than used.

`materialize` is idempotent and repairs a corrupt file at the digest path (write to a sibling staging file,
`fsync`, then rename), so a reader never observes a half-written asset.

Two path rules are enforced in the converter, and they are deliberately *different*:

- A **qualified** path is reduced to its last component: `C:\zapret\lists\list-general.txt` →
  `list-general.txt`. The loader resolves list and blob names against its own directories, so this is
  correct and is what upstream does.
- A path that **walks upward** is refused: `../../etc/passwd` is `BadValue`, not the asset `passwd`.
  Reducing it would turn a traversal attempt into a plausible-looking asset name that later fails as
  merely "not available", hiding the real problem. `a_path_that_escapes_the_asset_directory_is_refused`
  pins both spellings.
- A value that **still contains `%…%`** after expansion is refused for the same reason: the variable was
  not one this converter knows, so no file on disk can carry that name, and
  `"asset is not available"` would be the wrong diagnostic.
  `an_unknown_variable_in_the_flag_region_cannot_reach_a_path` pins it.

---

## 6. Detection and routing

`detect_format` (the existing cheap classifier) gained one branch: a `zapret://` prefix is
`ImportFormat::Zapret`. `detect_source` (the zapret module's own entry point) accepts three signals:

1. a `.bat` extension when a path is known;
2. a `zapret://` prefix;
3. a buffer containing **both** `winws.exe` and `--dpi-desync`.

Signal 3 is an addition to what §14.1 names, and it exists because §15.2 routes the existing paste key
through this detector while a pasted `.bat` has no path. The two markers together are specific enough that
no proxy subscription produces them by accident — `proxy_inputs_and_unrelated_text_are_not_zapret` asserts
that a lone `winws.exe` mention, a lone `--dpi-desync` mention and a `vless://` link are all rejected.

`parse_container` in `lib.rs` gained a branch that pushes the warning
`zapret_strategy_not_a_server` and returns `Ok(())`. It is deliberately **not** an error: a strategy
reaching the *server* importer means the caller picked the wrong pipeline, and saying so is more useful
than a parse failure about a missing proxy scheme. `a_zapret_link_is_reported_as_a_strategy_rather_than_a_broken_proxy`
asserts the preview has no servers, carries the warning and lists nothing as invalid.

---

## 7. Defects found while finishing the slice

Recorded because they are the reason the code is shaped this way, and because four of the five were
*test* defects rather than implementation defects — the distinction matters when reading the suite later.

| # | Symptom | Resolution |
|---|---|---|
| 1 | `--skip` reported `FlagNeedsValue` instead of `Unrepresentable` | **implementation defect.** The valueless-directive case had to be classified before the value check; see §3.5 |
| 2 | `zapret://` (no version segment) reported `ApiIncompatible` | **implementation defect.** An empty body has no version to be incompatible with; it is now `ParseFailed` with its own message, while `zapret://v2/…` stays `ApiIncompatible` |
| 3 | `--hostlist=%MYSTERY%list.txt` reported `UnresolvedAssets` | **implementation defect.** A residual batch variable must be refused at the flag, not deferred to asset resolution where the diagnostic would read "asset not available"; see §5 |
| 4 | `--dpi-desync-fake-tls=../../etc/passwd` reported `UnresolvedAssets { names: "passwd" }` | **implementation defect.** `asset_name` reduced the path before the traversal check existed, so the traversal was silently laundered into a safe name; see §5 |
| 5 | `the_builtin_and_literal_fake_spellings_are_preserved` asserted the wrong profile index | **test defect.** The `0x00000000`/`^!` pair sits on the *third* profile and the mixed literal+file `fake-unknown` pair on the *eighth*, not the first and ninth. The converter was right; the expectation was written from a partial reading of the file |

Defect 4 is the one worth flagging to a reviewer: it was a real hole, not a message-wording issue, and it
was found only because the test asserted a *specific* error rather than "some error".

---

## 8. Two refactors forced by the lint gate

The workspace runs clippy `all` + `pedantic` with `-D warnings`, so both of these were required, not
optional:

- **`Consumed` was ten bool fields plus ten duplicated flag strings** in `check_consumed`. That is one
  knob name written twice, which drifts. It is now a `Vec<&'static str>` of claimed flag names with the
  names declared once as associated constants, and `check_consumed` asks the same constants. `project_fakes`
  also switched from matching a positional index into `FakeRefs::kinds()` to matching the flag itself, so
  the array's order is no longer a hidden contract.
- **`apply_flag` reached 145 lines.** It is now three functions: `apply_flag` (token parsing and the
  valueless-directive rule), `apply_known_flag` (the *what does this profile match* group), and
  `apply_desync_flag` (the *how is it broken up* group, plus the two pseudo-ops). The split is by meaning,
  not by line count, and every flag still has exactly one arm.

---

## 9. Verification evidence

| Gate | Result |
|---|---|
| `cargo fmt --all -- --check` | clean |
| `cargo check --workspace --all-targets` | clean (2 pre-existing `unused Result` warnings in `neko-runtime` lib-test, unrelated) |
| `cargo clippy -p neko-import --all-targets --all-features --no-deps -- -D warnings` | **zero** warnings in `zapret/*`, `detector.rs` or `export.rs`; every remaining finding maps to a pre-existing function in a file Z1 did not author (see the caveat below) |
| `cargo test -p neko-import` | 120 passed, 0 failed (55 of them matching `zapret`) |
| `cargo test --workspace` | only failures are the 2 pre-existing `neko-tui::traffic` tests documented as known-broken before this work |
| `python3 scripts/verify-static.py` | 79 passed, 1 failed — the failure is the pre-existing «repository has no generated build caches» check (`target/`, `dist/`, `.git` exist in a working copy) |

> **Caveat on the clippy gate.** `cargo clippy --workspace -- -D warnings` does **not** go green on this
> repository, and Z1 did not make it go green. `neko-domain` fails first on eight pre-existing findings in
> `dto.rs`, `event.rs`, `runtime.rs` and `server.rs`, which means `neko-import` is never linted by the
> workspace command at all. Z1 was therefore verified with `--no-deps` on `neko-import`, and the new code's
> cleanliness was established by grepping the findings for the changed paths. Three functions Z1 *did* make
> longer remain over the `too_many_lines` threshold (`parse_container` 136 → 149, plus `preview_text` and
> `sanitize_message`); all three were already over it at the commit Z1 started from.

Test inventory added by Z1 (55 tests, all names as they appear in `cargo test -- --list`):

- `zapret/batconv.rs` (32) — **golden corpus**: `every_pinned_strategy_converts_with_the_expected_profile_count`,
  `alt11_converts_the_whole_command_line_faithfully`, `the_top_level_asset_manifest_rolls_up_every_referenced_file`,
  `asset_refs_carry_the_digest_of_the_committed_bytes`, `repeated_fake_blobs_survive_in_source_order`,
  `ip_id_is_emitted_after_the_desync_modes_that_precede_it_in_the_source`; **exit criterion**:
  `a_converted_strategy_survives_the_zapret_link_round_trip`; **payload spellings**:
  `the_builtin_and_literal_fake_spellings_are_preserved`, `a_fakedsplit_pattern_stays_a_literal`; **strictness**:
  `unrepresentable_flags_name_the_flag_and_say_why`, `an_unknown_flag_names_the_file_line_and_flag`,
  `a_knob_with_no_consuming_op_is_refused`, `bad_values_are_reported_with_the_flag_that_carried_them`,
  `an_unterminated_quote_is_refused`, `a_bat_without_a_winws_line_is_refused`,
  `a_profile_with_no_desync_at_all_is_refused`, `a_profile_mixing_filter_tcp_and_filter_udp_is_refused`,
  `every_unresolved_asset_is_reported_together`; **path hygiene**:
  `a_path_qualified_asset_value_is_reduced_to_its_file_name`,
  `a_path_that_escapes_the_asset_directory_is_refused`,
  `an_unknown_variable_in_the_flag_region_cannot_reach_a_path`; **shape**: `a_filter_wildcard_means_every_port_of_that_transport`,
  `a_profile_of_pseudo_ops_only_is_valid`, `a_none_desync_mode_produces_no_op`,
  `legacy_desync_aliases_are_canonicalised`, `continuations_quotes_and_escapes_are_tokenised_like_cmd_exe`;
  **game filter**: `enabling_the_game_filter_replaces_the_placeholder_ports`,
  `the_disabled_game_filter_is_reported_per_inert_profile`, `the_game_filter_helpers_match_service_bat`;
  **naming**: `the_strategy_slug_is_stable_and_shell_friendly`, `the_generated_name_can_be_overridden`,
  `a_generated_name_is_bounded_and_never_split_mid_codepoint`.
- `zapret/codec.rs` (9): `a_minimal_spec_round_trips_through_a_link`, `a_link_is_url_safe_and_has_no_padding`,
  `an_unknown_technique_round_trips_verbatim`, `duplicated_options_survive_the_round_trip`,
  `the_fragment_is_advisory_and_the_payload_wins`, `malformed_links_are_refused_with_a_precise_reason`,
  `a_link_declaring_a_newer_ir_schema_is_refused`, `a_deflate_bomb_is_refused_by_the_output_ceiling`,
  `scheme_detection_is_case_insensitive_and_tolerates_surrounding_space`.
- `zapret/assets.rs` (7): `materialize_is_content_addressed_and_idempotent`,
  `materialize_replaces_a_corrupted_file_at_the_digest_path`,
  `resolve_and_verify_fail_closed_on_absent_truncated_and_tampered_assets`, `oversized_assets_are_refused`,
  `unsafe_names_are_rejected`, `in_memory_resolver_hashes_the_supplied_bytes`,
  `catalog_resolver_reads_the_search_path_and_materializes_into_the_catalog`.
- `zapret/mod.rs` (4): `a_bat_extension_is_enough_even_without_reading_the_file`,
  `a_pasted_bat_body_is_recognised_by_its_markers`, `a_zapret_link_is_recognised_without_a_path`,
  `proxy_inputs_and_unrelated_text_are_not_zapret`.
- Routing branches of §6: `detector.rs::tests::a_zapret_link_is_classified_as_a_strategy` and
  `lib.rs::tests::a_zapret_link_is_reported_as_a_strategy_rather_than_a_broken_proxy`.
- `export.rs` (1): `zapret_tests::the_share_link_is_the_codec_link_and_round_trips`.

---

## 10. Explicitly not done

- **No `just`/`xtask` recipes.** §18's engine init/download/build recipes and the strategy
  acquisition/conversion pipeline are Z3+ work; Z1's tests read only from the committed fixtures, so they
  need no network and no upstream checkout (handbook §19). A refresh recipe is named in
  `fixtures/zapret/README.md` but not implemented.
- **No TOML parity.** The `zapret-for-mac` `v0.2.0` corpus is the Z2 golden source and was not read for
  Z1 beyond the knob-attachment table.
- **No engine, no compiler, no tester.** There is no `IR → TOML` or `IR → argv` compiler, no engine
  supervisor, no tester and no `neko-control`/`neko-api`/`neko-tui` surface, so a strategy imported by Z1
  cannot yet be run — only stored (Z0) and inspected.
- `ADR-0027-zapret-raw-tier-planes.md` is required **before Z3** and
  `ADR-0028-zapret-macos-vendored-daemon.md` **before Z4**; neither is needed for Z1 and neither was created.
