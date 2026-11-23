# Iteration 93 report: the group row and the sweep tell the truth

**Project:** NekoTUI Rust · **Date:** 2026-11-23 · **Version:** 0.1.93 · **Working document:**
`docs/working/nekotui-rs-iteration-93-working.md`

## Status

**SUCCESS**

Seven reports from the running bundle: the row now carries the two facts it was missing, a cut cell
says it is cut, the footer prints only what the operation measured, the `a` modal explains itself,
and a sweep no longer turns a failed engine start or an unrunnable row into a red `error`.

## What was done

1. **A clipped cell ends in `…`** — **done**. `table_columns` computes each column with the same
   `Layout`/`Flex::Start`/spacing the widget uses, and `fit_cell` truncates by display width with the
   ellipsis in the last visible cell. Applied to the server address, the server name and the strategy
   name. Evidence: `crates/neko-tui/src/table.rs`, six tests in `cell_fit_tests` including two drawn
   `TestBackend` rows.
2. **The virtual `Zapret` row's strategy count is yellow** — **done**. `modal::group_manager_rows`
   paints the count with the same `count` style as every `srv`. Evidence:
   `the_virtual_rows_strategy_count_is_yellow_like_every_other_count`.
3. **A subscription remembers its last refresh's yield** — **done**. Migration `0032` adds
   `subscriptions.valid_count`; `replace_subscription` writes the import's count in the same
   transaction as the rows, and the row prints `Subscription (325)` in yellow. Evidence: migration
   `0032`, `a_refresh_records_the_count_it_offered_and_the_group_row_returns_it`,
   `a_subscription_row_names_the_count_its_last_refresh_offered`.
4. **A yellow dot marks a tested-but-unread group** — **done**. Migration `0032` adds
   `groups.last_opened_at`; `set_current_group` writes it at most once per 30 s; the row appends ` •`
   when `last_test_at > last_opened_at` (or there is no opening). Evidence:
   `opening_a_group_records_the_time_once_per_window`,
   `a_group_tested_and_not_opened_since_wears_the_yellow_dot`, `the_dot_needs_a_measurement_to_point_at`.
5. **The `a` modal has a body** — **done**. With an empty input it lists the accepted schemes, the
   one-node-or-a-list rule and the keys; a typed link replaces the hint. `request_import` is
   unchanged. Evidence: `crates/neko-tui/src/modal/mod.rs`, `an_empty_add_modal_explains_what_it_accepts`,
   `a_typed_link_is_drawn_instead_of_the_hint`.
6. **A restore footer prints no `light 0 · full 0`** — **done**. The pair is drawn only when the
   operation carries `test_progress`; otherwise the strip prints its own message. Evidence:
   `crates/neko-tui/src/render.rs`, `a_restore_strip_prints_its_phase_and_no_zeroed_measurement`,
   `a_sweep_still_prints_its_light_and_full_counts`.
7. **The red `error` rows after a sweep** — **done**. The live database and the logs named three
   causes, fixed at their sources:
   - **bounded engines**: `TestInFlight` + `release_test_sidecars` release each per-node engine as
     its probe finishes; the live count is the probe parallelism, not the group size;
   - **no verdict without a probe**: `RuntimeBusy`/`ExternalProcessFailed`/`Timeout`/`IoError` keep
     the row's last mark; `SidecarUnreachable` is `unavailable`; only a configuration refusal is
     `error`; an `Unsupported` row is skipped, and the stale `error` an old sweep wrote on one is
     cleared to `unknown` without claiming a measurement;
   - **the config defect**: `json_as_string` renders an integral float as an integer, so lx no longer
     receives `"1000000.0"`.
   Evidence: `crates/neko-control/src/app.rs`, `crates/neko-runtime/src/singbox/compiler.rs`,
   `a_release_keeps_the_plan_and_every_probe_still_running`,
   `clearing_a_stale_error_claims_no_measurement`,
   `an_integral_xhttp_option_is_rendered_without_a_decimal_point`, and the live
   `crates/neko-runtime/tests/xhttp_check_live.rs` run against the bundled `sing-box-lx`.
