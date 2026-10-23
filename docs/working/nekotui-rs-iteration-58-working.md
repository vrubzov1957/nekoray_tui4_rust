# Iteration 58 — the preparation recipes name their half, and the TUI owns Windows key input

Living document for iteration 58. Started from `HEAD` `02bffb4` (working tree already carried the
uncommitted changes described here); no commits were made.

> **Numbering.** Completed reports end at **57**, so this work is **58**. Two decisions were added:
> `ADR-0156` for the preparation recipes and `ADR-0157` for the Windows console input mode. Next free
> ADR number is **0158**.

## 1. The assignment

The user asked to finish the zapret re-initialization after deleting the old strategies, prepare the
AdGuard/DNS half, and remove the drift that made the three preparation recipes look interchangeable.
The application must **not** be rebuilt: the packaged binary in `dist/windows-amd64/nekotui.exe` and
`just run-package` are the target.

| # | Task | Done when |
| --- | --- | --- |
| 1 | Delete the old zapret strategies, keep servers, groups and app state | the catalog holds only the new rows; `servers` and `app_state` are unchanged; `integrity_check` is `ok` |
| 2 | Initialize zapret with the existing image and no app build | the exit image is reused, all four catalog layers are present, the engine is `idle` |
| 3 | Prepare AdGuard Home only, without activating it | the pinned image and seed config exist; resolver state is `Off`; nothing listens on 53 |
| 4 | Repair the script drift found on the way | PowerShell and POSIX expose the same commands; the parser and the real recipes pass |
| 5 | Make `dns-setup` independent of the L3 carrier | it prefers an already-running native WSL daemon and falls back to the default CLI instead of a socket only `carrier` can start |
| 6 | Make the current recipes/docs say what the code does | `zapret-ctr-setup`, `dns-ctr-setup` and `net-ctr-setup` are clearly different; the `package` home is the default; the four-layer order is explicit |
| 7 | Verify the real flow and record it | parse checks, dry-runs, a full `net-ctr-setup`, status, DB counts, static verifier |
| 8 | Fix the Windows arrow/Escape corruption without changing the macOS path | arrows are key events again; Escape closes modals; the group manager does not freeze; the `х`/`ъ` group keys still work |
| 9 | Cover the fix at the console-mode layer | a pure mode test and a real-console guard test; the changed event loop is exercised by an A/B harness |
| 10 | Leave the iteration artefacts | working doc, ADR-0156 and ADR-0157, CHANGELOG block, iteration report |

## 2. Starting state and diagnosis

### 2.1 Catalog

The old strategies had already been removed in this task, before the new import. The database was
backed up twice under `C:\Users\User\AppData\Local\NekoTUI\`:

* `catalog-v1.sqlite3.backup-before-zapret-reinit-20261023-011126`
* `catalog-v1.sqlite3.backup-before-catalog-fill-20261023-013112`

The first full import exposed no schema or store defect: 22 Flowseal z1, 19 Flowseal z2, 149 other
suppliers' z1 and 2 ZapretGUI z2 rows were written, and the server/group rows survived. Re-running
the same steps is additive and idempotent, but each import bumps the `zapret` group revision — that
is expected, not a duplicate.

### 2.2 Script drift

| Symptom | Evidence | Verification |
| --- | --- | --- |
| PowerShell did not expose two commands the POSIX script and the recipes used | `scripts/zapret-ctr.ps1` had no dispatch for `import-suppliers` / `pack-install-zapretgui` | the recipe names commands the Windows mirror did not define; both were added and the real run uses them |
| A quote inside a warning broke parsing | `Warn 'the image's …'` in `Test-EngineBanner` | the apostrophe closes the string; with corrected quoting the file parses (`PARSE_OK`) |
| `Invoke-ImportSuppliers` shadowed the repository root | local `$root` is case-insensitively the same as global `$Root` in PowerShell; the POSIX `cmd_import_suppliers` had the same name collision with `root` | renamed to `$sourceRoot` / `source_root`; the supplier import ran |
| `build` printed a stray `0` | the dispatcher emitted `Invoke-Build`'s return value | `build` now assigns it to `$exit`; the cached run prints only the image line and exits 0 |
| `dns-setup` used `Resolve-Carrier` | a WSL distribution whose native `dockerd` was not running would select a custom socket that only `carrier` starts, so DNS-only preparation could fail | new `Resolve-DnsCarrier`; full `net-ctr-setup` and `dns-ctr-setup` both pass on the running-native path |
| The docs described `zapret-ctr-setup` as doctor → build → import → status | the recipe in fact runs carrier, doctor, build, four catalog steps and status | `just --dry-run net-ctr-setup` and the actual run show the four catalog statements |

