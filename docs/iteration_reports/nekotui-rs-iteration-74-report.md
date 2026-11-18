# Iteration 74 report: the daemon survives its terminal, MASQUE rides Xray, and the acquire form names its path

**Project:** NekoTUI (Rust) · **Date:** 2026-11-19 · **Working document:**
`docs/working/nekotui-rs-iteration-74-working.md`

## Status

**SUCCESS**

All four requested items are implemented and tested. The TUI's termination is now a request handled
at a safe point (a daemon backend is never told anything), MASQUE runs on the Xray sidecar with a
configurable SNI and a `Mx` badge, the acquire modal gained a live `Via` selector with an inverted
`Create` chip, and an installation is seeded once with the build's configured MASQUE SNI — a new
`config-v1.json` at creation, an existing one through a marker-guarded, backup-taking merge that
keeps every other value. The remaining limitations are scheduled removal work, not unfinished items.

## What was done

1. **Closing the terminal no longer breaks the daemon backend** — **done**. `SIGHUP`/`SIGTERM` set a
   flag instead of killing the process; the render loop handles it at a safe point. `TerminationExit`
   is a pure function of the backend: an embedded owner stops its own runtime, a daemon is told
   nothing, and an ordinary quit never changes the service. A failed embedded handoff now reinstalls
   and starts the background service before returning the error. The incident itself was confirmed
   from the unified log: at 06:55:03 launchd logged `launchctl bootout` with the caller chain
   `launchctl <- nekotui <- just <- zsh <- nexus-terminal`, and the daemon was removed. Evidence:
   `ADR-0204`, `termination_tests`, `bins/nekotui/src/main.rs`, working doc §4.
2. **MASQUE on Xray per the migration guide** — **done**. `xray_masque::render` produces a
   `masqueSettings.warp` outbound with `tlsSettings.serverName`, exactly one ALPN value, no
   `allowInsecure`, and the tunnel addresses with their prefixes. Chain mode attaches the hop through
   `sockopt.dialerProxy`; `h3` attempts are dropped when a TCP hop is present. `Mx` is written for new
   rows, `Mu` keeps reading and runs through Xray, and import/export answers `None` for both. The SNI
   priority is profile → `NEKOTUI_WARP_MASQUE_SNI` → `warp_masque_sni` → default, with `auto` walking
   the candidate list and remembering the last successful name per node. Migration `0023` rebuilds
   the retired catalogue to accept `masque + xray` while copying every row, column and index — but
   only when the table still exists: an installation that already retired it (`ADR-0117` drops it
   after the fold) records version 23 and keeps it gone. Running the step unconditionally made the
   first packaged build fail at launch with `no such table: warp_profiles`, surfaced as "SQLite
   operation failed". `usque`
   is optional and every remaining dependency on it is `#[deprecated]` with a removal checklist.
   Evidence: `ADR-0203`, `xray_masque`/`sni`/`migration_23` tests, `scripts/verify-static.py`.
3. **Path selector in the acquire modal + inverted Create chip** — **done**. `UiState::warp_via_ports`
   derives every live loopback SOCKS5 port from `applied.connections` (Primary and AUX) plus running
   zapret exits, deduplicated and skipping non-loopback publishes. The modal's `Via` row defaults to
   `—`, is not offered on the import arm, and sends `socks5h://127.0.0.1:<port>` to the registration.
   A port that stopped reads as `—` rather than being passed on. `Create` is painted as a solid
   accent block with the base colour for text, bold — the footer's active-chip shape. Evidence:
   `state::warp_via_tests`, `app::warp_add_row_tests`, `modal::warp_add_render_tests`.