8. **The maintainer's import principle** — **done**. What no pinned engine can run is dropped at
   import with a named reason: the no-TLS Xray-only subset outside Xray's private set (VLESS or
   Trojan), NaiveProxy over REALITY or with a certificate pin, and an unknown SIP003 plugin. Droppable NaiveProxy TLS preferences are removed
   and the node stays runnable. A VLESS or Trojan row with an Xray-only transport and no TLS is
   dropped when its address is **outside Xray's private set** (a public IP or a normal provider
   domain); a private IP or private/dotless domain is a normal supported row. The engine rule was
   measured with `xray run -test`, not read off its message. Evidence:
   `crates/neko-import/src/normalize.rs`, `crates/neko-import/src/protocols/uri.rs`, amended
   `ADR-0233` and `ADR-0061`.

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-store/migrations/0032_group_row_facts.sql` | new | `subscriptions.valid_count` and `groups.last_opened_at`, both nullable |
| `crates/neko-store/src/actor.rs` | modified | `GROUP_SELECT`/`row_group` read the two columns; `replace_subscription` writes the yield; `set_current_group` writes the opening with a 30 s debounce; `clear_stale_error`; three tests |
| `crates/neko-store/src/migrations.rs` | modified | registers `MIGRATION_32`, version 32; 0026 rewind drops the new columns |
| `crates/neko-store/src/layer.rs` | modified | additivity rewinds drop the new columns; `subscriptions` joins the later-step column set |
| `crates/neko-domain/src/group.rs` | modified | `GroupSummary.subscription_valid`, `last_opened_at_ms` |
| `crates/neko-tui/src/modal/mod.rs` | modified | yellow Zapret count, `Subscription (N)`, unread dot, the `a` modal body; six tests |
| `crates/neko-tui/src/table.rs` | modified | `table_columns`, `fit_cell`, applied to address/name/strategy; six tests |
| `crates/neko-tui/src/render.rs` | modified | footer pair only with `test_progress`; two rendered tests |
| `crates/neko-tui/src/{app,reducer,state}.rs` | modified | `GroupSummary` literals |
| `crates/neko-control/src/{app,groups}.rs` | modified | `TestInFlight`, `release_test_sidecars`, `sidecar_keep_set`, verdict policy, unsupported skip and stale-error heal; tests |
| `crates/neko-import/src/normalize.rs` | modified | drop-at-import policy for Xray-only/no-TLS public IP, NaiveProxy REALITY/pin, unknown SIP003; droppable naive TLS fields removed |
| `crates/neko-import/src/protocols/uri.rs` | modified | the refusal is an import error; Xray's private set passes |
| `crates/neko-runtime/src/singbox/compiler.rs` | modified | `number_as_engine_string`; xhttp render test |
| `crates/neko-runtime/tests/xhttp_check_live.rs` | new | the reported float row rendered through `sidecar::lx::render` and checked by the real binary |
| `docs/adr/ADR-0244-…` | new | sweep lifecycle, verdict policy, drop-at-import |
| `docs/adr/ADR-0245-the-screen-says-what-it-has.md` | new | group facts, cell ellipsis, footer strip, modal body |
| `docs/adr/ADR-0233-…`, `docs/adr/ADR-0061-…` | modified | amended to the new import policy |
| `scripts/verify-static.py` | modified | SIP003 invariant updated; new sweep-lifecycle invariant |
| `CHANGELOG.md`, `Cargo.toml`, `Cargo.lock` | modified | iteration entry; version `0.1.93` |
| `docs/working/nekotui-rs-iteration-93-working.md` | new | the iteration's memory |

## Key decisions

- A sweep bounds its live engines to its probe parallelism, and a probe that never ran writes no
  verdict — `ADR-0244`.
- A node no pinned engine can run is dropped at import, with the reason in the invalid list, instead
  of stored as an `Unsupported` row — `ADR-0244`; this amends `ADR-0233` and `ADR-0061`.
- The group row's two new facts are nullable, so an older database reads "unknown" rather than zero;
  the opening timestamp is coarse by design — `ADR-0245`.
- A cut cell says it is cut, and the footer prints a measurement only when the operation carries one
  — `ADR-0245`.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo test -p neko-tui --lib` | passed | 447 tests, 0 failures; includes 6 table, 6 modal and 2 footer tests added here |