### 2.3 Why the catalog appeared empty in a packaged run

The old text said `zapret-ctr-import` wrote `target/ctr-home`, which a packaged `run-package` does not
read. The recipes now default `home` to `package`; `zapret-ctr-import-app` is the catalog-only spelling
of the same four-step import. `target/ctr-home` is only the explicit `home=ctr` sandbox. This is the
decision recorded in `ADR-0156`.

### 2.4 The Windows arrow/Escape corruption

The second half of the iteration is a TUI defect, not a setup defect. The maintainer reproduced it
under the Russian layout:

| Input | Observed | Actual characters |
| --- | --- | --- |
| Down | previous group (`[`) | `ESC [ B` |
| Up | previous group, then the Autostart error | `ESC [ A` |
| Left in the group manager | WARP cannot be deleted (`D`) | `ESC [ D` |
| Escape | modal stays open | `Char('\x1b')`, not `KeyCode::Esc` |
| Group manager arrows | work, swallow presses, then stop moving | mixed/queued sequences |

The pattern is exactly the ANSI arrow stream. The console input buffer had
`ENABLE_VIRTUAL_TERMINAL_INPUT` (`0x0200`) set, so the console translated arrows into VT sequences
before crossterm read them. Crossterm 0.29 maps `VK_UP`/`VK_DOWN`/… to `KeyCode::Up`/`Down`/… but has
no Windows ANSI **input** parser; under the flag the sequence arrives as ordinary characters with no
virtual key code. The leading `ESC` is `Char('\x1b')`, which is why the modal's `KeyCode::Esc` arm
never ran.

The flag is shared by every process attached to the console. Crossterm's `enable_raw_mode` preserves
it (and `disable_raw_mode` preserves it too), so the TUI cannot assume it starts clear or stays clear.
A fresh console and a plain `powershell.exe` measured `0x01F7` without the flag on this machine;
something in the maintainer's session or a child process turned it on. The group switch was only the
first action visible enough to notice.

The fix is `neko-platform::terminal::InputModeGuard`, a safe wrapper over `crossterm_winapi`:

* on Windows it records whether the flag was set, clears it and keeps the console handle;
* the TUI clears it again before `poll` and before `read`, because a child can re-enable it while the
  loop runs;
* on exit it restores only that flag (after crossterm has restored line/echo/processed input), and
  leaves output processing and every other bit alone;
* on macOS and Linux it is a no-op.

The decision and the rejected alternatives are in `ADR-0157`. The A/B harness started the pre-fix
staged binary and the fixed release build in separate consoles, attached to each, forced `0x0200`
after startup and sent physical keys. The pre-fix binary left the flag set, failed to move the
group-manager cursor on Down, ran Delete on Left and could not close the delete dialog with Escape.
The fixed binary cleared the flag, moved the cursor, ignored Left and closed with Escape; the Up case
no longer opened Autostart.

The fix is in the Rust source, not in the setup recipes. `cargo build -p nekotui` (debug) verified the
event loop in the harness; `just package-windows` then rebuilt the release binary and staged the full
bundle in `dist/windows-amd64` (the staged `nekotui.exe` SHA-256 matches `target/release`).

The maintainer's live run on the staged release found that the fix is not yet complete: most arrows
work, but a press can still occasionally arrive as the leading part of an ANSI sequence, and the
footer then reports an action such as Autostart. The race is between the mode the console has at press
time and the pre-`poll` clear; iteration 59 replaces the "clear and hope" shape with a reader that owns
the console mode for the whole session and also attacks the multi-second stalls that make the window
wide.


## 3. Code map

