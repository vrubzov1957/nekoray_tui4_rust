# Working document: iteration 76 — `usque` leaves the product; Xray is the only WARP engine

> Document status: complete
> Started: 2026-11-19 · Last updated: 2026-11-19
> This is the iteration's memory. After context compaction, re-read it in full and compare it with
> `git status`. It must describe the real state of the working tree, not intentions.

## 1. Task

The maintainer's message, in order:

1. **Remove `usque` from all code.** The product moved MASQUE onto the Xray sidecar in iteration 74
   (`ADR-0203`), where `usque` survived for exactly one release as a rollback: a deprecated
   `WarpEngineKind::Usque`, a renderer and `config.json` writer, `UsqueResolver`, the
   `AppConfig::{usque_path, warp_masque_engine}` settings, a control-layer engine dispatch, and the
   coordinator slot that kept the legacy engine out of the TUN. All of it goes.
2. **Remove the binary from acquisition, packaging and installation.** `xtask usque`, the manifest
   `upstream/usque.toml`, the `just usque` / `just upstreams` members, the release/install/run
   scripts, the bundle verifiers, the doctor/status strings and the notices must stop naming or
   requiring a binary that is no longer shipped.
3. **Stored data keeps working.** A database can carry `warp_profiles.engine = 'usque'` from an older
   build and a configuration file can carry `usque_path` / `warp_masque_engine`. The first must be
   migrated to `xray` (the node's secrets are already renderable by Xray); the second must load and
   be ignored, not refused.
4. **Old documents may stay, but superseded decisions are marked.** ADRs that introduced the
   `usque` engine or made a transport choose an engine get a `Superseded` status pointing at the
   replacement. Historical reports and architecture notes are not rewritten.

Non-goals: redesigning the WARP node model, changing registration, or touching the live
application/database except read-only.

## 2. Initial state

- Branch `main` at `2610a72` (iteration 75 pushed), version `0.1.75`, working tree clean.
- `usque` is referenced in 30+ Rust files across `neko-domain`, `neko-platform`, `neko-runtime`,
  `neko-control`, `neko-tui`, `bins/*` and `tools/xtask`, plus the packaging and release scripts.
- `warp_profiles.engine` has a CHECK accepting `('xray', 'usque')` from migration `0023`.
- The release bundle requires `bin/usque` in `scripts/archive-release.py`,
  `scripts/verify-release-bundle.py`, the installers and the bundle tests.
- The live installation on this machine (`~/Library/Application Support/NekoTUI/catalog-v1.sqlite3`)
  is at schema **23** and has **no** `warp_profiles` table: it had already folded the retired
  catalogue (`ADR-0117`), so the new migration takes its guarded path there. Read-only inspection.

## 3. Plan and status

| # | Item | Acceptance criterion (verifiable) | State | Evidence |
|---|---|---|---|---|
| 1 | Engine/type/config removal | `WarpEngineKind` has no `Usque`; `AppConfig` has no `usque_path`/`warp_masque_engine`; no `UsqueResolver` or usque renderer exists; old config files still load | done | `cargo check --workspace --all-targets`; `a_configuration_from_the_release_with_the_second_engine_loads`; `both_renderers_name_the_xray_engine` |
| 2 | Acquisition/packaging removal | `xtask usque` and `upstream/usque.toml` are gone; release/install/run scripts and verifiers require only sing-box + xray; `just upstreams` has two members | done | `scripts/verify-static.py` absence check; `test-release-packaging.sh` PASS; `test-install-sh.sh` PASS |
| 3 | Stored data | migration 24 converts `engine='usque'` rows to `xray`, tightens the CHECK to `xray`, and is a no-op when the retired table is absent; an old config JSON with the two removed fields loads | done | `migration_23_and_24_leave_one_engine_and_keep_every_row`; `the_catalogue_steps_are_no_ops_when_the_catalogue_was_already_folded_away`; config test above |
| 4 | Docs | ADR-0207 records the removal; ADR-0078/ADR-0099 marked superseded where the usque contract is concerned; CHANGELOG and operational docs updated | done | `ADR-0207`; supersession notes in `ADR-0078`/`ADR-0099`; completion note in `ADR-0203`; `CHANGELOG.md`; `docs/upstream-pinning.md`, `docs/release.md` |
| 5 | Verification | fmt, workspace check, all test suites, static checks, release-bundle checks, debug build; `rg -i usque` over code/scripts/packaging returns nothing that executes | done | §5 |

## 4. Design notes

### The single engine

`WarpEngineKind` stays as a stored/spelled fact with one variant, `Xray`. Removing the type entirely
would change the database column, the DTOs and every match for no gain: the value `"xray"` is what a
profile row still says, and the type is where that spelling lives. `requires_transport_flag` goes:
the `--http2` flag belonged to the deleted renderer.

### The account file is legacy input, not live engine input

`account.json` is still read by the one-shot fold, so `AccountStore` and the ten-field wire shape
stay. It is no longer written for the engine to read: `MasqueAccount` is rendered into the Xray
`masque` outbound by `warp::xray_masque`. The module docs are corrected to say "legacy single-account
file" instead of "the file usque reads".

### Migration 0024

The profile catalogue is retired after the fold (`ADR-0117`), so the table may already be gone. The
step follows `0023`'s guard: run only when the table exists, record the version either way. When it
exists, the table is rebuilt (SQLite cannot alter a CHECK) with `engine = 'xray'` only, and the copy
turns `'usque'` into `'xray'`; `masque + xray` is already the product's pair, and the row's secrets
are an account Xray can render.

### Packaging

The emergency channel argument that shipped `usque` inside the archive now applies to Xray, which
already ships for WireGuard and MASQUE. No new download is needed; the bundle simply requires one
engine fewer. `just upstreams` becomes `sing-box xray`; `upstream-check` stops naming usque.

### A pre-existing packaging-smoke gap, found and fixed here

Both fabricate a bundle and run the real `install.sh`. Since iteration 74, `install.sh` requires
`nekotui-defaults.toml` in the archive (`ADR-0203`), and neither smoke staged it — so both failed
with `release archive is incomplete: missing nekotui-defaults.toml` on a bundle the archivist
considered complete. Iteration 76 stages the file in both and both pass; the bundle the iteration
touches is now verified end to end.

## 5. Verification log

| Date | Command | Result | Notes |
|---|---|---|---|
| 2026-11-19 | `cargo fmt --all -- --check` | passed | clean after the new config test was reformatted |
| 2026-11-19 | `cargo check --workspace --all-targets` | passed | no errors; only the pre-existing unused-dependency manifest warnings |
| 2026-11-19 | `cargo test -p neko-domain` | passed | 159 + 3 doctests |
| 2026-11-19 | `cargo test -p neko-import` | passed | 239 |
| 2026-11-19 | `cargo test -p neko-control` | passed | 181 lib (1 ignored) + 59 across the slice tests |
| 2026-11-19 | `cargo test -p neko-tui` | passed | 376 |
| 2026-11-19 | `cargo test -p neko-platform` | passed | 139 (the new upgrade test included) |
| 2026-11-19 | `cargo test -p neko-store` | passed | 53 |
| 2026-11-19 | `cargo test -p neko-runtime --lib` | 479 passed, 4 failed | all four are `zapret::lan_relay` binding `127.0.0.2`, unavailable on this machine (pre-existing) |
| 2026-11-19 | `cargo test --workspace --no-fail-fast` | same 4 failures | no other target failed |
| 2026-11-19 | `cargo clippy … --all-targets --all-features --no-deps` | no errors, no new unused imports | pre-existing pedantic warnings only |
| 2026-11-19 | `cargo build -p nekotui -p nekotuid` | passed | debug build |
| 2026-11-19 | `python3 scripts/verify-static.py` | passed | 252 passed, 0 failed, 1 warned (generated build caches) |
| 2026-11-19 | `sh scripts/test-release-packaging.sh` | passed | 5 archives, 7 metadata assets; installer end-to-end |
| 2026-11-19 | `sh scripts/test-install-sh.sh` | passed | generated installer contract |
| 2026-11-19 | read-only `sqlite3` on the live catalogue | schema 23, no `warp_profiles` | the guarded migration path this machine takes |

## 6. Follow-ups

- The packaged `dist/` archive is still `0.1.74/0.1.75`; rebuild when the maintainer asks.
- No migration can recover a usque-only MASQUE secret that was never folded; the account file and
  profile directory are the input, and the fold already handles them.
- `project.json` remains the stale iteration-30 record by design; only its command entries were
  corrected, and its historical limitation notes still describe the engine that was removed.