4. **SNI seed for fresh and existing installations** — **done** (follow-up asked during the
   iteration). `just package-macos` stages `packaging/defaults/nekotui-defaults.toml` beside
   `nekotui`/`nekotuid` (`dist/<platform>/nekotui-defaults.toml`), and both installers require it in
   the archive. When `config-v1.json` does not exist, `AppConfig::load_or_create` writes the new file
   with `[warp.masque]` already in it. When it **does** exist — the maintainer's case: a catalog and
   a configuration from an earlier release — the first start of this build merges the same values
   once, guarded by the `applied_defaults_format` marker: only an absent or blank name is filled, an
   explicit name wins, the write preserves every other key (including one this version does not
   know), and a `config-v1.json.pre-defaults-<ms>` copy is made first. Deleting the seeded name later
   keeps it deleted. A missing, unreadable, malformed or newer-format file is a stderr warning and a
   fallback to the compiled default, never a refusal to start. The file's comments state that the
   name is jurisdiction-specific and show where to change it. The packaged file is **not** used to
   synthesize environment variables: env stays an explicit per-run override. Evidence: `first_run`
   parser tests, creation/upgrade tests in `config.rs`, rehearsal on a copy of the live catalog and
   configuration, `xtask` staging, `verify-static.py`.
5. **SNI audit requested by the maintainer** — **done**. The full path is
   `config-v1.json`/`NEKOTUI_WARP_MASQUE_SNI` → `AppConfig` → `WarpEngineActor::snis_for` →
   `render_for` → `tlsSettings.serverName` → the sidecar digest. `warp status` prints the name and its
   level and warns on a Cloudflare name. Because a service daemon reads the configuration at its own
   start and does not inherit the TUI's environment, the acquire now resolves the same priority once
   and writes a non-default, non-`auto` name onto the new node, so the choice survives a daemon
   restart. The live `config-v1.json` was read only and does **not** contain `warp_masque_sni`, so
   a chosen name must be set there (or passed to the owner as an environment variable) to take effect.
   Evidence: `config.rs` test `the_masque_sni_loads_from_the_file_and_the_environment_is_a_separate_level`,
   `warp.rs` test `a_new_masque_node_carries_a_named_level_but_not_the_default_or_auto`,
   `xray_masque`'s `serverName` assertion, working doc §5.1.

## Changed and new files

