# Working document: iteration 102 — a pasted AnyTLS + Reality link is a node

> Document status: done
> Started: 2026-11-28 · Last updated: 2026-11-28
> This is the iteration's memory. After context compaction, re-read it in full and compare it with
> `git status`. It must describe the real state of the working tree, not intentions.

## 1. Task

The maintainer pasted a link exported by vpnctl (the Go control plane) into NekoTUI. NekoTUI
reported it invalid. The link is the de-facto AnyTLS + Reality extension:

```
anytls://<password>@<host>:10443?security=reality&sni=<target>&fp=firefox&pbk=<key>&sid=<id>
         &min_idle_session=2&idle_session_check_interval=30s&idle_session_timeout=30s#name
```

| # | Task item | Acceptance criterion (verifiable) | State | Evidence |
|---|---|---|---|---|
| 1 | Find out whether the exporter or the importer is at fault; change the exporter only if the importer is already correct | A written comparison of the link grammar against the published/implemented ones, and a reproduction that names the failing stage | done | §4 H1–H3; the parser accepted the link, `preview_text` did not |
| 2 | A pasted vpnctl AnyTLS + Reality link imports as one valid node | `preview_text` returns one server, zero invalid; regression fails on the base commit | done | `a_vpnctl_anytls_reality_link_survives_the_candidate_stage` |
| 3 | Every parameter in the link reaches the node and the compiled outbound, including the three AnyTLS session knobs | import → spec → `outbound()` carries `security/pbk/sid/fp` and `min_idle_session`/`idle_session_check_interval`/`idle_session_timeout` | done | `a_vpnctl_anytls_reality_link_compiles_to_an_outbound`; `anytls_outbound_carries_the_session_tuning` |
| 4 | Round trip: export writes the same tuning the import read | canonical link contains the three fields; sing-box JSON import keeps them | done | `anytls_reality_link_keeps_the_extension_and_session_tuning`; `maps_singbox_anytls_outbound_and_forces_tls` |
| 5 | Live: a node compiled from the pasted link works against the real server | pinned sing-box `check` passes; three SOCKS requests answer 200 | done | §8 |

States: `not started` · `in progress` · `partial (remaining: …)` · `done` · `unclear (question: …)` · `not done (reason: …)`

## 2. Initial repository state

- Branch `main`, commit `c711763` (iteration 101), working tree clean, one stash entry left by an
  older author (untouched).
- Version `0.1.101`; the iteration convention makes this one `0.1.102`.
- Iteration 101 report: `docs/iteration_reports/nekotui-rs-iteration-101-report.md`.
- Importer: `neko-import`; node model: `neko-domain`; plan compiler: `neko-runtime`.

## 3. Code map

| File / module | Responsibility | What changed | What to verify |
|---|---|---|---|
| `crates/neko-import/src/detector.rs` | Classifies a paste | `URI_SCHEMES` is `pub(crate)` and documented as the one list | detector tests |
| `crates/neko-import/src/lib.rs` | Candidate extraction and pipeline | `PROXY_SCHEMES` aliases `detector::URI_SCHEMES`; the second list is gone | preview regression |
| `crates/neko-import/src/protocols/uri.rs` | `anytls://` reader | reads the three session query names | URI test |
| `crates/neko-domain/src/server.rs` | `AnyTlsSpec` | three optional, serde-defaulted fields | domain tests, old `spec_json` loads |
| `crates/neko-import/src/normalize.rs` | Validation/repair | duration validator, warning `warn_anytls_duration` | normalize tests |
| `crates/neko-import/src/structured.rs` | sing-box/Clash/legacy JSON | reads the same fields, both spellings | structured test |
| `crates/neko-import/src/export.rs` | Canonical link | writes the fields back | URI canonical test |
| `crates/neko-runtime/src/singbox/compiler.rs` | Outbound JSON | emits the fields; duplicate `type` key removed | compiler test + live `sing-box check` |
| `crates/neko-runtime/src/singbox/compiler/tests.rs` | Compiler tests | two AnyTLS tests, one end-to-end import→compile | `cargo test -p neko-runtime --lib anytls` |
| `crates/neko-domain/src/server/warp_node_tests.rs` | `is_encrypted` fixture | new fields set to `None` | package test |

## 4. Hypotheses and checks