| File | Role | Change |
| --- | --- | --- |
| `justfile` | recipe map and defaults | `zapret-ctr-setup` / `dns-ctr-setup` / `net-ctr-setup` documented as three different halves; `home` defaults to `package`; import-app and the image reuse path explained |
| `scripts/zapret-ctr.ps1` | Windows ecosystem script | `NEKOTUI_CTR_BIN`; `import-suppliers`; `pack-install-zapretgui`; `Resolve-DnsCarrier`; `$sourceRoot`; quote fix; build exit capture; header/help |
| `scripts/zapret-ctr.sh` | POSIX reference script | `NEKOTUI_CTR_BIN`; `source_root`; header/diagram updated; `dns-setup` already shared |
| `docs/release.md` | packaged flow | four catalog layers, package home, import-app, `NEKOTUI_CTR_BIN`, manual steps |
| `docs/architecture/zapret-container-router-handbook.md` | current architecture | recipe table, homes, exit state path, removed `zapret-dev-*` claims |
| `docs/architecture/zapret-ctr-checklist.md` | current checklist | commands, four layers, package home, DNS/net split, stale legacy claim |
| `docs/architecture/adguard-home-operations.md` | resolver operations | DNS-only vs both recipes made explicit |
| `docs/architecture/dns-subsystem-decision-v1.md` | DNS decision | D11 now names the implemented `dns-setup` location instead of a hypothetical `scripts/dns-ctr.*` |
| `crates/neko-platform/src/terminal.rs` | safe Windows console-input guard | new: `InputModeGuard`, `keep_key_events`, pure mode transform, two tests |
| `crates/neko-platform/src/lib.rs` | platform module map | exports `terminal` |
| `crates/neko-platform/Cargo.toml` | Windows dependency | direct `crossterm_winapi = "0.9.1"`; already transitive at the same version, so no new graph version |
| `crates/neko-tui/src/app.rs` | TUI lifecycle and event loop | `InputModeGuard` in `TerminalGuard`; clear before `poll` and `read` |
| `docs/adr/ADR-0156-…` | setup decision record | new |
| `docs/adr/ADR-0157-…` | input-mode decision record | new |
| `CHANGELOG.md` | user-visible note | iteration 58 blocks for both tracks |
| `docs/iteration_reports/nekotui-rs-iteration-58-report.md` | report | new |

**Not changed:** the preparation path's Rust-free scope is still true: no application rebuild was used
for zapret/DNS. The input fix is the Rust change in this iteration. `Cargo.lock` gained only the direct
edge to the already-present `crossterm_winapi`; no version changed. The exit image recipe, the
database schema and the macOS terminal path were not touched. Historical ADRs and reports were not
rewritten.

## 4. Decisions

* **`package` is the default catalog home.** The three named homes are `package` (platform app
  directories, read by `run-package`), `dev` (`target/dev-home`) and `ctr` (`target/ctr-home`). A
  path is still accepted, but `package` is the one the packaged flow means.
* **The three preparation recipes are not aliases.** `zapret-ctr-setup` prepares only zapret;
  `dns-ctr-setup` prepares only AdGuard Home; `net-ctr-setup` composes both, zapret first. This is
  enforced by the `justfile` dependency graph, not by documentation alone.
* **`zapret-ctr-import-app` is the catalog-only spelling.** It runs the four layers against `package`
  and does not build the image. When the image is present, it is the whole packaged preparation.
* **`NEKOTUI_CTR_BIN` is opt-in.** The default remains `cargo run`, so a script run from changed
  sources cannot silently use an old binary; the packaged flow sets the variable to the staged
  executable.
* **DNS-only preparation does not require the L3 carrier.** `Resolve-DnsCarrier` prefers a native WSL
  daemon that is already answering (so both halves use one daemon) and falls back to the default
  `docker`/`podman` CLI. Forcing a not-yet-started custom socket would make `dns-ctr-setup` depend on
  `carrier`, which it does not need.
* **`dns-setup` stays in `scripts/zapret-ctr.*`.** A separate `dns-ctr.*` would duplicate the home
  table and the runtime choice. The recipe name still distinguishes the half.
