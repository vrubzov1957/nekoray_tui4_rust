# Iteration 76 report: `usque` leaves the product, and Xray is the only WARP engine

**Project:** nekoray_tui4_rust · **Date:** 2026-11-19 · **Working document:**
`docs/working/nekotui-rs-iteration-76-working.md`

## Status

**SUCCESS**

The one-release rollback that `ADR-0203` defined is complete. `usque` is gone from the code, from the
acquisition path, from packaging and from every document that could be read as an instruction to
install it. `WarpEngineKind` has one variant, `Xray`; there is one resolver, one renderer dispatch and
one set of "engine unavailable" messages. A stored `warp_profiles.engine = 'usque'` row is **converted**
to `xray` by migration `0024` (its secrets are an ordinary MASQUE account the Xray outbound renders),
and a configuration file written by `0.1.74`/`0.1.75` still loads with `usque_path` and
`warp_masque_engine` silently ignored. The release bundle requires one engine fewer — Xray was already
there for WireGuard — so the emergency channel still needs no download at the moment it is needed.
Both packaging smokes pass end to end.

## What was done

1. **The engine type, renderer, resolver and settings are removed** — **done**.
   `WarpEngineKind::Usque`, `requires_transport_flag`, `warp::spec`'s engine argument, the
   `usque` renderer, `crates/neko-runtime/src/warp/resolver.rs` (deleted), `UsqueResolver`,
   `UsqueInfo`, `AppConfig::usque_path` and `AppConfig::warp_masque_engine` no longer exist. The
   control layer's per-transport `BinaryInfo` dispatch became one cached `engine() -> XrayInfo`; the
   coordinator's WARP engine slot is gone, because the sidecar **is** Xray and its path is already in
   the TUN rule's `process_path`. Evidence: `cargo check --workspace --all-targets`;
   `both_renderers_name_the_xray_engine`; `an_attempt_and_a_profile_that_disagree_are_refused`;
   `the_coordinator_names_no_WARP_engine_of_its_own` (static).

2. **A `0.1.75` configuration still loads** — **done**. The loader does not deny unknown fields, and a
   dedicated test writes the two removed keys into a real configuration file and asserts that the
   ports, the modes and the SNI are unchanged, and that a build no longer serializes either key.
   Evidence: `a_configuration_from_the_release_with_the_second_engine_loads`.

3. **Schema 24 converts the stored engine** — **done**. `0024_warp_one_engine.sql` rebuilds the
   retired catalogue with `CHECK(engine = 'xray')` and copies `'usque'` as `'xray'`, keeping every
   column and all four indexes. Like `0023`, it runs only when the table still exists — this machine's
   live catalogue is at schema 23 with no `warp_profiles` at all, so it takes the guarded path and
   records the version. Evidence:
   `migration_23_and_24_leave_one_engine_and_keep_every_row`,
   `the_catalogue_steps_are_no_ops_when_the_catalogue_was_already_folded_away`; live database read
   read-only only (schema 23, no table).

4. **Acquisition and packaging name one engine** — **done**. `xtask usque`, `upstream/usque.toml`,
   `just usque`, the `NEKOTUI_USQUE` exports and every `bin/usque` member were removed from
   `archive-release.py`, `verify-release-bundle.py`, both installers, both `run-package` scripts, the
   launchers, the release/dev scripts, the bundle smokes, `diag-tun-warp-capture.sh` and
   `THIRD_PARTY_NOTICES`. `just upstreams` is `sing-box xray`; `upstream-check` lists five inputs.
   Evidence: `scripts/verify-static.py`'s absence check;
   `sh scripts/test-release-packaging.sh` PASS; `sh scripts/test-install-sh.sh` PASS.

5. **Docs distinguish history from instruction** — **done**. `ADR-0207` records the removal.
   `ADR-0078` is marked superseded **in part** (its ten-field account *wire shape* still holds),
   `ADR-0099` is marked superseded, and `ADR-0203` decision 5 is marked completed. `ADR-0080`
   decision 6 — the coordinator's `warp: Option<UsqueInfo>` slot — carries an amendment note, because
   that signature no longer exists. `CHANGELOG.md`,
   `docs/upstream-pinning.md` (inventory row, version-check sample, the whole usque bump procedure,
   the guard table), `docs/release.md` (bundle tree and launcher prose) and `README.md` were updated.
   Architecture notes and iteration reports that describe the old engine stay as history.