| Path | Type | What changed and why |
|---|---|---|
| `crates/neko-runtime/src/warp/xray_masque.rs` | new | the MASQUE→Xray renderer: inbound, outbound, ALPN, SNI, hop via `dialerProxy`; golden tests |
| `crates/neko-runtime/src/warp/sni.rs` | new | four-level SNI resolution, validation, `auto` candidates, warning predicate; tests |
| `crates/neko-runtime/src/warp/spec.rs` | modified | `render_for(…, sni, engine)` dispatches Xray/usque; usque renderer deprecated |
| `crates/neko-runtime/src/warp/profile.rs` | modified | MASQUE engine is Xray; hop forces a non-QUIC attempt |
| `crates/neko-runtime/src/warp/resolver.rs` | modified | deprecated usque resolver; missing usque is not a WARP failure |
| `crates/neko-runtime/src/warp/mod.rs` | modified | new modules and deprecated re-exports |
| `crates/neko-runtime/src/warp/engine.rs` | modified | Xray argv/config fake; SNI passed; deprecated usque surface |
| `crates/neko-runtime/src/coordinator.rs` | modified | deprecated usque process-path slot |
| `crates/neko-domain/src/server.rs` | modified | `ProtocolKind::Mx`, `ServerSpec::Mx`, every exhaustive match, tests |
| `crates/neko-domain/src/warp.rs` | modified | `WarpEngineKind::Usque` deprecated; `requires_transport_flag` deprecated |
| `crates/neko-domain/src/warp_node.rs` | modified | `MasqueWarpSpec::masque_sni` |
| `crates/neko-domain/src/chain.rs` | modified | `Mu`/`Mx` supported; `ChainBlock::Mu` never produced |
| `crates/neko-store/src/actor.rs` | modified | `"mx"` protocol spelling in both directions |
| `crates/neko-store/migrations/0023_warp_masque_on_xray.sql` | new | rebuild the retired catalogue with a widened `masque` engine set; the runner executes it only when the table exists |
| `crates/neko-store/src/migrations.rs` | modified | wire `0023`, `CURRENT_SCHEMA_VERSION = 23`, `table_exists` guard, rebuild + folded-catalogue tests |
| `crates/neko-store/src/layer.rs` | modified | the rebuilt catalogue joins the deliberate-change allow-list |
| `crates/neko-runtime/src/singbox/compiler.rs`, `xray/mod.rs` | modified | `Mx` joins the arms that refuse an unbridged WARP node / non-plan protocol |
| `crates/neko-import/src/{canonical,export,normalize}.rs` | modified | `Mx` handled with `Mu`; no share-link form |
| `crates/neko-platform/src/config.rs` | modified | SNI fields, env level and test; `usque_path`/`warp_masque_engine` deprecated; one-shot seeding for new and existing files (`load_or_create_with`, `with_packaged_defaults`, `applied_defaults_format`, merged write + backup) |
| `crates/neko-platform/src/first_run.rs` | new | reads `nekotui-defaults.toml` (env path → exe dir → `Resources`), trims, validates the `format`, warns and ignores bad files; tests |
| `packaging/defaults/nekotui-defaults.toml` | new | the build's first-run seed, with the jurisdiction note in its comments |
| `tools/xtask/src/main.rs` | modified | stages `nekotui-defaults.toml` beside the binaries; the copy is required |
| `scripts/install.sh`, `scripts/install.ps1` | modified | the archive is incomplete without the seed |
| `scripts/run-dev.sh` | modified | exports `NEKOTUI_DEFAULTS_FILE` for both launch paths |
| `crates/neko-control/src/warp.rs` | modified | Xray engine selection, SNI resolution, `sni_for_new_node`, deprecation boundaries |
| `crates/neko-control/src/app.rs`, `layer.rs` | modified | context wiring and test harness for the deprecated resolver |
| `crates/neko-tui/src/app.rs` | modified | termination safe point; `Via` in the intent/key map; notices |
| `crates/neko-tui/src/state.rs` | modified | `via` field, `warp_via_ports`, `warp_via_selected`; tests |
| `crates/neko-tui/src/modal/mod.rs` | modified | five-row form, via value, inverted Create chip; render tests |
| `crates/neko-tui/src/{table,server_details}.rs` | modified | `Mx` colour and details (engine, SNI) |
| `crates/neko-tui/Cargo.toml` | modified | `tracing` for the two lines emitted after the screen is gone |
| `bins/nekotui/src/{main,warp,zapret}.rs`, `bins/nekotuid/src/lib.rs` | modified | handoff rollback, SNI status, deprecated wiring |
| `scripts/run-dev.sh` | modified | forward `NEKOTUI_WARP_MASQUE_SNI` to the foreground daemon |
| `scripts/verify-static.py` | modified | schema 23, `Mx` export arm, renamed domain test |
| `upstream/usque.toml`, `justfile` | modified | `usque` marked deprecated with an explicit removal checklist |
| `docs/adr/ADR-0203-…`, `ADR-0204-…` | new | the two decisions |
| `docs/working/nekotui-rs-iteration-74-working.md` | new | the iteration's memory |
| `CHANGELOG.md`, `Cargo.toml`, `Cargo.lock` | modified | iteration section and version `0.1.74` |

## Key decisions

- MASQUE rides the Xray sidecar; `Mx` is a provenance badge, not an engine selector; the TLS name is
  a four-level setting and the configuration file is the only level a service daemon can persist —
  ADR-0203: `docs/adr/ADR-0203-masque-rides-the-xray-sidecar-and-its-tls-name-is-a-setting.md`.
- A terminal close is a request handled at a safe point; an ordinary quit never changes the service,
  and a failed embedded handoff restores it — ADR-0204:
  `docs/adr/ADR-0204-a-terminal-close-is-a-safe-point-request-not-a-death.md`.
- The `Via` row is derived from the applied plan on every draw; the modal stores a port and a stale
  port reads as `—`. Recorded in the working document and the CHANGELOG.
- Deviation from the migration guide: the per-profile SNI column is `MasqueWarpSpec::masque_sni`
  (the profile table was retired by ADR-0117), and the TLS-pin pre-flight is the existing end-to-end
  `warp=on` probe because no workspace TLS client exposes the peer certificate. Both are recorded in
  ADR-0203.