| `cargo test -p neko-control --lib` | passed | 203 tests, 0 failures, 1 ignored |
| `cargo test -p neko-store` | passed | 63 tests, 0 failures |
| `cargo test -p neko-import` | passed | 273 tests, 0 failures |
| `cargo test -p neko-runtime --test chain_golden` | passed | 15 tests; the compiler's plan path is unchanged |
| `cargo test -p neko-runtime --lib` | 526 passed, 4 failed | the four pre-existing `zapret::lan_relay` failures (`127.0.0.2` is not bindable here, `os error 49`) |
| `cargo test --workspace --exclude neko-runtime` | passed | every test binary and doctest, 0 failures |
| `cargo test -p neko-runtime --test xhttp_check_live -- --ignored` | passed | the reported row renders; the bundled `sing-box-lx check` accepts the config |
| `cargo fmt --all -- --check` | passed | |
| `cargo clippy -p neko-tui -p neko-import -p neko-control -p neko-store --all-targets` | baseline red | the same warnings these crates already had; the one new `unused_mut` was fixed; no warning remains on a line added here |
| `python3 scripts/verify-static.py` | passed | 308 passed, 0 failed, 1 pre-existing warning (build caches) |

**Pre-existing errors** (reproduced on `02eec32`, not touched by this iteration):

- The four `zapret::lan_relay` tests fail on this host because `127.0.0.2` cannot be bound
  (`os error 49`).
- The workspace's clippy baseline is already red in `neko-control`, `neko-api`, `neko-domain` and
  older `neko-tui` modules.

**Fixed errors and their regression tests** (failed before the fix):

- The XHTTP float config refusal — `an_integral_xhttp_option_is_rendered_without_a_decimal_point`
  (`crates/neko-runtime/src/singbox/compiler.rs`) and the live
  `the_reported_xhttp_float_row_is_a_config_lx_accepts`.
- The unknown SIP003 plugin stored as `Unsupported` —
  `an_unknown_sip003_plugin_is_dropped_at_import` (`crates/neko-import/src/normalize.rs`).
- The public-IP Xray-only row stored as `Unsupported` —
  `an_xray_tcp_http_header_without_vless_security_on_a_public_ip_is_dropped`
  (`crates/neko-import/src/protocols/uri.rs`).
- The additivity rewinds that would re-add `0032`'s columns on a duplicate —
  `migration_20_is_additive`, `migration_21_is_additive`, `migration_26_moves_only_the_rows_xray_cannot_render`.
- The stale red `error` on a row this build refuses to probe —
  `clearing_a_stale_error_claims_no_measurement` (`crates/neko-store/src/actor.rs`).

## Commands

```bash
# build
cargo build --workspace

# tests
cargo test -p neko-tui --lib
cargo test -p neko-control --lib
cargo test -p neko-store
cargo test -p neko-import
cargo test --workspace --exclude neko-runtime
cargo test -p neko-runtime --test chain_golden
cargo test -p neko-runtime --test xhttp_check_live -- --ignored
cargo fmt --all -- --check
python3 scripts/verify-static.py
```

**Manual verification:**

1. Build the bundle (`just run-package`) and open a group whose address is wider than the column; the
   cell ends in `…`, not on a bare `:`.
2. Open the `G` window: a subscription row reads `Subscription (N) · M srv`, the virtual `Zapret`
   row's count is yellow, and a group tested after its last opening wears a yellow `•` after the
   date.
3. Press `a` in an ordinary group: the body lists the accepted schemes and keys; paste a link and the
   hint is replaced by the link.
4. Restore a snapshot (`F`/`shift+f`): the footer says `snapshot n/m · phase`, never `light 0 · full 0`.
5. Run `l` over a group containing an `Unsupported` row: the sweep finishes, that row keeps its old
   mark, and no new red `error` appears for a probe that did not run.

## Not done and limitations

none

## Notes for the next iteration

- The 1829-row live sweep itself was not re-run: it needs the maintainer's engine set and network,
  and it would write to the live catalogue. The config fix is proved against the real engine, and
  the lifecycle is pinned by a unit test and a static invariant; a maintainer run would close the
  last gap.
- The staged `dist/darwin-arm64/nekotui` process (0.1.88) is still the old bundle; the report's
  manual steps assume a freshly packaged build.
- A future engine could make one of the dropped subsets runnable again. The drop is reported in the
  import's invalid list, so re-importing the source after such a bump is the recovery path.
- A database that already contains `Unsupported` rows keeps them: this iteration stops **creating**
  them and heals their stale red `error`, but deleting stored rows is destructive and was not asked
  for. Re-importing the subscription is what replaces them with the current policy's answer.
- `tmp/protocol-coverage-2026-11/research-report.md` was audited against this tree and the engine
  sources. Its parser and feature gaps are already implemented here (iteration 88 and later); its
  one live divergence — that Xray accepts a no-TLS endpoint "when it is a domain" — was wrong, and
  the address rule is now Xray's measured private set. Its open questions on XHTTP `extra` and
  TrustTunnel/OpenVPN remain research topics, not import gaps.