6. **A pre-existing packaging-smoke defect was found and fixed** — **done**. Both
   `scripts/test-release-packaging.sh` and `scripts/test-install-sh.sh` fabricate a bundle and run
   the real `install.sh`; since iteration 74 that installer requires `nekotui-defaults.toml`
   (`ADR-0203`), and neither smoke staged it. Both failed with
   `release archive is incomplete: missing nekotui-defaults.toml` on a bundle the archivist considered
   complete. Both now stage the file and pass, so this iteration's packaging change is verified end to
   end rather than assumed.

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-domain/src/warp.rs` | modified | `Usque` and `requires_transport_flag` removed; `ALL == [Xray]`; docs record `ADR-0207` |
| `crates/neko-domain/src/{error,ports,warp_node}.rs` | modified | docs stop describing MASQUE as `usque`; the engine error names Xray |
| `crates/neko-platform/src/config.rs` | modified | `usque_path`, `warp_masque_engine` and `masque_engine()` removed; upgrade test added |
| `crates/neko-platform/src/{paths,process}.rs` | modified | comments describe the legacy account file and a Go engine, not `usque` |
| `crates/neko-runtime/src/warp/resolver.rs` | deleted | the second engine's resolver |
| `crates/neko-runtime/src/warp/spec.rs` | modified | one renderer dispatch, no engine argument; tests rewritten |
| `crates/neko-runtime/src/warp/{mod,engine,profile,account,register,redact,xray_masque}.rs` | modified | usque branches/docs removed; `fake_usque` → `fake_engine` |
| `crates/neko-runtime/src/coordinator.rs` | modified | WARP engine parameter and TUN push removed; Xray's path already covers it |
| `crates/neko-runtime/src/{singbox/compiler,xray/mod,zapret/carrier}.rs` | modified | test fixture and comments no longer name the removed binary |
| `crates/neko-runtime/tests/warp_live.rs` | modified | `render_for` call without the engine |
| `crates/neko-control/src/warp.rs` | modified | one cached Xray engine, `WarpAcquire::new(4 args)`, status reports Xray |
| `crates/neko-control/src/{app,layer}.rs` | modified | `warp_resolver` field removed; spawn/config call sites updated |
| `crates/neko-control/tests/{chain,lan,layer,warp}_slice.rs` | modified | fixtures no longer build a usque resolver |
| `crates/neko-store/migrations/0024_warp_one_engine.sql` | new | rebuild with `engine = 'xray'`; `usque` rows converted |
| `crates/neko-store/src/migrations.rs` | modified | `MIGRATION_24`, schema 24, guarded step, tests updated |
| `crates/neko-tui/src/{app,reducer}.rs` | modified | engine notice and default-transport prose |
| `bins/nekotui/src/{main,warp,zapret}.rs`, `bins/nekotuid/src/lib.rs` | modified | no resolver, no spawn argument, no config field |
| `tools/xtask/src/main.rs` | modified | `Usque` command, fetch, staging and pin test removed |
| `upstream/usque.toml` | deleted | nothing fetches or pins it |
| `justfile` | modified | `usque` recipe removed; `upstreams: sing-box xray` |
| `scripts/*` (15 files), `packaging/launch/*` | modified | packaging/install/run/verifier/smoke slots and the `NEKOTUI_USQUE` exports removed; both smokes stage the defaults file |
| `README.md`, `THIRD_PARTY_NOTICES`, `docs/release.md`, `docs/upstream-pinning.md` | modified | user- and maintainer-facing text stops naming the removed engine |
| `docs/adr/ADR-0207-…` | new | the removal, its consequences and what it supersedes |
| `docs/adr/ADR-0078-…`, `ADR-0099-…`, `ADR-0203-…` | modified | supersession / completion notes with pointers |
| `docs/adr/ADR-0080-…` | modified | amendment note on the coordinator slot that no longer exists |
| `CHANGELOG.md`, `Cargo.toml`, `Cargo.lock` | modified | iteration 76 entry; version `0.1.76` |
| `scripts/verify-static.py` | modified | four checks: schema 24, no second engine in acquisition/packaging, no WARP engine in the coordinator, the ADR chain |
| `project.json` | modified | command entries only; the historical notes stay as history |
| `docs/working/nekotui-rs-iteration-76-working.md` | new | iteration memory |

## Key decisions

- **One stored engine, and its spelling stays** — `ADR-0207`:
  `docs/adr/ADR-0207-one-warp-engine-and-it-is-the-xray-the-bundle-already-ships.md`. Deleting the
  enum with its variant would change the column, the DTOs and every match for no gain; `"xray"` is a
  stored fact.
- **A removed setting is ignored, not refused.** Refusing to start over a key that describes a
  removed rollback would punish exactly the users who tried it.
- **A `usque` row is migrated, not deleted.** The engine that consumed the secrets changed; the
  registration did not.
- **`AccountStore` remains as legacy fold input.** `account.json` is no longer written for an engine
  to read, but the one-shot fold still reads it.
- **No replacement download for the emergency channel.** Xray already ships for WireGuard and is now
  the MASQUE engine too.
- **History is recorded, not rewritten.** `0023` and its test data keep the old spelling; architecture
  notes stay; only the ADRs that made a contract carry a supersession pointer.
- **No real configuration data is used in fixtures.** The new upgrade test writes synthetic settings
  and a placeholder path; the live database was opened read-only for one schema/table query.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo fmt --all -- --check` | passed | clean |
| `cargo check --workspace --all-targets` | passed | no errors; only pre-existing unused-dependency manifest warnings |
| `cargo test -p neko-domain` | passed | 159 + 3 doctests |
| `cargo test -p neko-import` | passed | 239 |
| `cargo test -p neko-control` | passed | 181 lib (1 ignored) + 59 across the slice tests |
| `cargo test -p neko-tui` | passed | 376 |
| `cargo test -p neko-platform` | passed | 139, including the upgrade test |
| `cargo test -p neko-store` | passed | 53, including migration 23/24 |
| `cargo test -p neko-runtime --lib` | 479 passed, 4 failed | the four `zapret::lan_relay` tests that bind `127.0.0.2` — unavailable here, pre-existing |
| `cargo test --workspace --no-fail-fast` | same 4 failures | no other target failed |
| `cargo clippy -p … --all-targets --all-features --no-deps` | no errors, no new unused imports | remaining pedantic findings are in untouched files |
| `cargo build -p nekotui -p nekotuid` | passed | debug build |
| `python3 scripts/verify-static.py` | passed | 252 passed, 0 failed, 1 warning (generated build caches) |
| `sh scripts/test-release-packaging.sh` | passed | 5 archives, 7 metadata assets, generated installer end to end |
| `sh scripts/test-install-sh.sh` | passed | generated installer contract |
| read-only `sqlite3` on the live catalogue | schema 23, no `warp_profiles` | evidence that the guarded migration path is the ordinary one |
| `rg -i usque` over code/scripts/packaging | only history, assertions and test fixtures | no executable reference remains |

**Pre-existing errors** (existed before the iteration):
- 4 `zapret::lan_relay` tests cannot bind `127.0.0.2` in this environment.
- `cargo clippy` pedantic findings in files this iteration did not touch, and workspace manifest
  warnings about unused fields/dependencies.
- Both packaging smokes were already failing on the missing `nekotui-defaults.toml` since iteration
  74; they are **fixed here** (see above) rather than carried forward.

**Fixed errors and their regression tests** (each fails or is impossible before the change):
- a build could select a removed engine, or fail to find it — the type and the resolver are gone; the
  static check asserts no second engine in acquisition or packaging;
- a `0.1.75` configuration could be refused or could lose its other values —
  `a_configuration_from_the_release_with_the_second_engine_loads`;
- a stored `usque` row could be unusable or dropped —
  `migration_23_and_24_leave_one_engine_and_keep_every_row`;
- the archived bundle could still require a binary nothing ships — `verify-static.py` and the release
  smoke;
- the generated installer could reject a bundle the archivist accepted — both smokes now stage the
  defaults file and pass.

## Commands

```bash
# build / check
cargo fmt --all -- --check
cargo check --workspace --all-targets
cargo build -p nekotui -p nekotuid

# tests
cargo test --workspace --no-fail-fast
cargo test -p neko-store

# static and packaging
python3 scripts/verify-static.py
sh scripts/test-release-packaging.sh
sh scripts/test-install-sh.sh
```

**Manual verification:**
1. Start the packaged build (`just package-macos`, then `just run-package`) with an existing
   `config-v1.json` written by `0.1.75`. The interface must start, keep its ports/modes, and report
   the WARP engine as `xray (both transports)` in `doctor`.
2. Open the WARP group, create one `WireGuard` and one MASQUE node, connect each. Both must start a
   local `xray` sidecar, and the MASQUE one must tunnel.
3. If the installation still has a pre-`0.1.74` `warp_profiles` table, start once and confirm schema
   version 24 and that any legacy `usque` row now reads `xray`.
4. Confirm `bin/usque` is absent from a freshly staged bundle and that the app does not look for it.

## Residual risks

- A user who deliberately set `warp_masque_engine = "usque"` now runs MASQUE on Xray. That is the
  intended behaviour change; the rollback was announced for one release.
- The `dist/` directory on this machine still holds `0.1.74/0.1.75` packaging; it must be rebuilt
  before it can demonstrate the one-engine bundle. Not rebuilt here because the maintainer did not
  ask for a release build.
- `project.json` is still the iteration-30 record; its historical limitation notes name the removed
  engine and are intentionally left as history.