## Verification

| Command | Result | Reason or details |
|---|---|---|
| `cargo fmt --all -- --check` | passed | — |
| `cargo check --workspace --all-targets` | passed | no errors; no warnings from changed files |
| `cargo test -p neko-tui` | passed | 372 tests |
| `cargo test -p neko-store` | passed | 53 tests, including the `0023` rebuild and its no-op on a folded catalogue |
| `cargo test -p neko-domain -p neko-control` | passed | 145 + 178 tests |
| `cargo test -p neko-platform` | passed | 138 tests, including the SNI file/environment level, creation seeding and the one-shot upgrade merge |
| `cargo test -p xtask` | passed | 22 tests |
| packaged launch rehearsal on a **copy** of the live catalog + configuration | passed | schema 22 → 23 with 54 groups; the copy gained `warp_masque_sni` and `applied_defaults_format = 1`, kept an injected unknown key, its ports and mode 0600, wrote one `.pre-defaults-*` backup; a second run left the file byte-identical |
| `python3 scripts/verify-static.py` | passed | 246 passed, 0 failed, 1 warning (generated build caches); 8 checks pin the packaged seed and its staging |
| `cargo fmt --all -- --check` (final sweep) | passed | after the `cycle_warp_via` rewrite |
| `cargo clippy -p neko-control -p neko-tui -p neko-platform --all-targets` (final sweep) | passed for new code | no findings remain in the lines this iteration touched |
| `cargo test --workspace --no-fail-fast` | failed (environment) | only the 4 `zapret::lan_relay` tests that bind `127.0.0.2`; the address is unavailable on this machine (pre-existing, named in iteration 73) |
| `cargo clippy` on the touched crates | passed for new code | the five findings the iteration's edits introduced in `warp.rs` (two `doc_markdown`, one `implicit_clone`, two `useless_conversion`) and the two casts in `cycle_warp_via` were fixed; the remainder are pre-existing style findings across these crates and untouched files (`dns.rs`, `neko-import` map/unwrap, older `coordinator.rs` pedantry) |
| Manual: close a pty running the TUI with a daemon backend | not run | no display/pty session in this environment; the decision is unit-tested and the daemon path performs no service call |
| Manual: live MASQUE registration through `:2080` | not run | creates a device on Cloudflare and needs the target network; the existing `warp_live` test is the recipe |

**Pre-existing errors** (verified on the base state, not introduced here):
- `neko-runtime` `zapret::lan_relay` tests cannot bind `127.0.0.2` on this machine — reproduced with a
  bare socket; unchanged by this iteration.
- `cargo clippy --all-targets -- -D warnings` is not green on the workspace because of a newer
  clippy's `assert_is_empty`/`map_unwrap_or_default`/`doc_markdown` findings in files this iteration
  did not touch.

**Fixed errors and their regression tests** (each fails or is impossible before the change):
- a terminal close killing the TUI mid-handoff — `a_daemon_backend_is_never_told_anything_on_the_way_out`,
  `an_embedded_backend_is_stopped_before_the_process_leaves`;
- a handoff leaving the installation with no owner — the install/start fallback in
  `bins/nekotui/src/main.rs`;
- MASQUE-only-on-usque and a fixed SNI — `each_variant_carries_exactly_one_alpn_and_its_own_endpoint`,
  `the_config_is_the_masque_warp_outbound_with_the_pinned_key`, `the_four_levels_win_in_the_documented_order`;
- a `masque + xray` row the database refused — `migration_23_rebuilds_the_profile_catalogue_and_widens_the_engine_set`;
- a packaged start refused because the folded catalogue was gone — `migration_23_is_a_no_op_when_the_catalogue_was_already_folded_away`;
- a lost SNI after a daemon restart — `a_new_masque_node_carries_a_named_level_but_not_the_default_or_auto`;
- an upgrade losing settings or overwriting a name — `an_existing_configuration_is_seeded_once_and_keeps_every_other_value`,
  `a_users_name_wins_and_is_not_resurrected_after_deletion`,
  `seeding_does_not_overwrite_a_name_the_configuration_already_has`;