* **The TUI, not the terminal, owns Windows VT input.** `enable_raw_mode` preserves
  `ENABLE_VIRTUAL_TERMINAL_INPUT`, and a child process can set it. The guard clears it on entry and
  before each wait/read, and restores the flag on exit. Output processing is a different flag and is
  untouched.
* **The fix stays at the event source.** No key-table arms were added for `Char('A')`, `Char('D')` or
  `Char('[')`; those would still run during every arrow and would not stop the `[` group switch. The
  console is asked to produce key events instead.

`ADR-0156` and `ADR-0157` record the decisions and the rejected alternatives.

## 5. Plan and state

- [x] working doc created
- [x] old strategies removed, database backed up, servers/groups/app state preserved
- [x] four catalog layers imported, image reused, engine left `idle`
- [x] DNS image and seed config prepared, resolver left `Off`
- [x] PowerShell/POSIX command parity, `NEKOTUI_CTR_BIN`, quote fix, root shadowing, build output
- [x] `Resolve-DnsCarrier` and the DNS fallback
- [x] current recipes/docs aligned; historical ADRs/reports left untouched
- [x] full `just net-ctr-setup` run with the packaged binary
- [x] checks and DB verification
- [x] VT-input root cause identified from the maintainer's key trace and crossterm 0.29 source
- [x] `neko-platform::terminal` guard wired into `TerminalGuard` and the event loop
- [x] pure mode test and real-console guard test
- [x] A/B console harness: pre-fix staged binary reproduced the bug; fixed debug build cleared it
- [x] release build and full bundle staged; A/B harness against the staged release cleared it
- [x] `cargo check`, focused tests, `cargo fmt`, static verifier
- [x] ADR-0156, ADR-0157, CHANGELOG, iteration report

## 6. Risks and what must not break

| Risk | Guard |
| --- | --- |
| `zapret-ctr status` is called with `home=package` | it needs a state directory; the packaged status is `nekotui zapret exit status` (or `dns status`), not `zapret-ctr status` |
| a future agent treats the three recipes as aliases | the `justfile` map and `ADR-0156` name each half; `net-ctr-setup` depends on both, the other two do not |
| a packaged run starts with an empty catalog | catalog recipes default to `package`; `zapret-ctr-import-app` is the minimal preparation when the image is present |
| a prebuilt binary silently hides source changes | `NEKOTUI_CTR_BIN` is opt-in; the default is still `cargo run` |
| DNS-only setup fails on a machine whose WSL carrier is stopped | `Resolve-DnsCarrier` falls back to the default CLI; `net-ctr-setup` still begins with `carrier` |
| an old container is mistaken for a current exit | the product filters by its labels; the stale Docker Desktop containers `2081`/`2082` and their exit dirs were removed |
| imports look like duplicates | imports reconcile in place; the `zapret` group revision rises, the strategy count does not |
| a child turns VT input on between the pre-poll clear and a key press | the clear runs before every `poll`/`read`; one sequence is still possible, the next loop clears it. The live run showed this is still observable; iteration 59 owns the console mode for the whole session instead of racing a child |
| `SetConsoleMode` fails on a console that cannot clear the flag | the guard reports a terminal error, like a raw-mode failure; it never silently restores the broken mode |
| the fix accidentally changes the macOS path | the non-Windows `InputModeGuard` is a no-op and no macOS code changed |
| `just run-package` is tried with an old staged binary | the release bundle is staged and the staged `nekotui.exe` matches `target/release`; the preparation recipes still do not rebuild it |

## 7. Check log

All commands were run from the repository root. `NEKOTUI_CTR_BIN=dist/windows-amd64/nekotui.exe`
was set for the catalog/DNS steps; those steps did not rebuild the application. The input fix was
built separately for its tests and harness.