| # | Hypothesis about the cause | How to check | Result | Conclusion |
|---|---|---|---|---|
| H1 | The URI parser rejects `security=reality`/`pbk`/`sid` for `anytls://` | call `parse_uri_with_warnings` on the pasted text | **accepted**: one `AnyTlsSpec`, `TlsMode::Reality`, fingerprint `firefox`, password with `=` decoded correctly | rejected |
| H2 | The full pipeline rejects the link before the URI parser sees it | call `preview_text` on the same text | **invalid**: `no supported proxy entries found` | confirmed |
| H3 | The candidate scanner keeps its own scheme list and it lacks `anytls://` | read `extract_candidates`/`PROXY_SCHEMES` and `detect_format`/`URI_SCHEMES` | two lists; the scanner's has no `anytls://` and no `naive` family | confirmed |
| H4 | The exporter should emit a different encoding that the importer already accepts | compare the published grammar, the de-facto extension, `singbox-launcher`'s contract and `sing-box-extended`'s own `parser/link/anytls.go` | stock `anytls://` has no Reality slot; extended's parser ignores `pbk`/`sid` too; launcher documents the same extension | rejected — the format is the best available one |
| H5 | The three session knobs are an unknown vendor extension | read the sing-box outbound docs and `singbox-launcher`'s generated anytls contract | they are documented sing-box fields and documented link parameters | rejected — they belong on the node |

## 5. Work plan

- [x] Step 1 — reproduce at the preview level, name the stage
- [x] Step 2 — one scheme list; regression test for the drift
- [x] Step 3 — carry the three session fields through domain/import/compiler/export
- [x] Step 4 — live check with the pinned engine
- [x] Step 5 — ADRs, CHANGELOG, report, version, verification

## 6. Decisions, risks, must-not-break

- Decision: fix the importer, not the exporter (`ADR-0257`). The format is the de-facto extension and
  no standard `anytls://` can express Reality.
- Decision: session tuning is a field of the node, optional and not part of identity (`ADR-0258`).
- Decision: an unparsable duration is dropped with a warning, not carried into the engine config.
- Risk: an old stored `spec_json` has none of the new keys; `serde(default)` keeps it loading and
  `None` leaves the engine defaults, so the behaviour is exactly the pre-iteration one.
- Must not break: links without the three fields canonicalise to the same shape as before; the
  sing-box outbound for such a node is byte-for-byte the previous shape; `naive`, `juicity`, `ssr`,
  `tg` classification; the dedupe key of an AnyTLS node does not change.
- Must not break: the running packaged NekoTUI instance is read-only; nothing was restarted.

## 7. Open questions

- `sing-box-extended`'s own link parser ignores `security`/`pbk`/`sid`, so a user who converts a
  link with that binary alone still loses Reality. That is the fork's limitation, recorded here, not
  something NekoTUI can fix upstream.
- The reference contract warns `reality_fp_not_chrome` for `fp=firefox`. vpnctl chooses Firefox
  deliberately, and sing-box accepts it; no change was made on the strength of a warning.

## 8. Verification log

| Date and time | Command | Result | Notes |
|---|---|---|---|
| 2026-11-28 21:55 | `cargo test -p neko-import scratch_vpnctl_anytls_link` (scratch) | parser accepted | isolated the failure to the pipeline |
| 2026-11-28 21:56 | `cargo test -p neko-import scratch_preview_vpnctl_anytls_link` (scratch) | `servers=0`, `no supported proxy entries found` | reproduced the report |
| 2026-11-28 22:20 | `cargo test -p neko-import -p neko-domain` | 224 + 284 passed | includes the new regressions |
| 2026-11-28 22:21 | `cargo test -p neko-runtime --lib anytls_outbound_carries` | 1 passed | compiler shape |
| 2026-11-28 22:22 | `cargo test -p neko-runtime --lib a_vpnctl_anytls_reality_link_compiles` | 1 passed | import → compile |
| 2026-11-28 22:14 | `cargo run -p xtask -- sing-box` | fetched 1.14.4 | the pinned stock engine |
| 2026-11-28 22:16 | `sing-box check -c /tmp/nekotui-anytls-run.json` | passed | the compiler's outbound is accepted as-is |
| 2026-11-28 22:17 | 3 × `curl -x socks5h://127.0.0.1:18082 https://example.com/` | 200 in 0.88 s / 0.43 s / 0.35 s | one established session; the real node |
| 2026-11-28 22:30 | `cargo test --workspace --no-fail-fast` | see report | four pre-existing `zapret::lan_relay` failures |
| 2026-11-28 22:35 | `cargo fmt --all -- --check`, `cargo clippy …`, `python3 scripts/verify-static.py`, `python3 scripts/check_structure.py` | see report | |

The scratch tests used the maintainer's real node to reproduce; they were deleted before the report,
and the committed regressions use documentation addresses and placeholder keys.