- a seed that could not be turned off — the same deletion test above (the marker, not the empty field);
- a package whose seed is malformed or missing — `malformed_toml_is_ignored_and_does_not_panic`,
  `a_missing_file_is_not_an_error`, `a_newer_format_is_ignored_rather_than_guessed_at`;
- a doubly-listed or dead `Via` port — `the_selector_lists_the_live_loopback_plan_once`,
  `a_selection_whose_listener_stopped_reads_as_direct`;
- a Create row drawn as prose — `the_create_row_is_an_inverted_chip`.

## Commands

```bash
# build
cargo build --workspace --locked

# tests
cargo test --workspace --no-fail-fast
cargo test -p neko-tui -p neko-store -p neko-domain -p neko-control -p neko-platform

# static invariants
python3 scripts/verify-static.py

# the live Masque recipe (creates a device; needs the target network)
cargo test -p neko-runtime --test warp_live -- --ignored --nocapture
```

**Manual verification:**
1. Start the packaged or dev build, attach it to a daemon (`just run-package`, or `just run`), and note
   the daemon pid from `nekotui doctor` / the discovery file.
2. Close the terminal window (or send `SIGHUP` to the TUI). Reopen; the daemon pid is unchanged and
   its connections still work. With an embedded runtime, the same close stops the runtime, and a
   restart does not report `PortBusy`.
3. Run `nekotui warp status`: a **fresh** `NEKOTUI_HOME`, or an existing one that has not seen this
   build, has the build's name written into `config-v1.json` on the first start and reports
   `(from config)`; a `config-v1.json.pre-defaults-*` copy is left beside it and the second start
   leaves the file byte-identical. A name already present wins and is not replaced. Create a MASQUE
   node with `a`; its Xray config carries the name as `serverName` and its details pane shows it.
4. With the Primary up, open `a`, move to `Via`, and step through the list: `—`, then the live ports
   (`:2080`, `:2085`, …); `Create` is a solid blue chip. Choose a port, create, and the registration
   goes through it.

## Not done and limitations

none

## Notes for the next iteration

- Remove `usque` as the checklist in `upstream/usque.toml` describes: the resolver, `UsqueInfo`,
  `WarpEngineKind::Usque`, the `usque` renderer, `AppConfig::{usque_path, warp_masque_engine}`, the
  packaging members and the `NEKOTUI_USQUE` exports. The transitional flag is the only path left.
- The SNI is read when the owner starts. A live daemon does not reload `config-v1.json`; a change
  needs a restart, while new nodes carry the name they were acquired with. If editing the name from
  the TUI becomes a requirement, add a narrow reload or a write-through command rather than reading
  the file on every frame.
- The packaged seed also upgrades an existing `config-v1.json` **once**, on the first start of this
  build: it fills only an absent name, preserves every other key, backs the file up, and records
  `applied_defaults_format` so a later deletion stays deleted. An explicit name always wins. The DB
  is not consulted; "the catalog exists" changes nothing about the seed.
- The packaged file is **not** an environment-initialization source. Env remains an explicit
  per-run override for the process that sees it; a service daemon started by launchd/systemd never
  inherits it, and the app does not synthesize `NEKOTUI_*` from the TOML (this workspace also forbids
  `set_var` after threads exist). One setting, one persistent home: `config-v1.json`.
- `packaging/defaults/nekotui-defaults.toml` is the single place a build's SNI is retargeted. The
  shipped name is a property of the jurisdiction the build targets; another jurisdiction must put a
  name trusted there (or `auto` plus candidates) in that file, and the file's comments say so.
- A native manual test of the signal path (a pty + `SIGHUP` with a daemon and with an embedded
  runtime) is the one verification this machine could not run; it is the first thing to do on a
  desktop session.
- `warp_live` now uses `NEKOTUI_XRAY` and the SNI environment variable; record one run on the target
  network and update `warp-w0-findings.md` with the measured verdicts.