| Command | Result |
| --- | --- |
| `just zapret-ctr-setup` (with `NEKOTUI_CTR_BIN`) | **exit 0** — native carrier; doctor green; cached image reused; all four catalog steps idempotent; status OK |
| `just dns-ctr-setup` (with `NEKOTUI_CTR_BIN`) | **exit 0** — image already present; seed config written; six upstreams; nothing started |
| `just net-ctr-setup` (with `NEKOTUI_CTR_BIN`) | **exit 0** — native WSL2 carrier; doctor green; image reused (`using the cached image …`); 22/149 imports reconciled (`0 added`, updated in place); packs unchanged; status `exits none`; DNS prepared, not started |
| `just zapret-ctr-build` | **exit 0** — cached image, no engine rebuild, no stray `0` |
| `just --dry-run net-ctr-setup` | **pass** — carrier, doctor, build, four catalog commands, status, dns-setup |
| `just --dry-run net-ctr-setup dev` | **pass** — `dev` forwarded to both catalog and DNS; ecosystem steps keep their own state |
| `powershell … scripts/zapret-ctr.ps1 status` | **exit 0** — `exits none`, rule absent on the host |
| `nekotui zapret exit status` (package home) | **exit 0** — `exits none` |
| `nekotui dns status` (package home) | **exit 0** — `state: Off`, `upstreams: none` |
| SQLite check | **ok** — 192 strategies in one `zapret` group (revision 588), 0 active, 171 `nfqws1` / 21 `nfqws2`; 7 servers; 1 `app_state`; engine `idle` generation 5; `integrity_check` `ok` |
| `docker ps -a` for `nekotui` / `adguard` | **empty** after removing the stale `2081` and `2082` containers and their exit directories |
| PowerShell parser | **PARSE_OK** |
| `sh -n scripts/zapret-ctr.sh` | **SH_PARSE_OK** |
| `cargo check -p neko-platform -p neko-tui` | **pass** |
| `cargo build -p nekotui` | **pass** — debug build used by the console harness |
| `just package-windows` | **pass** — release build cached; full bundle staged in `dist/windows-amd64`; staged `nekotui.exe` SHA-256 equals `target/release/nekotui.exe` |
| `cargo test -p neko-platform terminal` | **pass** — 2 tests: pure mode transform and the real-console clear/restore guard |
| `cargo test -p neko-tui input` | **pass** — 14 tests, including the Russian-layout normalization set |
| A/B console harness (forced `0x0200` after startup) | **pass** — pre-fix staged binary: flag stayed set, Up opened Autostart, one Down did not move the group cursor, Left opened Delete, Escape did not close; fixed debug and release builds: flag cleared, no Autostart error. The live run still saw an occasional early sequence; iteration 59 addresses the race |
| `cargo fmt --all -- --check` | **pass** |
| `cargo clippy -p neko-platform --lib --tests` | **changed file clean**; the tree has pre-existing warnings in `neko-domain`/`neko-store`/`neko-platform`, so `-D warnings` is not a clean gate |
| `python scripts/verify-static.py` | **pass** — 234 passed, 0 failed, 1 standing warning about repository build caches |
| `git diff --check` | **pass** |

**Not run:** a live traffic test. `cargo clippy -D warnings` is not a clean gate in this tree because
of pre-existing warnings outside the changed file; the changed module produced none. The preparation
work deliberately used the staged binary; the input fix was built in debug for the focused harness and
then as the release bundle.

## 8. What matters for the next iteration

1. Do not merge `zapret-ctr-setup` and `dns-ctr-setup`; `net-ctr-setup` is the only both-halves recipe.
2. `package` is the default catalog home; `target/ctr-home` is only `home=ctr`.
3. If the exit image is absent, `zapret-ctr-build` is needed; if it is present,
   `zapret-ctr-import-app` is the whole packaged preparation.
4. `zapret-ctr status` cannot use `home=package`; use the product's `zapret exit status` or `dns status`.
5. Imports are additive and idempotent, but the group revision grows; compare strategy counts, not the
   revision, when checking for duplicates.
6. On Windows the TUI owns `ENABLE_VIRTUAL_TERMINAL_INPUT`: a child can set it, so the flag is cleared
   before every wait/read, not only at startup. Output processing (`0x0004`) is a different flag.
7. `just run-package` carries the staged release build; the staged `nekotui.exe` matches
   `target/release`. A later source change needs another `just package-windows` before it is visible.
8. The input guard is not yet race-free, and zapret start still stalls the render thread. Iteration 59
   owns both: a session-long console reader and moving the blocking apply off the event loop.
9. Next free ADR number: **0158**.
