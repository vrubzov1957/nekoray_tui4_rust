# Iteration 102 report: a pasted AnyTLS + Reality link is a node

**Project:** NekoTUI (Rust/ratatui) · **Date:** 2026-11-28 · **Working document:**
`docs/working/nekotui-rs-iteration-102-working.md`

## Status

**SUCCESS**

The reported link is accepted: the importer stages had drifted apart and the candidate scanner did
not know `anytls://`, although the URI parser did. One scheme list now feeds both stages, and the
three AnyTLS session parameters the link carries survive import, compilation and export. The exact
pasted node was verified end to end against the live server with the pinned stock sing-box 1.14.4.

## What was done

1. **The importer no longer rejects a valid AnyTLS link — done.** The parser already read the link;
   `preview_text` returned `no supported proxy entries found`. `detect_format` classified the paste
   `Uri` from `detector::URI_SCHEMES`, while `extract_candidates` scanned a second private list,
   `PROXY_SCHEMES`, that had never learned `anytls://` (nor the `naive` family). `PROXY_SCHEMES` is
   now an alias of the detector's list, refused schemes reach their named refusal, and a test fails
   if the two ever drift again. `ADR-0257`.
2. **Every parameter in the link reaches the node — done.** `security=reality`, `pbk`, `sid` and
   `fp` were already parsed by the shared TLS reader. `idle_session_check_interval`,
   `idle_session_timeout` and `min_idle_session` are now optional fields of `AnyTlsSpec`, read from
   share links, sing-box JSON and Clash (both spellings), validated once, emitted by the compiler
   and written back by the canonical link. `ADR-0258`.
3. **A bad duration cannot poison the configuration — done.** The runtime would refuse to start on
   an unparsable duration, so a value that is not one positive number plus one unit is dropped with
   `warn_anytls_duration`; every unset field keeps the runtime default.
4. **The exporter was not changed, and the reason is recorded — done.** Stock `anytls://` has no
   Reality slot; the de-facto `security`/`pbk`/`sid` extension is what LxBox, singbox-launcher and
   vpnctl use; `sing-box-extended`'s own `parser/link/anytls.go` ignores those fields as well. There
   was no encoding the importer would already accept, so the defect was the candidate stage.
5. **Version — done.** The workspace version moved `0.1.101` → `0.1.102`, per the manifest's own
   `0.1.<iteration>` rule; `Cargo.lock` follows.

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-import/src/detector.rs` | modified | `URI_SCHEMES` is `pub(crate)` and documented as the single list |
| `crates/neko-import/src/lib.rs` | modified | `PROXY_SCHEMES` aliases the detector list; the drifted copy is gone |
| `crates/neko-import/src/protocols/uri.rs` | modified | `parse_anytls` reads the three session query names |
| `crates/neko-import/src/normalize.rs` | modified | AnyTLS duration validation hooked into the AnyTLS arm |
| `crates/neko-import/src/normalize/duration.rs` | new | the duration literal rule, extracted to stay under the file-size gate |
| `crates/neko-import/src/structured.rs` | modified | sing-box/Clash/legacy JSON keep the session tuning |
| `crates/neko-import/src/export.rs` | modified | canonical link writes the tuning back |
| `crates/neko-domain/src/server.rs` | modified | `AnyTlsSpec` optional fields, `serde(default)` for stored rows |
| `crates/neko-domain/src/server/warp_node_tests.rs` | modified | the encryption fixture sets the new fields to `None` |
| `crates/neko-runtime/src/singbox/compiler.rs` | modified | emits the fields; duplicate `"type": "anytls"` key removed |
| `crates/neko-import/src/tests.rs` | modified | preview-level regressions and the drift guard |
| `crates/neko-import/src/protocols/uri/tests.rs` | modified | the extension + tuning link test |
| `crates/neko-import/src/structured/tests.rs` | modified | sing-box JSON keeps the tuning |
| `crates/neko-import/src/normalize/tests.rs` | modified | duration kept vs dropped |
| `crates/neko-runtime/src/singbox/compiler/tests.rs` | modified | outbound shape + import→compile test |
| `Cargo.toml`, `Cargo.lock` | modified | `0.1.102` |
| `CHANGELOG.md` | modified | iteration 102 entry |
| `docs/adr/ADR-0257-…` | new | one scheme list, and why the importer rather than the exporter |
| `docs/adr/ADR-0258-…` | new | session tuning belongs to the node, not to its identity |
| `docs/working/nekotui-rs-iteration-102-working.md` | new | iteration memory, hypotheses and log |

## Key decisions

- **One scheme list** — `ADR-0257`: `docs/adr/ADR-0257-one-scheme-list-feeds-detection-and-candidate-extraction.md`.
  The detector and the candidate scanner cannot disagree any more; refused schemes are refused by
  name.
- **The exporter's format is not the defect** — `ADR-0257`, "Why the importer, not the exporter".
  Stock `anytls://` cannot express Reality, and the extended fork's own link parser ignores
  `pbk`/`sid` too, so there is no quieter encoding.
- **Session tuning is a node field, not identity** — `ADR-0258`:
  `docs/adr/ADR-0258-anytls-session-tuning-belongs-to-the-node.md`. Optional and serde-defaulted, so
  old rows and old links load unchanged and behave exactly as before.
- **A bad duration is dropped, not passed through.** The alternative is a config the engine refuses
  to load, which takes down every node in the plan, not just this one.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo test -p neko-import` | 286 passed, 0 failed | includes the preview regressions and the drift guard |
| `cargo test -p neko-domain` | 224 passed, 0 failed | `AnyTlsSpec` with the new fields |
| `cargo test -p neko-runtime --lib anytls` | passed | outbound shape and import→compile |
| `cargo test --workspace --no-fail-fast` | all packages pass except the 4 pre-existing failures below | |
| `cargo fmt --all -- --check` | passed | |
| `cargo clippy -p neko-import -p neko-domain -p neko-runtime --all-targets` | passed, warnings only | no new warning in the touched code |
| `python3 scripts/verify-static.py` | 308 passed, 0 failed, 1 warned | |
| `python3 scripts/check_structure.py` | 0 errors, 50 warnings | same count as the base commit |
| `sing-box check` on the compiled outbound (pinned 1.14.4) | passed | the compiler's JSON is accepted as-is |
| 3 × `curl -x socks5h://127.0.0.1:18082 https://example.com/` | HTTP 200 in 0.88 s / 0.43 s / 0.35 s | real vpnctl node, one established session, TUN off |

**Pre-existing errors** (existed before the iteration, recorded for iterations 97–101 with the same
names): four `zapret::lan_relay` tests bind `127.0.0.2`, which this machine refuses with
`os error 49` (`Can't assign requested address`):
`a_port_published_by_someone_else_is_recognised_not_rebound`,
`a_shared_exit_is_reachable_on_the_address_the_endpoint_names`,
`a_forwarder_carries_a_connection_to_the_loopback_port`, `dropping_a_forwarder_frees_the_port`.

**Fixed errors and their regression tests** (fail against the base commit):
- The link was rejected before parsing — `a_vpnctl_anytls_reality_link_survives_the_candidate_stage`
  returns `no supported proxy entries found` on the base code; `a_naive_link_survives_the_candidate_stage`
  shows the same defect for the other scheme family; `every_scheme_the_detector_knows_is_a_candidate`
  is the guard against the next drift.
- The session tuning was dropped — `anytls_reality_link_keeps_the_extension_and_session_tuning`,
  `anytls_outbound_carries_the_session_tuning`,
  `anytls_durations_are_kept_only_when_the_runtime_can_read_them`,
  `maps_singbox_anytls_outbound_and_forces_tls`.

## Commands

```bash
# build
cargo build --workspace

# tests
cargo test --workspace --no-fail-fast

# checks
cargo fmt --all -- --check
cargo clippy -p neko-import -p neko-domain -p neko-runtime --all-targets
python3 scripts/verify-static.py
python3 scripts/check_structure.py
```

**Manual verification (reproduced here with the maintainer's node):**

1. Paste the vpnctl `anytls://…?security=reality&…` link into the import dialog. The preview must
   report one valid node, not "no supported proxy entries".
2. Import it; the node's details must show Reality, the Firefox fingerprint and the target SNI.
3. Start it; `curl -x socks5h://127.0.0.1:2080 https://example.com/` must answer 200.
4. `nekotui servers export` (or the export screen) must produce a link that still contains
   `security=reality`, `pbk`, `sid`, `fp` and the three session parameters.

## Not done and limitations

None.

## Notes for the next iteration

- The live check used the maintainer's real node once; it is not an automated test, because the
  suite has no server and must not depend on one. The committed regressions use documentation
  addresses and placeholder keys.
- The share-link extension is still a de-facto one: stock sing-box, anytls-go and
  `sing-box-extended`'s own link parser do not read `pbk`/`sid`, so those clients still need
  `sing-box.json`.
- A compound duration (`1m30s`) is deliberately refused even though Go accepts it; the field is
  written in the one-number-one-unit shape only.
- `sing-box-extended`'s own `parser/link/anytls.go` reads only `insecure`, `sni`, `alpn`, `fp` and
  `tfo`. Converting a link with that binary alone drops Reality; NekoTUI's importer is the supported
  path.
- The three session parameters are client tuning, not identity. They are deliberately absent from
  `dedupe_key`, so two rows that differ only in them collapse to one node.
- If another engine knob becomes writable from a link, it gets a field, a validator and a test — not
  a free-form parameter bag (`ADR-0258`).
